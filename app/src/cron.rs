//! Scheduled tasks in cronical.dat syntax: five fields (minute hour day-of-month month
//! day-of-week) with lists, ranges, steps and names, or @yearly @annually @monthly @weekly
//! @daily @midnight @hourly, @reboot (once at start) and @service (kept running, checked every
//! 15 s). Jobs may run for 1 hour. Runs on its own thread, so tasks run while in the tray.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, NaiveDateTime, Timelike};

pub const SERVICE_CHECK_SECS: u64 = 15;
pub const JOB_TIMEOUT_SECS: u64 = 3600;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Timed,
    Reboot,
    Service,
}

#[derive(Clone, Debug)]
pub struct Schedule {
    minute: Vec<bool>,
    hour: Vec<bool>,
    dom: Vec<bool>,
    month: Vec<bool>,
    dow: Vec<bool>,
    dom_any: bool,
    dow_any: bool,
    pub kind: Kind,
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

fn field(text: &str, min: u32, max: u32, names: &[&str], name_base: u32) -> Result<Vec<bool>, String> {
    let mut set = vec![false; (max + 1) as usize];
    let value = |s: &str| -> Result<u32, String> {
        let l = s.to_lowercase();
        if let Some(i) = names.iter().position(|n| l.starts_with(n)) {
            return Ok(i as u32 + name_base);
        }
        s.parse::<u32>().map_err(|_| crate::trf!("\"{s}\" isn't a number or a name", s))
    };
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, st)) => (r, st.parse::<u32>().map_err(|_| crate::trf!("bad step \"{st}\"", st))?),
            None => (part, 1),
        };
        if step == 0 {
            return Err(crate::i18n::tr("a step can't be 0"));
        }
        let (lo, hi) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a)?, value(b)?)
        } else {
            let v = value(range)?;
            (v, if part.contains('/') { max } else { v })
        };
        if lo < min || hi > max || lo > hi {
            return Err(crate::trf!("\"{part}\" is outside {min}-{max}", part, min, max));
        }
        let mut v = lo;
        while v <= hi {
            set[v as usize] = true;
            v += step;
        }
    }
    Ok(set)
}

/// Returns the schedule and the words it used (1 for @macros, 5 otherwise).
pub fn parse(expr: &str) -> Result<Schedule, String> {
    let e = expr.trim();
    let fields: Vec<&str> = match e.to_lowercase().as_str() {
        "@yearly" | "@annually" => vec!["0", "0", "1", "1", "*"],
        "@monthly" => vec!["0", "0", "1", "*", "*"],
        "@weekly" => vec!["0", "0", "*", "*", "0"],
        "@daily" | "@midnight" => vec!["0", "0", "*", "*", "*"],
        "@hourly" => vec!["0", "*", "*", "*", "*"],
        "@reboot" | "@service" => {
            let kind = if e.eq_ignore_ascii_case("@reboot") { Kind::Reboot } else { Kind::Service };
            return Ok(Schedule { minute: vec![], hour: vec![], dom: vec![], month: vec![], dow: vec![], dom_any: true, dow_any: true, kind });
        }
        _ => e.split_whitespace().collect(),
    };
    if fields.len() != 5 {
        return Err(crate::i18n::tr("A schedule has 5 parts: minute hour day month weekday (or @hourly, @daily...)"));
    }
    let mut dow = field(fields[4], 0, 7, &DAYS, 0)?;
    if dow[7] {
        dow[0] = true; // 7 is Sunday too
    }
    dow.truncate(7);
    Ok(Schedule {
        minute: field(fields[0], 0, 59, &[], 0)?,
        hour: field(fields[1], 0, 23, &[], 0)?,
        dom: field(fields[2], 1, 31, &[], 0)?,
        month: field(fields[3], 1, 12, &MONTHS, 1)?,
        dow,
        dom_any: fields[2] == "*",
        dow_any: fields[4] == "*",
        kind: Kind::Timed,
    })
}

impl Schedule {
    fn day_matches(&self, t: &NaiveDateTime) -> bool {
        let dom = self.dom[t.day() as usize];
        let dow = self.dow[t.weekday().num_days_from_sunday() as usize];
        // Standard cron: when both day fields are restricted, either may match.
        match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (false, true) => dom,
            (true, false) => dow,
            (false, false) => dom || dow,
        }
    }

    pub fn matches(&self, t: &NaiveDateTime) -> bool {
        self.kind == Kind::Timed && self.minute[t.minute() as usize] && self.hour[t.hour() as usize] && self.month[t.month() as usize] && self.day_matches(t)
    }

    /// Searches up to 4 years ahead.
    pub fn next_after(&self, t: NaiveDateTime) -> Option<NaiveDateTime> {
        if self.kind != Kind::Timed {
            return None;
        }
        let mut c = t.with_second(0)?.with_nanosecond(0)? + chrono::Duration::minutes(1);
        let end = t + chrono::Duration::days(366 * 4);
        while c < end {
            if !self.month[c.month() as usize] || !self.day_matches(&c) {
                c = (c.date() + chrono::Duration::days(1)).and_hms_opt(0, 0, 0)?;
                continue;
            }
            if !self.hour[c.hour() as usize] {
                c = c.with_minute(0)? + chrono::Duration::hours(1);
                continue;
            }
            if !self.minute[c.minute() as usize] {
                c += chrono::Duration::minutes(1);
                continue;
            }
            return Some(c);
        }
        None
    }
}

/// Plain-words description of common schedules.
pub fn describe(expr: &str) -> String {
    let e = expr.trim().to_lowercase();
    let simple = match e.as_str() {
        "@reboot" => Some(crate::i18n::trs("When Localwi starts")),
        "@service" => Some(crate::i18n::trs("Always running (restarted if it stops)")),
        "@hourly" | "0 * * * *" => Some(crate::i18n::trs("Every hour")),
        "@daily" | "@midnight" | "0 0 * * *" => Some(crate::i18n::trs("Every day at midnight")),
        "@weekly" | "0 0 * * 0" => Some(crate::i18n::trs("Every Sunday at midnight")),
        "@monthly" | "0 0 1 * *" => Some(crate::i18n::trs("On the 1st of every month")),
        "@yearly" | "@annually" | "0 0 1 1 *" => Some(crate::i18n::trs("Every 1 January")),
        "* * * * *" => Some(crate::i18n::trs("Every minute")),
        _ => None,
    };
    if let Some(s) = simple {
        return s.to_string();
    }
    let f: Vec<&str> = e.split_whitespace().collect();
    if f.len() == 5 && f[1..].iter().all(|x| *x == "*") {
        if let Some(n) = f[0].strip_prefix("*/") {
            return crate::trf!("Every {n} minutes", n);
        }
    }
    if f.len() == 5 && f[2..].iter().all(|x| *x == "*") && f[0].parse::<u32>().is_ok() && f[1].parse::<u32>().is_ok() {
        return crate::trf!("Every day at {time}", time = format!("{:0>2}:{:0>2}", f[1], f[0]));
    }
    match parse(expr) {
        Ok(_) => crate::i18n::tr("Custom schedule"),
        Err(e) => e,
    }
}

/// Presets for the form.
pub const PRESETS: [(&str, &str); 9] = [
    ("Every minute", "* * * * *"),
    (crate::i18n::mark("Every 5 minutes"), "*/5 * * * *"),
    (crate::i18n::mark("Every 15 minutes"), "*/15 * * * *"),
    ("Every hour", "@hourly"),
    ("Every day at midnight", "@daily"),
    (crate::i18n::mark("Every day at 03:00"), "0 3 * * *"),
    (crate::i18n::mark("Every Sunday"), "@weekly"),
    ("When Localwi starts", "@reboot"),
    (crate::i18n::mark("Always running"), "@service"),
];

/// Lines that start with a schedule; settings (Key = value) and comments are skipped.
pub fn parse_cronical(text: &str) -> Vec<(String, String)> {
    raw_cronical_entries(text).into_iter().map(|(_, s, c)| (s, c)).collect()
}

/// (line, schedule, command), for in-place edits.
pub fn raw_cronical_entries(text: &str) -> Vec<(usize, String, String)> {
    text.lines().enumerate().filter_map(|(i, l)| cronical_line(l).map(|(s, c)| (i, s, c))).collect()
}

fn cronical_line(line: &str) -> Option<(String, String)> {
    let l = line.trim().trim_start_matches('\u{feff}');
    if l.is_empty() || l.starts_with('#') {
        return None;
    }
    if l.starts_with('@') {
        let (sched, cmd) = l.split_once(char::is_whitespace)?;
        return Some((sched.to_string(), cmd.trim().to_string()));
    }
    let first = l.chars().next().unwrap_or(' ');
    if !(first.is_ascii_digit() || first == '*') {
        return None;
    }
    let parts: Vec<&str> = l.split_whitespace().collect();
    if parts.len() <= 5 {
        return None;
    }
    let sched = parts[..5].join(" ");
    let mut rest = l;
    for p in &parts[..5] {
        rest = rest.trim_start();
        rest = &rest[p.len()..];
    }
    Some((sched, rest.trim().to_string()))
}

/// Or why the fields can't make one.
pub fn format_cronical_line(schedule: &str, command: &str) -> Result<String, String> {
    let (schedule, command) = (schedule.split_whitespace().collect::<Vec<_>>().join(" "), command.trim());
    parse(&schedule)?;
    if command.is_empty() {
        return Err(crate::i18n::tr("Type the command to run."));
    }
    if command.contains(['\r', '\n']) {
        return Err(crate::i18n::tr("A task takes one line."));
    }
    let line = format!("{schedule} {command}");
    // It must read back as the same task.
    match cronical_line(&line) {
        Some((s, c)) if s == schedule && c == command => Ok(line),
        _ => Err(crate::i18n::tr("That schedule can't be written to cronical.dat.")),
    }
}

// ---------------------------------------------------------------- scheduler

#[derive(Clone, Debug)]
pub struct Job {
    /// e.g. "project:blog:0" or "localwi:3".
    pub id: String,
    pub owner: String,
    pub schedule: String,
    pub command: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Prepended to Localwi's PATH (the project's PHP version), or empty.
    pub path_first: String,
    pub log: PathBuf,
    /// Skipped while the install's own Cronical.exe runs (it would run it too).
    pub skip_if_cronical: bool,
}

#[derive(Clone, Debug, Default)]
pub struct JobStatus {
    pub last_run: Option<String>,
    pub last_result: Option<String>,
    pub running: bool,
}

#[derive(Default)]
pub struct Shared {
    pub jobs: Vec<Job>,
    pub status: HashMap<String, JobStatus>,
    pub path_env: String,
    pub cronical_running: bool,
}

pub type Scheduler = Arc<Mutex<Shared>>;

struct Running {
    id: String,
    child: Child,
    started: Instant,
    service: bool,
}

fn now_text() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Cronical (a Windows scheduler some installs used) is running. Never on macOS.
#[cfg(not(windows))]
fn cronical_running() -> bool {
    false
}

#[cfg(windows)]
fn cronical_running() -> bool {
    !crate::services::pids_by_image("Cronical.exe").is_empty()
}

fn launch(job: &Job, path_env: &str) -> Result<Child, String> {
    if let Some(p) = job.log.parent() {
        let _ = fs::create_dir_all(p);
    }
    let mut f = OpenOptions::new().create(true).append(true).open(&job.log).map_err(|e| e.to_string())?;
    let _ = writeln!(f, "\n[{}] {} ({})", now_text(), job.command, job.schedule);
    let err = f.try_clone().map_err(|e| e.to_string())?;
    let mut c = crate::platform::shell(&job.command);
    if job.cwd.is_dir() {
        c.current_dir(&job.cwd);
    }
    // Localwi's PATH first; the project's variables can't bring the project folder back.
    let path = if job.path_first.is_empty() { path_env.to_string() } else { crate::platform::join_path_env(&[PathBuf::from(&job.path_first)], path_env) };
    crate::procfile::apply_env(&mut c, &job.env, &path);
    c.stdin(Stdio::null()).stdout(f).stderr(err);
    crate::services::hide_window(&mut c);
    crate::platform::own_group(&mut c);
    c.spawn().map_err(|e| e.to_string())
}

/// Jobs are replaced with `set_jobs`.
pub fn start(ctx: eframe::egui::Context) -> Scheduler {
    let shared: Scheduler = Arc::new(Mutex::new(Shared::default()));
    let s = shared.clone();
    std::thread::spawn(move || {
        let mut running: Vec<Running> = Vec::new();
        let mut last_minute: Option<NaiveDateTime> = None;
        let mut rebooted: Vec<String> = Vec::new();
        let mut last_service_check = Instant::now() - Duration::from_secs(SERVICE_CHECK_SECS);
        loop {
            let now = Local::now().naive_local();
            let minute = now.with_second(0).and_then(|t| t.with_nanosecond(0));
            let (jobs, path_env) = match s.lock() {
                Ok(g) => (g.jobs.clone(), g.path_env.clone()),
                Err(_) => break,
            };
            let mut changed = false;

            // Reap finished jobs and enforce the time limit.
            running.retain_mut(|r| match r.child.try_wait() {
                Ok(Some(st)) => {
                    if let Ok(mut g) = s.lock() {
                        let e = g.status.entry(r.id.clone()).or_default();
                        e.running = false;
                        e.last_result = Some(match st.code() {
                            Some(0) => "OK".into(),
                            Some(c) => crate::trf!("Exit code {c}", c),
                            None => crate::i18n::tr("Ended"),
                        });
                    }
                    changed = true;
                    false
                }
                Ok(None) => {
                    if !r.service && r.started.elapsed() > Duration::from_secs(JOB_TIMEOUT_SECS) {
                        crate::services::kill_tree(&mut r.child);
                        if let Ok(mut g) = s.lock() {
                            let e = g.status.entry(r.id.clone()).or_default();
                            e.running = false;
                            e.last_result = Some(crate::i18n::tr("Stopped after 1 hour"));
                        }
                        changed = true;
                        return false;
                    }
                    true
                }
                Err(_) => false,
            });
            // Removed or edited jobs: stop their services.
            running.retain_mut(|r| {
                let keep = jobs.iter().any(|j| j.id == r.id);
                if !keep {
                    crate::services::kill_tree(&mut r.child);
                }
                keep
            });

            let check_cronical = jobs.iter().any(|j| j.skip_if_cronical);
            let new_minute = minute.is_some() && minute != last_minute;
            if new_minute && check_cronical {
                let on = cronical_running();
                if let Ok(mut g) = s.lock() {
                    g.cronical_running = on;
                }
            }
            let cronical_on = s.lock().map(|g| g.cronical_running).unwrap_or(false);
            let service_tick = last_service_check.elapsed() >= Duration::from_secs(SERVICE_CHECK_SECS);
            if service_tick {
                last_service_check = Instant::now();
            }

            for job in &jobs {
                if job.skip_if_cronical && cronical_on {
                    continue;
                }
                let Ok(sched) = parse(&job.schedule) else { continue };
                let due = match sched.kind {
                    Kind::Timed => new_minute && minute.is_some_and(|m| sched.matches(&m)),
                    Kind::Reboot => !rebooted.contains(&job.id),
                    Kind::Service => service_tick && !running.iter().any(|r| r.id == job.id),
                };
                if !due {
                    continue;
                }
                if sched.kind == Kind::Reboot {
                    rebooted.push(job.id.clone());
                }
                // A timed job still running isn't started twice.
                if running.iter().any(|r| r.id == job.id) {
                    continue;
                }
                let result = launch(job, &path_env);
                if let Ok(mut g) = s.lock() {
                    let e = g.status.entry(job.id.clone()).or_default();
                    e.last_run = Some(now_text());
                    match &result {
                        Ok(_) => {
                            e.running = true;
                            e.last_result = Some("Running".into());
                        }
                        Err(err) => {
                            e.running = false;
                            e.last_result = Some(crate::trf!("Couldn't start: {err}", err));
                        }
                    }
                }
                if let Ok(child) = result {
                    running.push(Running { id: job.id.clone(), child, started: Instant::now(), service: sched.kind == Kind::Service });
                }
                changed = true;
            }
            if new_minute {
                last_minute = minute;
            }
            if changed {
                ctx.request_repaint();
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
    });
    shared
}

/// Keeps status for jobs that remain.
pub fn set_jobs(s: &Scheduler, jobs: Vec<Job>, path_env: String) {
    if let Ok(mut g) = s.lock() {
        let ids: Vec<String> = jobs.iter().map(|j| j.id.clone()).collect();
        g.status.retain(|k, _| ids.contains(k));
        g.jobs = jobs;
        g.path_env = path_env;
    }
}

pub fn next_run_text(expr: &str) -> String {
    match parse(expr) {
        Ok(s) => match s.kind {
            Kind::Reboot => crate::i18n::tr("When Localwi starts"),
            Kind::Service => crate::i18n::tr("Kept running"),
            Kind::Timed => s.next_after(Local::now().naive_local()).map(|t| t.format("%a %d %b %H:%M").to_string()).unwrap_or_else(|| crate::i18n::tr("Never")),
        },
        Err(_) => crate::i18n::tr("Invalid schedule"),
    }
}

pub fn cronical_file(root: &Path) -> PathBuf {
    root.join("bin").join("cronical").join("cronical.dat")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn cronical_lines_edit_in_place() {
        let text = "# Cronical\r\nRunAsService = false\r\n*/5 * * * * php wp-cron.php\r\n@daily backup.bat\r\n";
        let raw = raw_cronical_entries(text);
        assert_eq!(raw, vec![(2, "*/5 * * * *".to_string(), "php wp-cron.php".to_string()), (3, "@daily".to_string(), "backup.bat".to_string())]);
        let line = format_cronical_line("0  3 * * *", "php artisan backup").unwrap();
        assert_eq!(line, "0 3 * * * php artisan backup");
        let edited = crate::procfile::set_line(text, Some(2), Some(&line));
        assert_eq!(edited, "# Cronical\r\nRunAsService = false\r\n0 3 * * * php artisan backup\r\n@daily backup.bat\r\n");
        assert_eq!(parse_cronical(&edited).len(), 2);
        assert!(format_cronical_line("nonsense", "x").is_err());
        assert!(format_cronical_line("* * * * *", "").is_err());
        assert_eq!(format_cronical_line("@hourly", "a.bat").unwrap(), "@hourly a.bat");
    }

    fn t(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, 0).unwrap()
    }

    #[test]
    fn schedules() {
        let every5 = parse("*/5 * * * *").unwrap();
        assert!(every5.matches(&t(2026, 11, 16, 10, 35)));
        assert!(!every5.matches(&t(2026, 11, 16, 10, 36)));
        assert_eq!(every5.next_after(t(2026, 11, 16, 10, 36)), Some(t(2026, 11, 16, 10, 40)));
        let wk = parse("30 2 * * sat,sun").unwrap();
        // 2026-11-16 is a Monday; next Saturday is the 21st.
        assert_eq!(wk.next_after(t(2026, 11, 16, 0, 0)), Some(t(2026, 11, 21, 2, 30)));
        let both = parse("0 8,17 * * *").unwrap();
        assert_eq!(both.next_after(t(2026, 11, 16, 9, 0)), Some(t(2026, 11, 16, 17, 0)));
        assert_eq!(parse("@daily").unwrap().next_after(t(2026, 12, 31, 23, 59)), Some(t(2027, 1, 1, 0, 0)));
        assert_eq!(parse("@reboot").unwrap().kind, Kind::Reboot);
        assert!(parse("61 * * * *").is_err());
        assert!(parse("* * *").is_err());
        assert_eq!(describe("*/15 * * * *"), "Every 15 minutes");
        assert_eq!(describe("0 3 * * *"), "Every day at 03:00");
    }

    #[test]
    fn cronical_examples() {
        let text =
            "# *    *    * * *        cmd /c echo Every minute\nRunMissedJobs = true\n*/5  *    * * *        cmd /c echo Five\n@hourly  cmd /c echo Hour\n";
        let jobs = parse_cronical(text);
        assert_eq!(jobs, vec![("*/5 * * * *".to_string(), "cmd /c echo Five".to_string()), ("@hourly".to_string(), "cmd /c echo Hour".to_string())]);
        // The install's real file parses cleanly.
        if let Ok(real) = std::fs::read_to_string(r"C:\localwi\bin\cronical\cronical.dat") {
            for (s, _) in parse_cronical(&real) {
                assert!(parse(&s).is_ok(), "{s}");
            }
        }
    }
}
