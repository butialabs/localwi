//! Security Audit module: Composer and npm packages of every project. Lock files give the
//! installed versions (scan.rs); Packagist, the npm registry and OSV.dev give newer releases
//! and known vulnerabilities (upstream.rs). Updates go one package at a time, with git commits
//! and a rollback (update.rs).

pub mod scan;
pub mod update;
pub mod upstream;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::modules::gitops::GitMode;
use crate::modules::wordpress::status;
use scan::{Eco, EcoScan};
use update::{Item, RunRecord};
use upstream::{Advisory, Cache, Needs};

#[derive(Clone, Debug)]
pub struct Target {
    pub name: String,
    pub root: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectAudit {
    /// "2026-11-17 15:40"
    pub at: String,
    pub ecos: BTreeMap<Eco, EcoScan>,
}

#[derive(Clone, Debug, Default)]
pub struct Run {
    pub cancel: Option<super::AuditCancel>,
    pub running: bool,
    pub steps: HashMap<String, String>,
    pub phase: String,
    pub queue: super::Queue,
    /// Taken by the app for a toast.
    pub finished: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Projects,
    Security,
    Updates,
    History,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeverityFilter {
    #[default]
    All,
    Critical,
    High,
    Moderate,
    Low,
    Unrated,
}

impl SeverityFilter {
    pub const ALL: [SeverityFilter; 6] =
        [SeverityFilter::All, SeverityFilter::Critical, SeverityFilter::High, SeverityFilter::Moderate, SeverityFilter::Low, SeverityFilter::Unrated];

    pub fn label(self) -> &'static str {
        match self {
            SeverityFilter::All => crate::i18n::trs("All severities"),
            SeverityFilter::Critical => crate::i18n::trs("Critical"),
            SeverityFilter::High => crate::i18n::trs("High"),
            SeverityFilter::Moderate => crate::i18n::trs("Moderate"),
            SeverityFilter::Low => crate::i18n::trs("Low"),
            SeverityFilter::Unrated => crate::i18n::trs("Not rated"),
        }
    }

    /// Weight: critical 4 ... unrated 0.
    pub fn matches(self, rank: u8) -> bool {
        match self {
            SeverityFilter::All => true,
            SeverityFilter::Critical => rank == 4,
            SeverityFilter::High => rank == 3,
            SeverityFilter::Moderate => rank == 2,
            SeverityFilter::Low => rank == 1,
            SeverityFilter::Unrated => rank == 0,
        }
    }
}

/// (project, ecosystem, package)
pub type Pick = (String, Eco, String);

pub struct Module {
    pub audits: Arc<Mutex<HashMap<String, ProjectAudit>>>,
    pub cache: Arc<Mutex<Cache>>,
    pub run: Arc<Mutex<Run>>,
    pub runs: Arc<Mutex<Vec<RunRecord>>>,
    pub tab: Tab,
    pub picks: HashSet<Pick>,
    /// Projects ticked in the Projects tab.
    pub chosen: HashSet<String>,
    pub git_mode: GitMode,
    /// Run composer test / npm test after updating.
    pub run_tests: bool,
    /// Updates tab: only packages the projects require directly.
    pub direct_only: bool,
    /// Updates tab: include major versions.
    pub show_major: bool,
    /// None: every project.
    pub project_filter: Option<String>,
    pub severity: SeverityFilter,
    pub open_run: Option<(String, String)>,
    pub confirm_rollback: Option<(String, String)>,
}

pub fn save_audits(m: &HashMap<String, ProjectAudit>) {
    super::save_json(super::ModuleKind::Security, "audits.json", m);
}

pub struct Job {
    pub target: Target,
    pub items: Vec<Item>,
    pub mode: GitMode,
    /// Composer (with the project's PHP) and npm.
    pub tools: update::Tools,
}

impl Module {
    pub fn load() -> Module {
        let audits = super::load_json(super::ModuleKind::Security, "audits.json");
        Module {
            audits: Arc::new(Mutex::new(audits)),
            cache: Arc::new(Mutex::new(Cache::load())),
            run: Default::default(),
            runs: Arc::new(Mutex::new(update::load_runs())),
            tab: Tab::Projects,
            picks: HashSet::new(),
            chosen: HashSet::new(),
            git_mode: GitMode::None,
            run_tests: false,
            direct_only: true,
            show_major: true,
            project_filter: None,
            severity: SeverityFilter::All,
            open_run: None,
            confirm_rollback: None,
        }
    }

    /// One background slot for the module.
    fn begin(&self) -> bool {
        match self.run.lock() {
            Ok(mut r) if !r.running => {
                *r = Run { running: true, ..Default::default() };
                true
            }
            _ => false,
        }
    }

    pub fn running(&self) -> bool {
        self.run.lock().is_ok_and(|r| r.running)
    }

    /// Then query the public sources.
    pub fn audit(&self, targets: Vec<Target>, ctx: eframe::egui::Context) {
        if targets.is_empty() || !self.begin() {
            return;
        }
        let cancel = super::AuditCancel::default();
        if let Ok(mut r) = self.run.lock() {
            r.cancel = Some(cancel.clone());
        }
        let (audits, cache, run) = (self.audits.clone(), self.cache.clone(), self.run.clone());
        std::thread::spawn(move || {
            let count = targets.len();
            let errors = audit_now(&targets, &audits, &cache, &run, &ctx);
            let msg = if cancel.requested() {
                "Security audit canceled.".into()
            } else if errors.is_empty() {
                format!("Security audit finished: {count} project(s).")
            } else {
                format!("Security audit finished ({count} project(s)), but some public sources didn't answer: {}", errors[0])
            };
            if let Ok(mut r) = run.lock() {
                *r = Run { finished: Some(msg), ..Default::default() };
            }
            ctx.request_repaint();
        });
    }

    /// One at a time; each is audited again after.
    pub fn update(&self, jobs: Vec<Job>, skipped: Vec<(String, String)>, git: Option<PathBuf>, tests: bool, ctx: eframe::egui::Context) {
        if jobs.is_empty() || !self.begin() {
            return;
        }
        let mut queue: super::Queue = jobs.iter().map(|j| (j.target.name.clone(), super::Slot::Waiting)).collect();
        queue.extend(skipped.into_iter().map(|(n, why)| (n, super::Slot::Skipped(why))));
        if let Ok(mut r) = self.run.lock() {
            r.queue = queue;
        }
        let (audits, cache, runs, run) = (self.audits.clone(), self.cache.clone(), self.runs.clone(), self.run.clone());
        std::thread::spawn(move || {
            let mut notes = Vec::new();
            let mut done = Vec::new();
            // One project at a time: Composer and npm share their caches.
            for job in jobs {
                let name = job.target.name.clone();
                let step = |s: &str| {
                    if let Ok(mut r) = run.lock() {
                        r.steps.insert(name.clone(), s.to_string());
                        super::set_slot(&mut r.queue, &name, super::Slot::Active);
                    }
                    ctx.request_repaint();
                };
                step("Starting");
                let rec = update::update_project(&job.tools, git.as_deref(), &name, &job.target.root, job.items, job.mode, tests, &step);
                notes.push(match &rec.error {
                    Some(e) => format!("{name}: {e}"),
                    None => format!("{name}: {}.", rec.summary()),
                });
                let slot = match &rec.error {
                    Some(e) => super::Slot::Failed(e.clone()),
                    None if rec.failed() => super::Slot::Failed(rec.summary()),
                    None => super::Slot::Done(rec.summary()),
                };
                if let Ok(mut l) = runs.lock() {
                    l.push(rec);
                    update::save_runs(&l);
                }
                if let Ok(mut r) = run.lock() {
                    r.steps.remove(&name);
                    super::set_slot(&mut r.queue, &name, slot);
                }
                ctx.request_repaint();
                done.push(job.target);
            }
            let _ = audit_now(&done, &audits, &cache, &run, &ctx);
            if let Ok(mut r) = run.lock() {
                let queue = std::mem::take(&mut r.queue);
                *r = Run { finished: Some(format!("Package update finished. {}", notes.join(" "))), queue, ..Default::default() };
            }
            ctx.request_repaint();
        });
    }

    /// Then audit the project again.
    pub fn rollback(&self, target: Target, id: &str, tools: update::Tools, git: Option<PathBuf>, ctx: eframe::egui::Context) {
        let Some(rec) = self.runs.lock().ok().and_then(|l| l.iter().find(|r| r.id == id && r.project == target.name).cloned()) else { return };
        if !rec.can_roll_back() || !self.begin() {
            return;
        }
        let (audits, cache, runs, run) = (self.audits.clone(), self.cache.clone(), self.runs.clone(), self.run.clone());
        std::thread::spawn(move || {
            let name = target.name.clone();
            let step = |s: &str| {
                if let Ok(mut r) = run.lock() {
                    r.steps.insert(name.clone(), s.to_string());
                }
                ctx.request_repaint();
            };
            let (ok, log) = update::rollback(&tools, git.as_deref(), &target.root, &rec, &step);
            if let Ok(mut l) = runs.lock() {
                if let Some(r) = l.iter_mut().find(|r| r.id == rec.id && r.project == rec.project) {
                    r.rollback = Some(log);
                }
                update::save_runs(&l);
            }
            let _ = audit_now(std::slice::from_ref(&target), &audits, &cache, &run, &ctx);
            let msg = if ok { format!("{name} was rolled back.") } else { format!("{name}: the rollback didn't finish cleanly; see History.") };
            if let Ok(mut r) = run.lock() {
                *r = Run { finished: Some(msg), ..Default::default() };
            }
            ctx.request_repaint();
        });
    }
}

/// Read lock files and refresh the public sources. Returns the errors.
fn audit_now(
    targets: &[Target],
    audits: &Arc<Mutex<HashMap<String, ProjectAudit>>>,
    cache: &Arc<Mutex<Cache>>,
    run: &Arc<Mutex<Run>>,
    ctx: &eframe::egui::Context,
) -> Vec<String> {
    let at = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
    let cancel = run.lock().ok().and_then(|r| r.cancel.clone()).unwrap_or_default();
    for t in targets {
        if cancel.requested() {
            break;
        }
        if let Ok(mut r) = run.lock() {
            r.steps.insert(t.name.clone(), "Reading the lock files".into());
        }
        ctx.request_repaint();
        let ecos = scan::detect(&t.root).into_iter().map(|e| (e, scan::scan(&t.root, e))).collect();
        if cancel.requested() {
            break;
        }
        if let Ok(mut m) = audits.lock() {
            m.insert(t.name.clone(), ProjectAudit { at: at.clone(), ecos });
        }
        if let Ok(mut r) = run.lock() {
            r.steps.remove(&t.name);
        }
    }
    let selected: Vec<ProjectAudit> = audits.lock().map(|m| targets.iter().filter_map(|t| m.get(&t.name).cloned()).collect()).unwrap_or_default();
    let needs = needs(&selected);
    let set_phase = |p: String| {
        if let Ok(mut r) = run.lock() {
            r.phase = p;
        }
        ctx.request_repaint();
    };
    set_phase("Checking OSV.dev, Packagist and npm".into());
    let errors = upstream::refresh(cache, &needs, &cancel, &|d, n| set_phase(format!("Checking OSV.dev, Packagist and npm ({d}/{n})")));
    if let Ok(c) = cache.lock() {
        c.save();
    }
    if let Ok(m) = audits.lock() {
        save_audits(&m);
    }
    errors
}

pub fn needs(audits: &[ProjectAudit]) -> Needs {
    let mut n = Needs::default();
    for a in audits {
        for (eco, s) in &a.ecos {
            for p in &s.packages {
                if p.direct {
                    n.latest.insert((*eco, p.name.clone()));
                }
                if p.version.starts_with(|c: char| c.is_ascii_digit()) {
                    n.versions.insert((*eco, p.name.clone(), p.version.clone()));
                }
            }
        }
    }
    n
}

// ---------------------------------------------------------------------------------------------
// What the tables show

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bump {
    Patch,
    Minor,
    Major,
}

impl Bump {
    pub fn label(self) -> &'static str {
        match self {
            Bump::Patch => crate::i18n::trs("Patch"),
            Bump::Minor => crate::i18n::trs("Minor"),
            Bump::Major => crate::i18n::trs("Major"),
        }
    }
}

/// Size of the step from `a` to `b` (a 0.x minor counts as major, per semver).
pub fn bump(a: &str, b: &str) -> Bump {
    let nums = |v: &str| -> Vec<u64> { status::branch(v, 3).split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    let (x, y) = (nums(a), nums(b));
    if x[0] != y[0] || (x[0] == 0 && x[1] != y[1]) {
        Bump::Major
    } else if x[1] != y[1] {
        Bump::Minor
    } else {
        Bump::Patch
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UpdateRow {
    pub project: String,
    pub eco: Eco,
    pub name: String,
    pub current: String,
    pub latest: String,
    pub bump: Bump,
    pub dev: bool,
    pub direct: bool,
    pub constraint: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VulnRow {
    pub project: String,
    pub eco: Eco,
    pub name: String,
    pub version: String,
    pub advisory: Advisory,
    pub fixed: Option<String>,
    pub dev: bool,
    pub direct: bool,
}

pub fn updates(project: &str, a: &ProjectAudit, cache: &Cache, direct_only: bool) -> Vec<UpdateRow> {
    let mut out = Vec::new();
    for (eco, s) in &a.ecos {
        for p in &s.packages {
            if direct_only && !p.direct {
                continue;
            }
            let Some(latest) = cache.latest_of(*eco, &p.name) else { continue };
            if !p.version.starts_with(|c: char| c.is_ascii_digit()) || status::compare(latest, &p.version).is_le() {
                continue;
            }
            out.push(UpdateRow {
                project: project.to_string(),
                eco: *eco,
                name: p.name.clone(),
                current: p.version.clone(),
                latest: latest.to_string(),
                bump: bump(&p.version, latest),
                dev: p.dev,
                direct: p.direct,
                constraint: p.constraint.clone(),
            });
        }
    }
    out
}

/// Most severe first.
pub fn vulns(project: &str, a: &ProjectAudit, cache: &Cache) -> Vec<VulnRow> {
    let mut out = Vec::new();
    for (eco, s) in &a.ecos {
        for p in &s.packages {
            for adv in cache.advisories_of(*eco, &p.name, &p.version) {
                out.push(VulnRow {
                    project: project.to_string(),
                    eco: *eco,
                    name: p.name.clone(),
                    version: p.version.clone(),
                    fixed: adv.fixed_for(*eco, &p.name, &p.version),
                    advisory: adv.clone(),
                    dev: p.dev,
                    direct: p.direct,
                });
            }
        }
    }
    out.sort_by(|a, b| b.advisory.rank().cmp(&a.advisory.rank()).then(a.name.cmp(&b.name)));
    out
}

/// A security fix targets the first version fixing all the package's advisories; an update
/// targets the latest.
pub fn items_for(picks: &HashSet<Pick>, project: &str, a: &ProjectAudit, cache: &Cache) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let vul = vulns(project, a, cache);
    let ups = updates(project, a, cache, false);
    for (_, eco, name) in picks.iter().filter(|p| p.0 == project) {
        let fixes: Vec<&VulnRow> = vul.iter().filter(|v| v.eco == *eco && &v.name == name).collect();
        if let Some(up) = ups.iter().find(|u| u.eco == *eco && &u.name == name) {
            out.push(Item {
                eco: *eco,
                name: name.clone(),
                from: up.current.clone(),
                to: up.latest.clone(),
                dev: up.dev,
                direct: up.direct,
                advisory: fixes.first().map(|v| v.advisory.id.clone()),
            });
        } else if !fixes.is_empty() {
            let to = fixes.iter().filter_map(|v| v.fixed.clone()).max_by(|a, b| status::compare(a, b));
            let Some(to) = to else { continue };
            let lowest = fixes.iter().map(|v| v.version.clone()).min_by(|a, b| status::compare(a, b)).unwrap_or_default();
            out.push(Item {
                eco: *eco,
                name: name.clone(),
                from: lowest,
                to,
                dev: fixes.iter().all(|v| v.dev),
                direct: fixes.iter().any(|v| v.direct),
                advisory: Some(fixes[0].advisory.id.clone()),
            });
        }
    }
    out
}

/// Everything updatable in a project: newer releases (as in the Updates tab) and fixable
/// vulnerabilities. `can_update` drops ecosystems whose package manager is missing. A
/// security-only update targets the fixing release even if a major one exists.
pub fn items_for_all(project: &str, a: &ProjectAudit, cache: &Cache, direct_only: bool, show_major: bool, can_update: &dyn Fn(Eco) -> bool) -> Vec<Item> {
    let mut items = BTreeMap::new();
    for u in updates(project, a, cache, direct_only) {
        if (show_major || u.bump != Bump::Major) && can_update(u.eco) {
            items.insert(
                (u.eco, u.name.clone()),
                Item { eco: u.eco, name: u.name, from: u.current, to: u.latest, dev: u.dev, direct: u.direct, advisory: None },
            );
        }
    }
    for v in vulns(project, a, cache) {
        let Some(fixed) = v.fixed.filter(|_| can_update(v.eco)) else { continue };
        let item = items.entry((v.eco, v.name.clone())).or_insert_with(|| Item {
            eco: v.eco,
            name: v.name,
            from: v.version.clone(),
            to: fixed.clone(),
            dev: v.dev,
            direct: v.direct,
            advisory: None,
        });
        item.advisory.get_or_insert(v.advisory.id);
        if status::compare(&fixed, &item.to).is_gt() {
            item.to = fixed;
        }
        if status::compare(&v.version, &item.from).is_lt() {
            item.from = v.version;
        }
        item.direct |= v.direct;
        item.dev &= v.dev;
    }
    items.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scan::Pkg;

    #[test]
    fn bumps() {
        assert_eq!(bump("7.4.0", "7.4.5"), Bump::Patch);
        assert_eq!(bump("7.4.0", "7.9.0"), Bump::Minor);
        assert_eq!(bump("7.4.0", "8.0.0"), Bump::Major);
        assert_eq!(bump("0.3.1", "0.4.0"), Bump::Major);
    }

    #[test]
    fn rows_and_items() {
        let mut ecos = BTreeMap::new();
        ecos.insert(
            Eco::Npm,
            EcoScan {
                packages: vec![
                    Pkg { name: "lodash".into(), version: "4.17.15".into(), dev: false, direct: true, constraint: Some("^4.17.0".into()) },
                    Pkg { name: "minimist".into(), version: "1.2.0".into(), dev: true, direct: false, constraint: None },
                ],
                error: None,
            },
        );
        let a = ProjectAudit { at: String::new(), ecos };
        let mut cache = Cache::default();
        cache.latest.insert(upstream::pkg_key(Eco::Npm, "lodash"), (Some("4.18.1".into()), 0));
        let adv = |id: &str, name: &str, fixed: &str, sev: &str| Advisory {
            id: id.into(),
            severity: sev.into(),
            fixed: [(upstream::pkg_key(Eco::Npm, name), vec![fixed.to_string()])].into_iter().collect(),
            ..Default::default()
        };
        cache.advisories.insert("A".into(), (adv("A", "lodash", "4.17.21", "HIGH"), 0));
        cache.advisories.insert("B".into(), (adv("B", "minimist", "1.2.6", "CRITICAL"), 0));
        cache.vulns.insert(upstream::ver_key(Eco::Npm, "lodash", "4.17.15"), (vec!["A".into()], 0));
        cache.vulns.insert(upstream::ver_key(Eco::Npm, "minimist", "1.2.0"), (vec!["B".into()], 0));

        let u = updates("p", &a, &cache, true);
        assert_eq!(u.len(), 1);
        assert_eq!((u[0].latest.as_str(), u[0].bump), ("4.18.1", Bump::Minor));
        let v = vulns("p", &a, &cache);
        assert_eq!(v.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["minimist", "lodash"], "critical first");
        assert_eq!(v[0].fixed.as_deref(), Some("1.2.6"));

        let picks: HashSet<Pick> =
            [("p".into(), Eco::Npm, "lodash".into()), ("p".into(), Eco::Npm, "minimist".into()), ("q".into(), Eco::Npm, "x".into())].into_iter().collect();
        let mut items = items_for(&picks, "p", &a, &cache);
        items.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].to.as_str(), items[0].advisory.as_deref()), ("4.18.1", Some("A")));
        assert_eq!((items[1].to.as_str(), items[1].direct, items[1].dev), ("1.2.6", false, true));

        let n = needs(std::slice::from_ref(&a));
        assert_eq!(n.latest.len(), 1);
        assert_eq!(n.versions.len(), 2);
    }

    #[test]
    fn everything_in_a_project_respects_the_switches() {
        let mut ecos = BTreeMap::new();
        ecos.insert(
            Eco::Npm,
            EcoScan {
                packages: vec![
                    // A newer minor and a fix for its advisory: one item.
                    Pkg { name: "lodash".into(), version: "4.17.15".into(), dev: false, direct: true, constraint: None },
                    // Indirect, so "only the project's own packages" drops the update…
                    Pkg { name: "minimist".into(), version: "1.2.0".into(), dev: false, direct: false, constraint: None },
                    // …but its vulnerability still counts.
                    Pkg { name: "xmldom".into(), version: "0.5.0".into(), dev: false, direct: true, constraint: None },
                    // A major release: only with "Show major versions".
                    Pkg { name: "major".into(), version: "1.0.0".into(), dev: false, direct: true, constraint: None },
                ],
                error: None,
            },
        );
        let a = ProjectAudit { at: String::new(), ecos };
        let mut cache = Cache::default();
        for (name, latest) in [("lodash", "4.17.21"), ("minimist", "1.2.8"), ("major", "2.0.0")] {
            cache.latest.insert(upstream::pkg_key(Eco::Npm, name), (Some(latest.into()), 0));
        }
        let adv = |id: &str, name: &str, fixed: &str, sev: &str| Advisory {
            id: id.into(),
            severity: sev.into(),
            fixed: [(upstream::pkg_key(Eco::Npm, name), vec![fixed.to_string()])].into_iter().collect(),
            ..Default::default()
        };
        cache.advisories.insert("A".into(), (adv("A", "lodash", "4.17.21", "HIGH"), 0));
        cache.advisories.insert("B".into(), (adv("B", "minimist", "1.2.6", "HIGH"), 0));
        cache.advisories.insert("C".into(), (adv("C", "xmldom", "0.6.0", "CRITICAL"), 0));
        cache.vulns.insert(upstream::ver_key(Eco::Npm, "lodash", "4.17.15"), (vec!["A".into()], 0));
        cache.vulns.insert(upstream::ver_key(Eco::Npm, "minimist", "1.2.0"), (vec!["B".into()], 0));
        cache.vulns.insert(upstream::ver_key(Eco::Npm, "xmldom", "0.5.0"), (vec!["C".into()], 0));

        let yes = |_: Eco| true;
        let mut items = items_for_all("p", &a, &cache, true, false, &yes);
        items.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["lodash", "minimist", "xmldom"], "no major release, indirect still gets its fix");
        assert_eq!(items[1].to, "1.2.6", "only the required fix for excluded indirect updates");
        assert_eq!(items[2].to, "0.6.0", "one with no newer release goes to the version that fixes it");

        let mut all = items_for_all("p", &a, &cache, false, true, &yes);
        all.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(all.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["lodash", "major", "minimist", "xmldom"]);

        let no_npm = |e: Eco| e != Eco::Npm;
        assert!(items_for_all("p", &a, &cache, true, true, &no_npm).is_empty(), "npm isn't installed");
    }

    #[test]
    fn severity_filter() {
        assert!(SeverityFilter::All.matches(0));
        assert!(SeverityFilter::All.matches(4));
        assert!(SeverityFilter::Critical.matches(4));
        assert!(!SeverityFilter::Critical.matches(3));
        assert!(SeverityFilter::Unrated.matches(0));
        assert!(!SeverityFilter::Unrated.matches(1));
        assert_eq!(SeverityFilter::ALL.len(), 6);
    }
}
