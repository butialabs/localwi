//! Optional cross-project areas (WordPress, Security Audit), turned on in the Modules page.

pub mod gitops;
pub mod security;
pub mod wordpress;

use std::fs;
use std::path::{Path, PathBuf};

/// Keep the newest `keep` dated backup folders.
pub fn rotate(dir: &Path, keep: usize) {
    let mut runs: Vec<PathBuf> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    runs.sort();
    runs.reverse();
    for old in runs.into_iter().skip(keep) {
        let _ = fs::remove_dir_all(old);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModuleKind {
    WordPress,
    Security,
}

pub const ALL_MODULES: [ModuleKind; 2] = [ModuleKind::WordPress, ModuleKind::Security];

impl ModuleKind {
    pub fn key(self) -> &'static str {
        match self {
            ModuleKind::WordPress => "wordpress",
            ModuleKind::Security => "security",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            ModuleKind::WordPress => "WordPress",
            ModuleKind::Security => crate::i18n::trs("Security Audit"),
        }
    }
}

/// usr\modules\<key>
pub fn data_dir(m: ModuleKind) -> std::path::PathBuf {
    crate::settings::app_data_dir().join("modules").join(m.key())
}

/// <data_dir>\<name> as JSON; the default when missing or unreadable.
pub fn load_json<T: serde::de::DeserializeOwned + Default>(m: ModuleKind, name: &str) -> T {
    fs::read_to_string(data_dir(m).join(name)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_json<T: serde::Serialize + ?Sized>(m: ModuleKind, name: &str, value: &T) {
    let dir = data_dir(m);
    let _ = fs::create_dir_all(&dir);
    if let Ok(t) = serde_json::to_string(value) {
        let _ = fs::write(dir.join(name), t);
    }
}

/// <data_dir>\<name>, one JSON record per line (newest last); unreadable lines are skipped.
pub fn load_jsonl<T: serde::de::DeserializeOwned>(m: ModuleKind, name: &str) -> Vec<T> {
    fs::read_to_string(data_dir(m).join(name)).map(|t| t.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()).unwrap_or_default()
}

/// The last `keep` records.
pub fn save_jsonl<T: serde::Serialize>(m: ModuleKind, name: &str, list: &[T], keep: usize) {
    let dir = data_dir(m);
    let _ = fs::create_dir_all(&dir);
    let skip = list.len().saturating_sub(keep);
    let text: String = list[skip..].iter().filter_map(|r| serde_json::to_string(r).ok()).map(|l| l + "\n").collect();
    let _ = fs::write(dir.join(name), text);
}

/// <data_dir>\backups\<name, made safe for a folder> (`fallback` when nothing is left of it).
pub fn backups_dir(m: ModuleKind, name: &str, fallback: &str) -> PathBuf {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    data_dir(m).join("backups").join(if s.is_empty() { fallback.to_string() } else { s })
}

/// Keep the last `max` bytes of a command's output, marked "..." when cut.
pub fn keep_tail(s: &mut String, max: usize) {
    if s.len() > max {
        let mut cut = s.len() - max;
        while !s.is_char_boundary(cut) {
            cut += 1;
        }
        *s = format!("...{}", &s[cut..]);
    }
}

/// Seconds since 1970, for cache ages.
pub fn now() -> i64 {
    chrono::Local::now().timestamp()
}
#[derive(Clone, Debug, Default)]
pub struct AuditCancel(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl AuditCancel {
    pub fn requested(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn button(&self, ui: &mut eframe::egui::Ui) {
        let pending = self.requested();
        let label = if pending { "Canceling..." } else { "Cancel audit" };
        if crate::ui::button(ui, label, crate::ui::Kind::Secondary, !pending).clicked() {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Slot {
    Waiting,
    Active,
    Done(String),
    Failed(String),
    Skipped(String),
}

pub type Queue = Vec<(String, Slot)>;

pub fn set_slot(queue: &mut Queue, name: &str, slot: Slot) {
    if let Some(e) = queue.iter_mut().find(|(n, _)| n == name) {
        e.1 = slot;
    }
}

pub fn lanes<J>(jobs: Vec<J>, root: impl Fn(&J) -> &Path) -> Vec<Vec<J>> {
    let mut lanes: Vec<(Option<PathBuf>, Vec<J>)> = Vec::new();
    for job in jobs {
        let repo = root(&job).ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf);
        match lanes.iter_mut().find(|(r, _)| repo.is_some() && *r == repo) {
            Some((_, l)) => l.push(job),
            None => lanes.push((repo, vec![job])),
        }
    }
    lanes.into_iter().map(|(_, l)| l).collect()
}

/// The single-project filter wins over ticks kept from the all-projects view.
pub fn audit_targets<'a>(projects: impl Iterator<Item = (usize, &'a str)>, filter: Option<&str>, checked: &std::collections::HashSet<String>) -> Vec<usize> {
    projects
        .filter(|(_, name)| match filter {
            Some(one) => *name == one,
            None => checked.is_empty() || checked.contains(*name),
        })
        .map(|(i, _)| i)
        .collect()
}

#[cfg(test)]
mod scope_tests {
    use super::*;
    #[test]
    fn audit_scope_never_widens_a_selection() {
        let projects = [(0, "shop"), (3, "blog"), (4, "shop/subsite")];
        let checked = ["shop/subsite".to_string()].into_iter().collect();
        assert_eq!(audit_targets(projects.into_iter(), Some("blog"), &checked), [3]);
        assert_eq!(audit_targets(projects.into_iter(), None, &checked), [4]);
        assert!(audit_targets(projects.into_iter(), Some("removed"), &checked).is_empty());
        assert_eq!(audit_targets(projects.into_iter(), None, &Default::default()), [0, 3, 4]);
    }

    #[test]
    fn sites_in_one_repository_share_a_lane() {
        let base = std::env::temp_dir().join(format!("localwi-lanes-{}", std::process::id()));
        let mono = base.join("mono");
        for d in [mono.join(".git"), mono.join("a"), mono.join("b"), base.join("solo")] {
            fs::create_dir_all(&d).unwrap();
        }
        let jobs = vec![mono.join("a"), base.join("solo"), mono.join("b")];
        let lanes = lanes(jobs, |p| p.as_path());
        let _ = fs::remove_dir_all(&base);
        assert_eq!(lanes, vec![vec![mono.join("a"), mono.join("b")], vec![base.join("solo")]]);
    }
}
