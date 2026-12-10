//! Package updates with Composer or npm, one at a time: manifest and lock copied first, one git
//! commit per package when asked, a push at the end. Rollback reverts the commits (or restores
//! the copies) and reinstalls from the lock file.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::scan::{self, Eco};
use crate::modules::gitops::{GitMode, Repo};
use crate::modules::wordpress::status;
use crate::modules::wordpress::wpcli::{capture_all, Out};

/// Per project, one per run.
const KEEP_BACKUPS: usize = 10;
const KEEP_RUNS: usize = 300;
const KEEP_OUTPUT: usize = 20_000;
/// Package manager time limit.
const LIMIT: Duration = Duration::from_secs(900);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Item {
    pub eco: Eco,
    pub name: String,
    pub from: String,
    /// The latest, or the first that fixes an advisory.
    pub to: String,
    pub dev: bool,
    pub direct: bool,
    /// For the commit message.
    pub advisory: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemStatus {
    Done,
    /// Already there, or the package manager changed nothing.
    Skipped,
    Failed,
    NotRun,
}

impl ItemStatus {
    pub fn label(self) -> &'static str {
        match self {
            ItemStatus::Done => crate::i18n::trs("updated"),
            ItemStatus::Skipped => crate::i18n::trs("no change"),
            ItemStatus::Failed => crate::i18n::trs("failed"),
            ItemStatus::NotRun => crate::i18n::trs("not run"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemResult {
    pub item: Item,
    pub status: ItemStatus,
    pub now: Option<String>,
    pub sha: Option<String>,
    /// The manifest changed too (new constraint).
    pub manifest_changed: bool,
    pub output: String,
    pub error: Option<String>,
}

impl ItemResult {
    fn new(item: &Item) -> ItemResult {
        ItemResult { item: item.clone(), status: ItemStatus::Failed, now: None, sha: None, manifest_changed: false, output: String::new(), error: None }
    }
}

/// One run on one project, as stored in the history.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    /// "20261117-154012"
    pub id: String,
    pub project: String,
    /// "2026-11-17 15:40"
    pub at: String,
    pub git_mode: GitMode,
    /// Manifest and lock file copies from before the run.
    pub backup: Option<PathBuf>,
    pub items: Vec<ItemResult>,
    pub git_output: String,
    pub pushed: bool,
    /// (passed, output)
    pub tests: Option<(bool, String)>,
    pub error: Option<String>,
    pub rollback: Option<String>,
}

impl RunRecord {
    pub fn count(&self, s: ItemStatus) -> usize {
        self.items.iter().filter(|i| i.status == s).count()
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for s in [ItemStatus::Done, ItemStatus::Skipped, ItemStatus::Failed, ItemStatus::NotRun] {
            let n = self.count(s);
            if n > 0 {
                parts.push(format!("{n} {}", s.label()));
            }
        }
        let mut text = parts.join(", ");
        if let Some((ok, _)) = &self.tests {
            text += if *ok { crate::i18n::trs("; tests passed") } else { crate::i18n::trs("; tests failed") };
        }
        if self.rollback.is_some() {
            text += crate::i18n::trs("; rolled back");
        }
        text
    }

    pub fn failed(&self) -> bool {
        self.error.is_some() || self.count(ItemStatus::Failed) > 0 || self.tests.as_ref().is_some_and(|(ok, _)| !ok)
    }

    pub fn can_roll_back(&self) -> bool {
        self.rollback.is_none() && self.backup.as_ref().is_some_and(|b| b.is_dir()) && self.items.iter().any(|i| i.status == ItemStatus::Done)
    }
}

/// Composer through a PHP, and npm.
#[derive(Clone, Debug, Default)]
pub struct Tools {
    /// php.exe and composer.phar.
    pub composer: Option<(PathBuf, PathBuf)>,
    pub npm: Option<PathBuf>,
    /// The project's PHP, git and Node first.
    pub path: String,
}

impl Tools {
    pub fn missing(&self, eco: Eco) -> Option<&'static str> {
        match eco {
            Eco::Composer if self.composer.is_none() => Some("Composer and PHP are needed to update PHP packages."),
            Eco::Npm if self.npm.is_none() => Some("npm (Node.js) is needed to update NPM packages: install Node.js."),
            _ => None,
        }
    }

    fn command(&self, eco: Eco, root: &Path, args: &[&str]) -> Option<Command> {
        let mut c = match eco {
            Eco::Composer => {
                let (php, phar) = self.composer.as_ref()?;
                let mut c = Command::new(php);
                c.arg(phar);
                if let Some(d) = php.parent() {
                    c.env("PHPRC", crate::services::php_ini_dir(d));
                    c.envs(crate::services::php_openssl_env(d));
                }
                c.env("COMPOSER_NO_INTERACTION", "1");
                c
            }
            Eco::Npm => {
                let mut c = Command::new(self.npm.as_ref()?);
                c.env("npm_config_fund", "false").env("npm_config_update_notifier", "false");
                c
            }
        };
        c.args(args).current_dir(root).env("NoDefaultCurrentDirectoryInExePath", "1");
        if !self.path.is_empty() {
            c.env("PATH", &self.path);
        }
        Some(c)
    }

    fn run(&self, eco: Eco, root: &Path, args: &[&str]) -> Out {
        match self.command(eco, root, args) {
            Some(c) => capture_all(c, LIMIT, None),
            None => Out { ok: false, stdout: String::new(), stderr: self.missing(eco).unwrap_or("Not available.").into() },
        }
    }
}

/// The last line saying what went wrong.
fn error_line(o: &Out) -> String {
    let all = format!("{}\n{}", o.stderr, o.stdout);
    all.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .rfind(|l| {
            let l = l.to_lowercase();
            l.contains("error") || l.contains("problem") || l.contains("could not") || l.contains("conflict") || l.contains("err!")
        })
        .or_else(|| all.lines().map(str::trim).rfind(|l| !l.is_empty()))
        .unwrap_or("It failed without saying why.")
        .chars()
        .take(400)
        .collect()
}

/// The highest when the lock has several.
fn installed(root: &Path, eco: Eco, name: &str, direct: bool) -> Option<String> {
    let s = scan::scan(root, eco);
    s.packages
        .iter()
        .filter(|p| p.name.eq_ignore_ascii_case(name) && (!direct || p.direct || eco == Eco::Composer))
        .map(|p| p.version.clone())
        .max_by(|a, b| status::compare(a, b))
}

/// For a transitive security fix every copy counts.
fn lowest(root: &Path, eco: Eco, name: &str) -> Option<String> {
    scan::scan(root, eco).packages.iter().filter(|p| p.name.eq_ignore_ascii_case(name)).map(|p| p.version.clone()).min_by(|a, b| status::compare(a, b))
}

pub fn backups_dir(project: &str) -> PathBuf {
    crate::modules::backups_dir(crate::modules::ModuleKind::Security, project, "project")
}

fn files(eco: Eco) -> [&'static str; 2] {
    [eco.manifest(), eco.lock()]
}

fn message(it: &Item, version: &str) -> String {
    match &it.advisory {
        Some(id) => format!("Security: update {} to {version} ({id})", it.name),
        None => format!("Update {} to {version}", it.name),
    }
}

fn has_tests(root: &Path, eco: Eco) -> bool {
    fs::read_to_string(root.join(eco.manifest()))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .is_some_and(|v| v.pointer("/scripts/test").is_some())
}

/// Stops before anything when git isn't ready.
#[allow(clippy::too_many_arguments)]
pub fn update_project(
    tools: &Tools,
    git: Option<&Path>,
    project: &str,
    root: &Path,
    mut items: Vec<Item>,
    mode: GitMode,
    tests: bool,
    step: &dyn Fn(&str),
) -> RunRecord {
    let now = chrono::Local::now();
    let mut rec = RunRecord {
        id: now.format("%Y%m%d-%H%M%S").to_string(),
        project: project.to_string(),
        at: now.format("%Y-%m-%d %H:%M").to_string(),
        git_mode: mode,
        ..Default::default()
    };
    items.sort_by(|a, b| a.eco.cmp(&b.eco).then(a.name.cmp(&b.name)));
    items.dedup_by(|a, b| a.eco == b.eco && a.name.eq_ignore_ascii_case(&b.name));
    let stop = |mut rec: RunRecord, why: String| {
        rec.items =
            items.iter().map(|i| ItemResult { status: ItemStatus::NotRun, error: Some("The run stopped before it.".into()), ..ItemResult::new(i) }).collect();
        rec.error = Some(why);
        rec
    };
    if let Some(why) = items.iter().find_map(|i| tools.missing(i.eco)) {
        return stop(rec, why.to_string());
    }

    let repo = if mode.commits() {
        step("Checking git");
        let ready = git.ok_or_else(|| "Git isn't installed (Preferences > Tools).".to_string()).and_then(|g| Repo::open(g, root));
        match ready.and_then(|r| r.pull().map(|out| (r, out))) {
            Ok((r, out)) => {
                rec.git_output = out.trim().to_string();
                Some(r)
            }
            Err(e) => return stop(rec, e),
        }
    } else {
        None
    };

    // Copies of manifests and lock files, to restore without git.
    let dir = backups_dir(project).join(&rec.id);
    if let Err(e) = fs::create_dir_all(&dir) {
        return stop(rec, format!("Couldn't create the backup folder {}: {e}", dir.display()));
    }
    for eco in Eco::ALL {
        for f in files(eco) {
            if root.join(f).is_file() {
                if let Err(e) = fs::copy(root.join(f), dir.join(f)) {
                    return stop(rec, format!("Couldn't keep a copy of {f}, so nothing was updated: {e}"));
                }
            }
        }
    }
    rec.backup = Some(dir);
    crate::modules::rotate(&backups_dir(project), KEEP_BACKUPS);

    let mut commits = 0;
    for it in &items {
        step(&format!("Updating {}", it.name));
        let mut res = update_item(tools, repo.as_ref(), root, it);
        crate::modules::keep_tail(&mut res.output, KEEP_OUTPUT);
        commits += usize::from(res.sha.is_some());
        rec.items.push(res);
    }

    // Direct Composer packages that failed one by one (each held back by the others): together.
    for dev in [false, true] {
        let idx: Vec<usize> = rec
            .items
            .iter()
            .enumerate()
            .filter(|(_, r)| r.item.eco == Eco::Composer && r.item.direct && r.item.dev == dev && r.status == ItemStatus::Failed && !r.output.is_empty())
            .map(|(i, _)| i)
            .collect();
        if idx.len() < 2 {
            continue;
        }
        let group: Vec<Item> = idx.iter().map(|&i| rec.items[i].item.clone()).collect();
        step(&format!("Updating together: {}", group.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(", ")));
        let results = update_together(tools, repo.as_ref(), root, &group);
        commits += usize::from(results.iter().any(|r| r.sha.is_some()));
        for (i, mut new) in idx.into_iter().zip(results) {
            let old = &rec.items[i];
            new.output = format!("{}\n--- Alone it failed: {}\n--- Then together with the others:\n\n{}", old.output, old.error.clone().unwrap_or_default(), new.output);
            if new.status == ItemStatus::Failed {
                new.error = Some(format!("{} Together with the others: {}", old.error.clone().unwrap_or_default(), new.error.unwrap_or_default()));
            }
            crate::modules::keep_tail(&mut new.output, KEEP_OUTPUT);
            rec.items[i] = new;
        }
    }

    if mode == GitMode::CommitPush && commits > 0 {
        if let Some(r) = &repo {
            step("Pushing");
            match r.push() {
                Ok(out) => {
                    rec.pushed = true;
                    rec.git_output = format!("{}\n{}", rec.git_output, out.trim()).trim().to_string();
                }
                Err(e) => rec.error = Some(format!("git push failed (the commits are local): {e}")),
            }
        }
    }

    if tests && rec.count(ItemStatus::Done) > 0 {
        let ecos: Vec<Eco> = Eco::ALL.into_iter().filter(|e| rec.items.iter().any(|i| i.item.eco == *e && i.status == ItemStatus::Done)).collect();
        let mut all_ok = true;
        let mut out = String::new();
        for eco in ecos.into_iter().filter(|e| has_tests(root, *e)) {
            step(&format!("Running the tests ({} test)", eco.key()));
            let o = tools.run(eco, root, &["test"]);
            all_ok &= o.ok;
            out += &format!("$ {} test\n{}\n", eco.key(), o.text());
        }
        if !out.is_empty() {
            crate::modules::keep_tail(&mut out, KEEP_OUTPUT);
            rec.tests = Some((all_ok, out));
        }
    }
    rec
}

/// Manifest and lock file as they were before an item.
struct Snapshot {
    manifest: Option<String>,
    lock: Option<String>,
}

impl Snapshot {
    fn take(root: &Path, eco: Eco) -> Snapshot {
        Snapshot { manifest: fs::read_to_string(root.join(eco.manifest())).ok(), lock: fs::read_to_string(root.join(eco.lock())).ok() }
    }
}

/// After a failure: the manifest and lock back as they were, and the packages installed from it,
/// so the next item starts clean (git would refuse it otherwise).
fn put_back(tools: &Tools, root: &Path, eco: Eco, before: &Snapshot, res: &mut ItemResult) {
    let now = Snapshot::take(root, eco);
    if now.manifest == before.manifest && now.lock == before.lock {
        return;
    }
    for (f, text) in [(eco.manifest(), &before.manifest), (eco.lock(), &before.lock)] {
        let r = match text {
            Some(t) => fs::write(root.join(f), t),
            None => fs::remove_file(root.join(f)).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
        };
        if let Err(e) = r {
            res.output += &format!("Couldn't put {f} back: {e}\n");
        }
    }
    let args: &[&str] = match eco {
        Eco::Composer => &["install", "--no-interaction"],
        Eco::Npm => &["install", "--no-audit", "--no-fund"],
    };
    let o = tools.run(eco, root, args);
    res.output += &format!("{} and {} put back as before the update.\n$ {} {}\n{}\n", eco.manifest(), eco.lock(), eco.key(), args.join(" "), o.text());
}

/// "^5" from "5.4.0".
fn major_constraint(v: &str) -> String {
    format!("^{}", scan::clean_version(v).split('.').next().unwrap_or_default())
}

/// Composer packages that only move together (pest, its Laravel plugin and PHPUnit): one require
/// with each one's major, then `bump` to raise the constraints to what was installed. One commit.
fn update_together(tools: &Tools, repo: Option<&Repo>, root: &Path, items: &[Item]) -> Vec<ItemResult> {
    let eco = Eco::Composer;
    let mut results: Vec<ItemResult> = items.iter().map(ItemResult::new).collect();
    let fail_all = |mut results: Vec<ItemResult>, e: String| {
        for r in &mut results {
            r.error = Some(e.clone());
        }
        results
    };
    if items.iter().any(|i| !super::upstream::safe_name(eco, &i.name) || !scan::clean_version(&i.to).starts_with(|c: char| c.is_ascii_digit())) {
        return fail_all(results, "That package name or version can't be passed to the package manager.".into());
    }
    let scope: Vec<String> = files(eco).iter().map(|f| f.to_string()).collect();
    if let Some(r) = repo {
        if let Err(e) = r.prepare(&scope, false) {
            return fail_all(results, e);
        }
    }
    let before = Snapshot::take(root, eco);
    let mut args: Vec<String> = vec!["require".into()];
    args.extend(items.iter().map(|i| format!("{}:{}", i.name, major_constraint(&i.to))));
    args.extend(["--update-with-all-dependencies".into(), "--no-interaction".into()]);
    if items.iter().all(|i| i.dev) {
        args.push("--dev".into());
    }
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let o = tools.run(eco, root, &a);
    let mut output = format!("$ composer {}\n{}\n\n", args.join(" "), o.text());
    if !o.ok {
        let mut tmp = ItemResult::new(&items[0]);
        put_back(tools, root, eco, &before, &mut tmp);
        output += &tmp.output;
        let e = error_line(&o);
        for r in &mut results {
            r.output = output.clone();
        }
        return fail_all(results, e);
    }
    let mut bump = vec!["bump"];
    bump.extend(items.iter().map(|i| i.name.as_str()));
    let b = tools.run(eco, root, &bump);
    output += &format!("$ composer {}\n{}\n\n", bump.join(" "), b.text());
    let manifest_changed = Snapshot::take(root, eco).manifest != before.manifest;

    let mut done = Vec::new();
    for r in &mut results {
        r.output = output.clone();
        r.manifest_changed = manifest_changed;
        r.now = installed(root, eco, &r.item.name, true);
        let changed = r.now.as_deref().is_some_and(|n| status::compare(n, &r.item.from).is_gt());
        if let Some(now) = r.now.as_deref().filter(|n| status::compare(n, &r.item.to).is_lt()) {
            r.error = Some(format!("It's on {now}, not {}: the others' requirements hold it back.", r.item.to));
        }
        if changed {
            r.status = ItemStatus::Done;
            done.push(format!("{} to {}", r.item.name, r.now.clone().unwrap_or_default()));
        } else {
            r.status = ItemStatus::Skipped;
        }
    }
    if done.is_empty() {
        return results;
    }
    if let Some(r) = repo {
        let advisories: Vec<&str> = items.iter().filter_map(|i| i.advisory.as_deref()).collect();
        let msg = if advisories.is_empty() {
            format!("Update {}", done.join(", "))
        } else {
            format!("Security: update {} ({})", done.join(", "), advisories.join(", "))
        };
        match r.commit(&msg, &scope, &[]) {
            Ok(sha) => {
                for res in results.iter_mut().filter(|x| x.status == ItemStatus::Done) {
                    res.sha = sha.clone();
                }
            }
            Err(e) => {
                for res in &mut results {
                    res.status = ItemStatus::Failed;
                }
                return fail_all(results, e);
            }
        }
    }
    results
}

fn update_item(tools: &Tools, repo: Option<&Repo>, root: &Path, it: &Item) -> ItemResult {
    let mut res = ItemResult::new(it);
    let fail = |mut res: ItemResult, e: String| {
        res.error = Some(e);
        res
    };
    if !super::upstream::safe_name(it.eco, &it.name) || !scan::clean_version(&it.to).starts_with(|c: char| c.is_ascii_digit()) {
        return fail(res, "That package name or version can't be passed to the package manager.".into());
    }
    let scope: Vec<String> = files(it.eco).iter().map(|f| f.to_string()).collect();
    if let Some(r) = repo {
        if let Err(e) = r.prepare(&scope, false) {
            return fail(res, e);
        }
    }
    let before = Snapshot::take(root, it.eco);
    let manifest_before = before.manifest.clone().unwrap_or_default();
    let target = it.to.clone();
    // Still below the wanted version: every copy for a transitive fix, the top one otherwise.
    let below = |root: &Path| -> bool {
        let v = if it.direct { installed(root, it.eco, &it.name, true) } else { lowest(root, it.eco, &it.name) };
        v.is_none_or(|v| status::compare(&v, &target).is_lt())
    };

    let mut output = String::new();
    let mut run = |args: Vec<String>| -> Out {
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let o = tools.run(it.eco, root, &a);
        output += &format!("$ {} {}\n{}\n\n", it.eco.key(), args.join(" "), o.text());
        o
    };
    let o = match it.eco {
        Eco::Composer => {
            // Within the project's constraint first, then a new constraint if needed.
            let mut o = run(vec!["update".into(), it.name.clone(), "--with-all-dependencies".into(), "--no-interaction".into()]);
            if o.ok && below(root) && it.direct {
                let mut args = vec!["require".into(), format!("{}:^{target}", it.name), "--update-with-all-dependencies".into(), "--no-interaction".into()];
                if it.dev {
                    args.push("--dev".into());
                }
                o = run(args);
            }
            o
        }
        Eco::Npm => {
            if it.direct {
                let mut args = vec!["install".into(), format!("{}@{target}", it.name), "--no-audit".into(), "--no-fund".into()];
                if it.dev {
                    args.push("--save-dev".into());
                }
                run(args)
            } else {
                // A dependency of another package: as far as its parents' ranges allow.
                run(vec!["update".into(), it.name.clone(), "--no-audit".into(), "--no-fund".into()])
            }
        }
    };
    res.output = output;
    res.now = if it.direct { installed(root, it.eco, &it.name, true) } else { lowest(root, it.eco, &it.name) };
    res.manifest_changed = fs::read_to_string(root.join(it.eco.manifest())).unwrap_or_default() != manifest_before;
    if !o.ok {
        // Composer reverts only its last command: the update before it may have changed the lock.
        put_back(tools, root, it.eco, &before, &mut res);
        return fail(res, error_line(&o));
    }
    let changed = res.now.as_deref().is_some_and(|n| status::compare(n, &it.from).is_gt());
    if below(root) {
        let now = res.now.clone().unwrap_or_else(|| "?".into());
        let why = if it.direct {
            format!("It's on {now}, not {target}: another package's requirements hold it back.")
        } else {
            format!("It's on {now}, not {target}: the packages that bring it allow no newer version. Update them first.")
        };
        if !changed {
            put_back(tools, root, it.eco, &before, &mut res);
            return fail(res, why);
        }
        res.error = Some(why);
    }
    if !changed && !res.manifest_changed {
        res.status = ItemStatus::Skipped;
        return res;
    }
    if let Some(r) = repo {
        let version = res.now.clone().unwrap_or_default();
        match r.commit(&message(it, &version), &scope, &[]) {
            Ok(sha) => res.sha = sha,
            Err(e) => return fail(res, e),
        }
    }
    res.status = ItemStatus::Done;
    res
}

/// Revert the run's commits (or restore the copies), then reinstall from the lock files.
/// (all went well, what was done)
pub fn rollback(tools: &Tools, git: Option<&Path>, root: &Path, rec: &RunRecord, step: &dyn Fn(&str)) -> (bool, String) {
    let Some(dir) = rec.backup.as_deref() else { return (false, "This run has no backup.".into()) };
    let mut log: Vec<String> = Vec::new();
    let mut ok = true;
    let shas: Vec<&str> = rec.items.iter().rev().filter_map(|r| r.sha.as_deref()).collect();
    let mut reverted = false;
    if !shas.is_empty() {
        step("Reverting the commits");
        let done = git.ok_or_else(|| "Git isn't installed.".to_string()).and_then(|g| Repo::open(g, root)).and_then(|r| r.revert(&shas).map(|_| r));
        match done {
            Ok(r) => {
                reverted = true;
                log.push(format!("Reverted {} commit(s).", shas.len()));
                if rec.pushed {
                    step("Pushing the revert");
                    match r.push() {
                        Ok(_) => log.push("Pushed the revert.".into()),
                        Err(e) => {
                            ok = false;
                            log.push(format!("git push failed (the revert is local): {e}"));
                        }
                    }
                }
            }
            Err(e) => {
                ok = false;
                log.push(format!("git revert failed ({e}); the files were put back from the copies instead."));
            }
        }
    }
    let ecos: Vec<Eco> = Eco::ALL.into_iter().filter(|e| rec.items.iter().any(|i| i.item.eco == *e && i.status == ItemStatus::Done)).collect();
    if !reverted || rec.items.iter().any(|i| i.status == ItemStatus::Done && i.sha.is_none()) {
        for eco in &ecos {
            for f in files(*eco) {
                if dir.join(f).is_file() {
                    match fs::copy(dir.join(f), root.join(f)) {
                        Ok(_) => log.push(format!("{f} put back.")),
                        Err(e) => {
                            ok = false;
                            log.push(format!("{f}: {e}"));
                        }
                    }
                }
            }
        }
    }
    for eco in ecos {
        step(&format!("Installing from {}", eco.lock()));
        let o = tools.run(eco, root, &["install"]);
        if o.ok {
            log.push(format!("{} install: done.", eco.key()));
        } else {
            ok = false;
            log.push(format!("{} install failed: {}", eco.key(), error_line(&o)));
        }
    }
    (ok, log.join("\n"))
}

// ---------------------------------------------------------------------------------------------
// History (runs.jsonl, newest last)

pub fn load_runs() -> Vec<RunRecord> {
    crate::modules::load_jsonl(crate::modules::ModuleKind::Security, "runs.jsonl")
}

pub fn save_runs(list: &[RunRecord]) {
    crate::modules::save_jsonl(crate::modules::ModuleKind::Security, "runs.jsonl", list, KEEP_RUNS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_and_summary() {
        let it = Item {
            eco: Eco::Npm,
            name: "lodash".into(),
            from: "4.17.15".into(),
            to: "4.17.21".into(),
            dev: false,
            direct: true,
            advisory: Some("GHSA-x".into()),
        };
        assert_eq!(message(&it, "4.17.21"), "Security: update lodash to 4.17.21 (GHSA-x)");
        let rec = RunRecord {
            items: vec![ItemResult { status: ItemStatus::Done, ..ItemResult::new(&it) }, ItemResult::new(&it)],
            tests: Some((false, String::new())),
            ..Default::default()
        };
        assert_eq!(rec.summary(), "1 updated, 1 failed; tests failed");
        assert!(rec.failed());
    }

    #[test]
    fn majors_for_a_joint_require() {
        assert_eq!(major_constraint("5.4.0"), "^5");
        assert_eq!(major_constraint("v13.5.2"), "^13");
    }

    /// Needs Composer (LOCALWI_PHP, LOCALWI_COMPOSER) and LOCALWI_SINTONIZA=<a copy of a project with
    /// pest 4 / phpunit 12>: pest, its Laravel plugin and PHPUnit fail alone and move together.
    #[test]
    #[ignore]
    fn real_composer_joint_major() {
        let php = PathBuf::from(std::env::var("LOCALWI_PHP").expect("LOCALWI_PHP"));
        let phar = PathBuf::from(std::env::var("LOCALWI_COMPOSER").expect("LOCALWI_COMPOSER"));
        let root = PathBuf::from(std::env::var("LOCALWI_SINTONIZA").expect("LOCALWI_SINTONIZA"));
        let tools = Tools { composer: Some((php, phar)), npm: None, path: std::env::var("PATH").unwrap_or_default() };
        let it = |name: &str, from: &str, to: &str| Item {
            eco: Eco::Composer,
            name: name.into(),
            from: from.into(),
            to: to.into(),
            dev: true,
            direct: true,
            advisory: None,
        };
        let items = vec![
            it("pestphp/pest", "4.7.8", "5.4.0"),
            it("pestphp/pest-plugin-laravel", "4.1.0", "5.0.1"),
            it("phpunit/phpunit", "12.5.33", "13.5.2"),
        ];
        let rec = update_project(&tools, None, "t", &root, items, GitMode::None, false, &|s| eprintln!("{s}"));
        for r in &rec.items {
            eprintln!("{} {:?} now={:?} err={:?}", r.item.name, r.status, r.now, r.error);
        }
        assert!(rec.items.iter().all(|r| r.status == ItemStatus::Done), "all three moved together");
        assert!(fs::read_to_string(root.join("composer.json")).unwrap().contains("\"pestphp/pest\": \"^5."));
    }

    /// Needs Composer (LOCALWI_PHP=php.exe, LOCALWI_COMPOSER=composer.phar): an exact constraint on
    /// a vulnerable version forces a new constraint; then a rollback from the copies (no git).
    #[test]
    #[ignore]
    fn real_composer_update_and_rollback() {
        let php = PathBuf::from(std::env::var("LOCALWI_PHP").expect("LOCALWI_PHP"));
        let phar = PathBuf::from(std::env::var("LOCALWI_COMPOSER").expect("LOCALWI_COMPOSER"));
        let root = std::env::temp_dir().join(format!("localwi-sec-composer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        // Composer 2.9+ refuses versions with advisories unless told otherwise.
        fs::write(
            root.join("composer.json"),
            r#"{"name":"t/t","version":"1.0.0","require":{"guzzlehttp/psr7":"1.8.0"},"config":{"audit":{"block-insecure":false}}}"#,
        )
        .unwrap();
        let tools = Tools { composer: Some((php, phar)), npm: None, path: std::env::var("PATH").unwrap_or_default() };
        let o = tools.run(Eco::Composer, &root, &["install", "--no-interaction"]);
        assert!(o.ok, "{}", o.text());
        assert_eq!(installed(&root, Eco::Composer, "guzzlehttp/psr7", true).as_deref(), Some("1.8.0"));

        let it = Item {
            eco: Eco::Composer,
            name: "guzzlehttp/psr7".into(),
            from: "1.8.0".into(),
            to: "1.8.4".into(),
            dev: false,
            direct: true,
            advisory: Some("GHSA-q7rv-6hp3-vh96".into()),
        };
        let rec = update_project(&tools, None, "t", &root, vec![it], GitMode::None, false, &|s| eprintln!("{s}"));
        assert_eq!(rec.error, None, "{rec:?}");
        let r = &rec.items[0];
        assert_eq!(r.status, ItemStatus::Done, "{r:?}");
        assert!(r.manifest_changed, "the exact constraint had to change");
        assert!(r.now.as_deref().is_some_and(|v| status::compare(v, "1.8.4").is_ge()), "{r:?}");
        assert!(fs::read_to_string(root.join("composer.json")).unwrap().contains("^1.8.4"));

        let (ok, log) = rollback(&tools, None, &root, &rec, &|s| eprintln!("{s}"));
        assert!(ok, "{log}");
        assert_eq!(installed(&root, Eco::Composer, "guzzlehttp/psr7", true).as_deref(), Some("1.8.0"));
        assert!(fs::read_to_string(root.join("vendor/composer/installed.json")).unwrap().contains("\"1.8.0\""));
        let _ = fs::remove_dir_all(&root);
    }

    /// Needs npm on PATH and LOCALWI_NPM_TEST=1: a throwaway project in git with a bare remote.
    #[test]
    #[ignore]
    fn real_npm_update_commit_push_and_rollback() {
        let Some(npm) = crate::services::find_on_path("npm.cmd") else { panic!("npm.cmd not on PATH") };
        let git = crate::git::git_bin(Path::new("")).expect("git");
        let base = std::env::temp_dir().join(format!("localwi-sec-npm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (remote, root) = (base.join("remote.git"), base.join("app"));
        fs::create_dir_all(&remote).unwrap();
        fs::create_dir_all(&root).unwrap();
        let g = |dir: &Path, args: &[&str]| crate::git::act(&git, dir, args, Duration::from_secs(120)).unwrap();
        g(&remote, &["init", "--bare", "-q"]);
        g(&root, &["init", "-q", "-b", "main"]);
        g(&root, &["remote", "add", "origin", &remote.display().to_string()]);
        fs::write(root.join("package.json"), r#"{"name":"t","version":"1.0.0","dependencies":{"lodash":"4.17.15"}}"#).unwrap();
        fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        let tools = Tools { composer: None, npm: Some(npm), path };
        assert!(tools.run(Eco::Npm, &root, &["install", "--no-audit", "--no-fund"]).ok);
        g(&root, &["add", "-A"]);
        g(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
        g(&root, &["push", "-q", "-u", "origin", "main"]);
        let first = g(&root, &["rev-parse", "HEAD"]);

        let it = Item {
            eco: Eco::Npm,
            name: "lodash".into(),
            from: "4.17.15".into(),
            to: "4.17.21".into(),
            dev: false,
            direct: true,
            advisory: Some("GHSA-35jh-r3h4-6jhm".into()),
        };
        let rec = update_project(&tools, Some(&git), "t", &root, vec![it], GitMode::CommitPush, false, &|s| eprintln!("{s}"));
        assert_eq!(rec.error, None, "{rec:?}");
        assert_eq!(rec.items[0].status, ItemStatus::Done, "{:?}", rec.items[0]);
        assert_eq!(rec.items[0].now.as_deref(), Some("4.17.21"));
        assert!(rec.pushed);
        let log = g(&root, &["log", "--format=%s", "-1"]);
        assert_eq!(log.trim(), "Security: update lodash to 4.17.21 (GHSA-35jh-r3h4-6jhm)");
        assert_eq!(g(&remote, &["rev-parse", "main"]).trim(), g(&root, &["rev-parse", "HEAD"]).trim());

        let (ok, log) = rollback(&tools, Some(&git), &root, &rec, &|s| eprintln!("{s}"));
        assert!(ok, "{log}");
        assert_eq!(installed(&root, Eco::Npm, "lodash", true).as_deref(), Some("4.17.15"));
        assert_ne!(g(&root, &["rev-parse", "HEAD"]).trim(), first.trim(), "a revert commit, pushed");
        assert_eq!(g(&remote, &["rev-parse", "main"]).trim(), g(&root, &["rev-parse", "HEAD"]).trim());
        let _ = fs::remove_dir_all(&base);
    }
}
