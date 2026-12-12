//! WordPress module: audits every WordPress project (versions against wordpress.org, PHP end
//! of life, known vulnerabilities, checksums, PHP/WP compatibility, health) and updates them
//! with copies and a rollback (update.rs).

pub mod audit;
pub mod status;
pub mod update;
pub mod upstream;
pub mod wpcli;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use audit::{CompKind, Component, SiteAudit};
use status::Status;
use update::{GitMode, Item, ItemKind, ItemStatus, RunRecord};
use upstream::{Cache, Need};

#[derive(Clone, Debug)]
pub struct Target {
    pub name: String,
    pub root: PathBuf,
    pub site_url: Option<String>,
    /// When the webservice runs.
    pub web: Option<audit::Target>,
}

#[derive(Clone, Debug, Default)]
pub struct Run {
    pub cancel: Option<super::AuditCancel>,
    pub running: bool,
    pub steps: HashMap<String, String>,
    /// "Checking wordpress.org..." after the sites.
    pub phase: String,
    /// Updates: every site of the run, in order.
    pub queue: super::Queue,
    /// Taken by the app for a toast.
    pub finished: Option<String>,
}

pub struct Module {
    pub audits: Arc<Mutex<HashMap<String, SiteAudit>>>,
    pub cache: Arc<Mutex<Cache>>,
    pub run: Arc<Mutex<Run>>,
    pub selected: Option<String>,
    pub show_current: bool,
    /// Also compare files with wordpress.org's checksums (slower).
    pub integrity: bool,
    /// Newest last.
    pub runs: Arc<Mutex<Vec<RunRecord>>>,
    /// (site, kind, slug)
    pub picks: HashSet<(String, ItemKind, String)>,
    /// Sites ticked in the Sites tab.
    pub chosen: HashSet<String>,
    /// Plugins and themes (slugs) opened into one line per site.
    pub open_groups: HashSet<String>,
    pub git_mode: GitMode,
    pub tab: Tab,
    /// None: every site.
    pub site_filter: Option<String>,
    pub status_filter: StatusFilter,
    /// (site, id)
    pub open_run: Option<(String, String)>,
    /// Waiting for confirmation: (site, run id).
    pub confirm_rollback: Option<(String, String)>,
    /// WP-CLI install already tried this session (not retried after a failure).
    pub cli_auto_install: bool,
    /// `wp` (wp.bat and PATH) already checked this session.
    pub cli_setup_checked: bool,
    /// For a toast.
    pub cli_note: Arc<Mutex<Option<Result<String, String>>>>,
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Options {
    pub show_current: bool,
    pub integrity: bool,
    pub git_mode: GitMode,
}

impl Default for Options {
    fn default() -> Self {
        Options { show_current: false, integrity: true, git_mode: GitMode::None }
    }
}

impl Module {
    pub fn options(&self) -> Options {
        Options { show_current: self.show_current, integrity: self.integrity, git_mode: self.git_mode }
    }

    pub fn save_options_if_changed(&self, before: Options) {
        let now = self.options();
        if now != before {
            super::save_json(super::ModuleKind::WordPress, "options.json", &now);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Sites,
    Core,
    Plugins,
    Themes,
    History,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusFilter {
    #[default]
    All,
    UpToDate,
    Minor,
    Major,
    Closed,
    Eol,
    Unknown,
}

impl StatusFilter {
    pub const ALL: [StatusFilter; 7] =
        [StatusFilter::All, StatusFilter::UpToDate, StatusFilter::Minor, StatusFilter::Major, StatusFilter::Closed, StatusFilter::Eol, StatusFilter::Unknown];

    pub fn label(self) -> &'static str {
        match self {
            StatusFilter::All => crate::i18n::trs("Any status"),
            StatusFilter::UpToDate => crate::i18n::trs("Up to date"),
            StatusFilter::Minor => crate::i18n::trs("Update available"),
            StatusFilter::Major => crate::i18n::trs("Major update available"),
            StatusFilter::Closed => crate::i18n::trs("Closed on wordpress.org"),
            StatusFilter::Eol => crate::i18n::trs("End of life"),
            StatusFilter::Unknown => crate::i18n::trs("Not on wordpress.org"),
        }
    }

    pub fn matches(self, st: Status) -> bool {
        match self {
            StatusFilter::All => true,
            StatusFilter::UpToDate => st == Status::UpToDate,
            StatusFilter::Minor => st == Status::OutdatedMinor,
            StatusFilter::Major => st == Status::OutdatedMajor,
            StatusFilter::Closed => st == Status::Closed,
            StatusFilter::Eol => st == Status::Eol,
            StatusFilter::Unknown => st == Status::Unknown,
        }
    }
}

pub struct Job {
    pub target: Target,
    pub items: Vec<Item>,
    pub mode: GitMode,
}

impl Module {
    pub fn load() -> Module {
        let audits = super::load_json(super::ModuleKind::WordPress, "audits.json");
        let opts: Options = super::load_json(super::ModuleKind::WordPress, "options.json");
        Module {
            audits: Arc::new(Mutex::new(audits)),
            cache: Arc::new(Mutex::new(Cache::load())),
            run: Default::default(),
            selected: None,
            show_current: opts.show_current,
            integrity: opts.integrity,
            runs: Arc::new(Mutex::new(update::load_runs())),
            picks: HashSet::new(),
            chosen: HashSet::new(),
            open_groups: HashSet::new(),
            git_mode: opts.git_mode,
            tab: Tab::Sites,
            site_filter: None,
            status_filter: StatusFilter::All,
            open_run: None,
            confirm_rollback: None,
            cli_auto_install: false,
            cli_setup_checked: false,
            cli_note: Default::default(),
        }
    }

    /// One background slot: audits, updates and rollbacks don't overlap.
    fn begin(&self) -> bool {
        match self.run.lock() {
            Ok(mut r) if !r.running => {
                *r = Run { running: true, ..Default::default() };
                true
            }
            _ => false,
        }
    }

    pub fn update(&self, jobs: Vec<Job>, skipped: Vec<(String, String)>, wp: wpcli::Wp, git: Option<PathBuf>, integrity: bool, ctx: eframe::egui::Context) {
        if jobs.is_empty() || !self.begin() {
            return;
        }
        let mut queue: super::Queue = jobs.iter().map(|j| (j.target.name.clone(), super::Slot::Waiting)).collect();
        queue.extend(skipped.into_iter().map(|(n, why)| (n, super::Slot::Skipped(why))));
        if let Ok(mut r) = self.run.lock() {
            r.queue = queue;
        }
        let (audits, runs, run) = (self.audits.clone(), self.runs.clone(), self.run.clone());
        std::thread::spawn(move || {
            let mut lanes = super::lanes(jobs, |j: &Job| j.target.root.as_path());
            lanes.reverse();
            let lanes = Arc::new(Mutex::new(lanes));
            let notes = Arc::new(Mutex::new(Vec::<String>::new()));
            std::thread::scope(|sc| {
                for _ in 0..2 {
                    let (lanes, audits, runs, run, notes, wp, git, ctx) =
                        (lanes.clone(), audits.clone(), runs.clone(), run.clone(), notes.clone(), wp.clone(), git.clone(), ctx.clone());
                    sc.spawn(move || {
                        while let Some(lane) = lanes.lock().ok().and_then(|mut q| q.pop()) {
                            for job in lane {
                                let name = job.target.name.clone();
                                let step = |s: &str| {
                                    if let Ok(mut r) = run.lock() {
                                        r.steps.insert(name.clone(), s.to_string());
                                        super::set_slot(&mut r.queue, &name, super::Slot::Active);
                                    }
                                    ctx.request_repaint();
                                };
                                step("Starting");
                                let wp = wp.for_site(&job.target);
                                let rec = update::update_site(&wp, git.as_deref(), &job.target, job.items, job.mode, &step);
                                let bad = rec.broke_site() || rec.error.is_some() || rec.count(ItemStatus::Failed) > 0;
                                let note = if rec.broke_site() {
                                    format!("{name} stopped answering after the update: roll it back in History.")
                                } else if let Some(e) = &rec.error {
                                    format!("{name}: {e}")
                                } else {
                                    format!("{name}: {}.", rec.summary())
                                };
                                let slot = match &rec.error {
                                    Some(e) => super::Slot::Failed(e.clone()),
                                    None if bad => super::Slot::Failed(rec.summary()),
                                    None => super::Slot::Done(rec.summary()),
                                };
                                if let Ok(mut n) = notes.lock() {
                                    n.push(note);
                                }
                                if let Ok(mut l) = runs.lock() {
                                    l.push(rec);
                                    update::save_runs(&l);
                                }
                                step("Auditing again");
                                let a = audit::audit_site(Some(&wp), &job.target.root, job.target.web.as_ref(), integrity, &step);
                                if let Ok(mut m) = audits.lock() {
                                    m.insert(name.clone(), a);
                                    save_audits(&m);
                                }
                                if let Ok(mut r) = run.lock() {
                                    r.steps.remove(&name);
                                    super::set_slot(&mut r.queue, &name, slot);
                                }
                                ctx.request_repaint();
                            }
                        }
                    });
                }
            });
            let notes = notes.lock().map(|n| n.join(" ")).unwrap_or_default();
            if let Ok(mut r) = run.lock() {
                let queue = std::mem::take(&mut r.queue);
                *r = Run { finished: Some(format!("Update finished. {notes}")), queue, ..Default::default() };
            }
            ctx.request_repaint();
        });
    }

    /// Then audit the site again.
    pub fn rollback(&self, target: Target, id: &str, wp: wpcli::Wp, git: Option<PathBuf>, ctx: eframe::egui::Context) {
        let Some(rec) = self.runs.lock().ok().and_then(|l| l.iter().find(|r| r.id == id && r.site == target.name).cloned()) else { return };
        if !rec.can_roll_back() || !self.begin() {
            return;
        }
        let (audits, runs, run) = (self.audits.clone(), self.runs.clone(), self.run.clone());
        std::thread::spawn(move || {
            let name = target.name.clone();
            let step = |s: &str| {
                if let Ok(mut r) = run.lock() {
                    r.steps.insert(name.clone(), s.to_string());
                }
                ctx.request_repaint();
            };
            let wp = wp.for_site(&target);
            let (ok, log) = update::rollback(&wp, git.as_deref(), &target.root, &rec, &step);
            let after = match target.web.as_ref().map(audit::check_health) {
                Some(h) if h.ok => " The site answers again.",
                Some(_) => " The site still doesn't answer.",
                None => "",
            };
            if let Ok(mut l) = runs.lock() {
                if let Some(r) = l.iter_mut().find(|r| r.id == rec.id && r.site == rec.site) {
                    r.rollback = Some(format!("{log}{after}"));
                }
                update::save_runs(&l);
            }
            step("Auditing again");
            let a = audit::audit_site(Some(&wp), &target.root, target.web.as_ref(), false, &step);
            if let Ok(mut m) = audits.lock() {
                m.insert(name.clone(), a);
                save_audits(&m);
            }
            let msg = if ok { format!("{name} was rolled back.{after}") } else { format!("{name}: the rollback didn't finish cleanly; see History.") };
            if let Ok(mut r) = run.lock() {
                *r = Run { finished: Some(msg), ..Default::default() };
            }
            ctx.request_repaint();
        });
    }

    pub fn running(&self) -> bool {
        self.run.lock().is_ok_and(|r| r.running)
    }

    /// `workers` at a time.
    pub fn audit(&self, targets: Vec<Target>, wp: Option<wpcli::Wp>, integrity: bool, workers: usize, ctx: eframe::egui::Context) {
        if targets.is_empty() || !self.begin() {
            return;
        }
        let cancel = super::AuditCancel::default();
        let mut wp = wp;
        if let Some(w) = &mut wp {
            w.cancel = Some(cancel.clone());
        }
        if let Ok(mut r) = self.run.lock() {
            r.cancel = Some(cancel.clone());
        }
        let (audits, cache, run) = (self.audits.clone(), self.cache.clone(), self.run.clone());
        std::thread::spawn(move || {
            let count = targets.len();
            let names: Vec<_> = targets.iter().map(|t| t.name.clone()).collect();
            let queue = Arc::new(Mutex::new(targets));
            std::thread::scope(|sc| {
                for _ in 0..workers.max(1) {
                    let cancel = &cancel;
                    let (queue, audits, run, wp, ctx) = (queue.clone(), audits.clone(), run.clone(), wp.clone(), ctx.clone());
                    sc.spawn(move || {
                        while let Some(t) = queue.lock().ok().and_then(|mut q| q.pop()) {
                            if cancel.requested() {
                                break;
                            }
                            let step = |s: &str| {
                                if let Ok(mut r) = run.lock() {
                                    r.steps.insert(t.name.clone(), s.to_string());
                                }
                                ctx.request_repaint();
                            };
                            let scoped_wp = wp.as_ref().map(|w| w.for_site(&t));
                            let a = audit::audit_interruptible(scoped_wp.as_ref(), &t.root, t.web.as_ref(), integrity, &step, cancel);
                            if cancel.requested() {
                                break;
                            }
                            if let Ok(mut m) = audits.lock() {
                                m.insert(t.name.clone(), a);
                            }
                            if let Ok(mut r) = run.lock() {
                                r.steps.remove(&t.name);
                            }
                            ctx.request_repaint();
                        }
                    });
                }
            });
            let selected: Vec<SiteAudit> = audits.lock().map(|m| names.iter().filter_map(|n| m.get(n).cloned()).collect()).unwrap_or_default();
            let wanted = needs(&selected);
            let stale = cache.lock().map(|c| c.stale(&wanted)).unwrap_or_default();
            let set_phase = |p: String| {
                if let Ok(mut r) = run.lock() {
                    r.phase = p;
                }
                ctx.request_repaint();
            };
            let errors = upstream::refresh(&cache, stale, &cancel, &|d, n| set_phase(format!("Checking wordpress.org and vulnerability reports ({d}/{n})")));
            if let Ok(c) = cache.lock() {
                c.save();
            }
            if let Ok(m) = audits.lock() {
                save_audits(&m);
            }
            let msg = if cancel.requested() {
                "WordPress audit canceled.".into()
            } else if errors.is_empty() {
                format!("WordPress audit finished: {count} site(s).")
            } else {
                format!("WordPress audit finished ({count} site(s)), but some public sources didn't answer: {}", errors[0])
            };
            if let Ok(mut r) = run.lock() {
                *r = Run { finished: Some(msg), ..Default::default() };
            }
            ctx.request_repaint();
        });
    }
}

pub fn save_audits(m: &HashMap<String, SiteAudit>) {
    super::save_json(super::ModuleKind::WordPress, "audits.json", m);
}

pub fn needs(audits: &[SiteAudit]) -> Vec<Need> {
    let mut v = vec![Need::Core, Need::Php];
    for a in audits {
        if a.classicpress {
            v.push(Need::ClassicPress);
        } else if let Some(c) = &a.core {
            if upstream::safe_slug(c) {
                v.push(Need::Vulns(format!("core:{c}")));
            }
        }
        for c in a.components.iter().filter(|c| c.kind != CompKind::MuPlugin && upstream::safe_slug(&c.slug)) {
            let key = format!("{}:{}", c.kind.key(), c.slug);
            v.push(Need::Item(key.clone()));
            v.push(Need::Vulns(key));
        }
    }
    let mut seen = std::collections::HashSet::new();
    v.retain(|n| seen.insert(n.clone()));
    v
}

/// "WordPress" or "ClassicPress".
pub fn core_name(a: &SiteAudit) -> &'static str {
    if a.classicpress {
        "ClassicPress"
    } else {
        "WordPress"
    }
}

/// (status, latest). ClassicPress is semver (first number is major); WordPress's major is the
/// first two parts (6.8 -> 6.9).
pub fn core_status(a: &SiteAudit, cache: &Cache) -> (Status, Option<String>) {
    if a.classicpress {
        status::evaluate(a.core.as_deref(), cache.cp_latest.as_ref().map(|(v, _)| v.as_str()), None, false, 1)
    } else {
        status::evaluate(a.core.as_deref(), cache.core_latest.as_ref().map(|(v, _)| v.as_str()), a.core_update.as_deref(), false, 2)
    }
}

/// WordPress only: the database lists WordPress versions.
pub fn core_vulns<'a>(a: &SiteAudit, cache: &'a Cache) -> Vec<&'a upstream::Vuln> {
    match (&a.core, a.classicpress) {
        (Some(c), false) => cache.vulns.get(&format!("core:{c}")).map(|(l, _)| l.iter().collect()).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Needs WP-CLI to have read the site.
pub fn updatable(a: &SiteAudit, cache: &Cache) -> Vec<Item> {
    let mut out = Vec::new();
    if a.method != "wp-cli" {
        return out;
    }
    if let Some(core) = &a.core {
        let (st, l) = core_status(a, cache);
        if matches!(st, Status::OutdatedMinor | Status::OutdatedMajor) {
            out.push(Item { kind: ItemKind::Core, slug: core_name(a).to_lowercase(), name: core_name(a).into(), from: Some(core.clone()), to: l });
        }
    }
    for c in &a.components {
        let kind = match c.kind {
            CompKind::Plugin => ItemKind::Plugin,
            CompKind::Theme => ItemKind::Theme,
            CompKind::MuPlugin => continue,
        };
        let (st, l) = comp_status(c, cache);
        if matches!(st, Status::OutdatedMinor | Status::OutdatedMajor) && update::path_safe(&c.slug) {
            out.push(Item { kind, slug: c.slug.clone(), name: c.name.clone(), from: c.version.clone(), to: l });
        }
    }
    out
}

/// One thing that needs attention on a site.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// 80+ critical, 30+ warning, below: note.
    pub weight: u32,
    pub area: &'static str,
    pub subject: String,
    pub text: String,
    pub link: Option<String>,
}

pub fn level(weight: u32) -> u8 {
    match weight {
        80.. => 2,
        30.. => 1,
        _ => 0,
    }
}

/// (status, latest) against wordpress.org.
pub fn comp_status(c: &Component, cache: &Cache) -> (Status, Option<String>) {
    if c.kind == CompKind::MuPlugin {
        return (Status::Unknown, None);
    }
    let item = if c.not_from_wporg() { None } else { cache.items.get(&format!("{}:{}", c.kind.key(), c.slug)) };
    status::evaluate(c.version.as_deref(), item.and_then(|i| i.latest.as_deref()), c.update.as_deref(), item.is_some_and(|i| i.closed), 1)
}

pub fn comp_vulns<'a>(c: &Component, cache: &'a Cache) -> Vec<&'a upstream::Vuln> {
    let Some(v) = c.version.as_deref() else { return Vec::new() };
    if c.not_from_wporg() {
        return Vec::new();
    }
    cache.vulns.get(&format!("{}:{}", c.kind.key(), c.slug)).map(|(l, _)| l.iter().filter(|x| x.affects(v)).collect()).unwrap_or_default()
}

/// The most serious vulnerability and the count. (weight, text, link)
fn vuln_summary(list: &[&upstream::Vuln], active: bool) -> Option<(u32, String, Option<String>)> {
    let worst = list.iter().max_by_key(|v| v.weight())?;
    let w = if active { worst.weight() } else { worst.weight() * 2 / 3 };
    let sev = if worst.severity.is_empty() { "unrated".to_string() } else { worst.severity.clone() };
    let text =
        if list.len() == 1 { format!("{} [{sev}]", worst.title) } else { format!("{} known vulnerabilities; worst: {} [{sev}]", list.len(), worst.title) };
    Some((w, text, worst.link.clone()))
}

/// Most serious first.
pub fn findings(a: &SiteAudit, cache: &Cache, today: &str) -> Vec<Finding> {
    let mut out: Vec<Finding> = Vec::new();
    let mut add = |weight: u32, area: &'static str, subject: &str, text: String, link: Option<String>| {
        if weight > 0 {
            out.push(Finding { weight, area, subject: subject.to_string(), text, link });
        }
    };
    // Core
    if let Some(core) = &a.core {
        let (st, l) = core_status(a, cache);
        if matches!(st, Status::OutdatedMinor | Status::OutdatedMajor) {
            add(status::severity("core", st, true), "Core", core_name(a), format!("{core} \u{2192} {} ({})", l.unwrap_or_default(), st.label()), None);
        }
        if let Some((w, text, link)) = vuln_summary(&core_vulns(a, cache), true) {
            add(w, "Security", core_name(a), text, link);
        }
    }
    // PHP
    if let Some(php) = &a.php {
        let cycles = cache.php.as_ref().map(|(c, _)| c.as_slice()).unwrap_or(&[]);
        let (st, l) = status::evaluate_php(php, cycles, today);
        match st {
            Status::Eol => add(status::severity("php", st, true), "PHP", "PHP", format!("PHP {} is past its end of life", status::branch(php, 2)), None),
            Status::OutdatedMinor => add(status::severity("php", st, true), "PHP", "PHP", format!("{php} \u{2192} {}", l.unwrap_or_default()), None),
            _ => {}
        }
    }
    // Plugins and themes
    for c in &a.components {
        let label = if c.name.is_empty() { c.slug.clone() } else { c.name.clone() };
        let kind = c.kind.key();
        let (st, l) = comp_status(c, cache);
        match st {
            Status::Closed => {
                add(status::severity(kind, st, c.active()), c.kind.label(), &label, "closed on wordpress.org (no more updates there)".into(), None)
            }
            Status::OutdatedMinor | Status::OutdatedMajor => add(
                status::severity(kind, st, c.active()),
                c.kind.label(),
                &label,
                format!("{} \u{2192} {}{}", c.version.clone().unwrap_or_default(), l.unwrap_or_default(), if c.active() { "" } else { " (inactive)" }),
                None,
            ),
            _ => {}
        }
        if let Some((w, text, link)) = vuln_summary(&comp_vulns(c, cache), c.active()) {
            add(w, "Security", &label, if c.active() { text } else { format!("{text} (inactive)") }, link);
        }
        // Compatibility
        if let Some(item) = cache.items.get(&format!("{kind}:{}", c.slug)) {
            if let (Some(req), Some(php)) = (&item.requires_php, &a.php) {
                if status::compare(php, req).is_lt() {
                    add(60, "Compatibility", &label, format!("its latest version requires PHP {req}; the site runs {php}"), None);
                }
            }
            if let (Some(tested), Some(core)) = (&item.tested, &a.core) {
                if status::branch(tested, 2) != status::branch(core, 2) && status::compare(tested, core).is_lt() {
                    add(5, "Compatibility", &label, format!("tested up to WordPress {tested} (site: {core})"), None);
                }
            }
        }
    }
    // Integrity
    if let Some(i) = &a.integrity {
        if !i.core.is_empty() {
            add(
                88,
                "Integrity",
                "WordPress core",
                format!("{} file(s) differ from wordpress.org: {}", i.core.len(), i.core.first().cloned().unwrap_or_default()),
                None,
            );
        }
        let mut by_plugin: HashMap<&str, Vec<&str>> = HashMap::new();
        for (p, f) in &i.plugins {
            by_plugin.entry(p.as_str()).or_default().push(f.as_str());
        }
        for (p, files) in by_plugin {
            add(75, "Integrity", p, format!("{} file(s) differ from wordpress.org: {}", files.len(), files[0]), None);
        }
        if !i.missing.is_empty() {
            add(10, "Integrity", "WordPress core", format!("{} core file(s) missing: {}", i.missing.len(), i.missing.join(", ")), None);
        }
        if let Some(e) = &i.error {
            add(20, "Integrity", "Checksums", e.clone(), None);
        }
    }
    // Health
    if let Some(h) = &a.health {
        for (path, code, note) in h.checks.iter().filter(|(_, _, n)| !n.is_empty()) {
            add(95, "Health", path, format!("{note} (HTTP {code})"), None);
        }
    }
    for e in &a.errors {
        add(25, "Audit", "Audit", e.clone(), None);
    }
    out.sort_by(|x, y| y.weight.cmp(&x.weight).then(x.subject.cmp(&y.subject)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp(slug: &str, v: &str, status: &str) -> Component {
        Component {
            kind: CompKind::Plugin,
            slug: slug.into(),
            name: String::new(),
            version: Some(v.into()),
            status: status.into(),
            update: None,
            update_uri: None,
        }
    }

    /// Needs a real site: LOCALWI_PHP=<php.exe> LOCALWI_WP_SITE=<folder>
    /// cargo test real_wp_audit -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_wp_audit() {
        let php = std::env::var("LOCALWI_PHP").expect("LOCALWI_PHP");
        let site = std::env::var("LOCALWI_WP_SITE").expect("LOCALWI_WP_SITE");
        let root = std::env::temp_dir().join("localwi-wp-audit");
        if crate::tools::path(&root, crate::tools::Tool::WpCli).is_none() {
            println!("{}", crate::tools::install_now(crate::tools::Tool::WpCli, &root, &|_| {}).unwrap());
        }
        let wp = wpcli::Wp::with(php.into(), crate::tools::path(&root, crate::tools::Tool::WpCli).unwrap(), root.join("cache"));
        let t = std::time::Instant::now();
        let a = audit::audit_site(Some(&wp), std::path::Path::new(&site), None, true, &|s| println!("  {s}"));
        println!(
            "method={} core={:?} update={:?} php={:?} url={:?} comps={} errors={:?} ({:?})",
            a.method,
            a.core,
            a.core_update,
            a.php,
            a.url,
            a.components.len(),
            a.errors,
            t.elapsed()
        );
        println!("integrity={:?}", a.integrity);
        let cache = Arc::new(Mutex::new(Cache::default()));
        let wanted = needs(std::slice::from_ref(&a));
        let n = wanted.len();
        let errs = upstream::refresh(&cache, wanted, &Default::default(), &|_, _| {});
        println!("looked up {n}, errors {errs:?} ({:?})", t.elapsed());
        let c = cache.lock().unwrap().clone();
        println!("core latest {:?}, php cycles {}", c.core_latest, c.php.as_ref().map(|p| p.0.len()).unwrap_or(0));
        for f in findings(&a, &c, &chrono::Local::now().format("%Y-%m-%d").to_string()) {
            println!("[{:>3}] {:<13} {:<30} {}", f.weight, f.area, f.subject, f.text);
        }
        // LOCALWI_WP_OUT=<folder>: keep the result as the app stores it (for screenshots).
        if let Ok(out) = std::env::var("LOCALWI_WP_OUT") {
            let out = std::path::PathBuf::from(out);
            std::fs::create_dir_all(&out).unwrap();
            let file = out.join("audits.json");
            let mut all: HashMap<String, SiteAudit> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let name = std::path::Path::new(&site).file_name().unwrap().to_string_lossy().to_string();
            all.insert(name, a.clone());
            std::fs::write(&file, serde_json::to_string(&all).unwrap()).unwrap();
            let mut merged: Cache = std::fs::read_to_string(out.join("upstream.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            merged.core_latest = c.core_latest.clone();
            merged.cp_latest = c.cp_latest.clone().or(merged.cp_latest);
            merged.php = c.php.clone();
            merged.items.extend(c.items.clone());
            merged.vulns.extend(c.vulns.clone());
            std::fs::write(out.join("upstream.json"), serde_json::to_string(&merged).unwrap()).unwrap();
        }
        assert!(a.core.is_some() && !a.components.is_empty());
        assert!(c.core_latest.is_some());
        assert!(errs.is_empty());
    }

    #[test]
    fn findings_rank_the_serious_first() {
        let mut cache = Cache { core_latest: Some(("6.8.1".into(), 0)), ..Default::default() };
        cache.items.insert("plugin:cf7".into(), upstream::Item { latest: Some("6.0".into()), requires_php: Some("8.5".into()), ..Default::default() });
        cache.items.insert("plugin:old".into(), upstream::Item { closed: true, ..Default::default() });
        cache.vulns.insert(
            "plugin:cf7".into(),
            (
                vec![upstream::Vuln {
                    title: "RCE".into(),
                    max: Some("5.3.2".into()),
                    max_op: Some("lt".into()),
                    severity: "critical".into(),
                    ..Default::default()
                }],
                0,
            ),
        );
        let a = SiteAudit {
            core: Some("6.8.0".into()),
            php: Some("8.4.1".into()),
            components: vec![comp("cf7", "5.3.1", "active"), comp("old", "1.0", "inactive"), comp("fine", "2.0", "active")],
            integrity: Some(audit::Integrity { core: vec!["wp-includes/x.php".into()], ..Default::default() }),
            ..Default::default()
        };
        let f = findings(&a, &cache, "2026-11-17");
        let areas: Vec<(&str, &str)> = f.iter().map(|x| (x.area, x.subject.as_str())).collect();
        assert_eq!(areas[0], ("Security", "cf7"));
        assert_eq!(areas[1], ("Integrity", "WordPress core"));
        assert!(areas.contains(&("Core", "WordPress")));
        assert!(areas.contains(&("Compatibility", "cf7")));
        assert!(areas.contains(&("Plugin", "old")), "closed, inactive: still listed");
        assert!(!areas.iter().any(|(_, s)| *s == "fine"));
    }

    /// "Update URI: false" (a fork): the wordpress.org plugin with that slug isn't it.
    #[test]
    fn a_fork_is_not_compared_with_wporg() {
        let mut cache = Cache::default();
        cache.items.insert("plugin:login-with-google".into(), upstream::Item { latest: Some("1.4.5".into()), ..Default::default() });
        let mut c = comp("login-with-google", "1.4.4", "active");
        assert_eq!(comp_status(&c, &cache).0, Status::OutdatedMinor);
        c.update_uri = Some("false".into());
        assert!(!matches!(comp_status(&c, &cache).0, Status::OutdatedMinor | Status::OutdatedMajor));
        let a = SiteAudit { method: "wp-cli".into(), components: vec![c.clone()], ..Default::default() };
        assert!(updatable(&a, &cache).is_empty());
        // Still on wordpress.org.
        c.update_uri = Some("https://wordpress.org/plugins/login-with-google/".into());
        assert!(!c.not_from_wporg());
        c.update_uri = Some("w.org/plugin/login-with-google".into());
        assert!(!c.not_from_wporg());
    }
}
