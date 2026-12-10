//! Site updates, one item at a time: core, plugins, themes. Before the run each plugin/theme
//! folder is copied; after it, a health check; a rollback restores files and commits. The
//! database is never exported or imported.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::audit::{self, Health};
use super::status;
use super::wpcli::{self, Wp};
pub use crate::modules::gitops::GitMode;
use crate::modules::gitops::Repo;

/// Per site, one per run.
const KEEP_BACKUPS: usize = 5;
const KEEP_RUNS: usize = 300;
/// Output kept per item.
const KEEP_OUTPUT: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ItemKind {
    Core,
    Plugin,
    Theme,
}

impl ItemKind {
    pub fn key(self) -> &'static str {
        match self {
            ItemKind::Core => "core",
            ItemKind::Plugin => "plugin",
            ItemKind::Theme => "theme",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Core => "WordPress",
            ItemKind::Plugin => crate::i18n::trs("Plugin"),
            ItemKind::Theme => crate::i18n::trs("Theme"),
        }
    }

    fn commit_message(self, slug: &str, version: &str) -> String {
        match self {
            ItemKind::Core if slug == CLASSICPRESS => format!("update cp {version}"),
            ItemKind::Core => format!("update wp {version}"),
            ItemKind::Plugin => format!("update plugin {slug} {version}"),
            ItemKind::Theme => format!("update theme {slug} {version}"),
        }
    }

    fn content_dir(self) -> &'static str {
        match self {
            ItemKind::Core => "",
            ItemKind::Plugin => "wp-content/plugins",
            ItemKind::Theme => "wp-content/themes",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Item {
    pub kind: ItemKind,
    /// "wordpress" for core.
    pub slug: String,
    pub name: String,
    pub from: Option<String>,
    /// Available version seen by the audit.
    pub to: Option<String>,
}

impl Item {
    pub fn display(&self) -> String {
        if self.kind == ItemKind::Core {
            if self.slug == CLASSICPRESS {
                "ClassicPress".into()
            } else {
                "WordPress".into()
            }
        } else if self.name.is_empty() {
            self.slug.clone()
        } else {
            self.name.clone()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemStatus {
    Done,
    Skipped,
    Failed,
    /// The run stopped before it.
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
    /// Reread when the run reached it.
    pub from: Option<String>,
    pub now: Option<String>,
    pub sha: Option<String>,
    pub output: String,
    pub error: Option<String>,
}

impl ItemResult {
    fn new(item: &Item) -> ItemResult {
        ItemResult { item: item.clone(), status: ItemStatus::Failed, from: item.from.clone(), now: None, sha: None, output: String::new(), error: None }
    }

    /// Files changed (even if the commit after failed).
    pub fn changed(&self) -> bool {
        self.now.is_some() && self.now != self.from
    }
}

/// One run on one site, as stored in the history.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    /// "20261117-154012"
    pub id: String,
    pub site: String,
    /// "2026-11-17 15:40"
    pub at: String,
    pub git_mode: GitMode,
    /// plugin/ and theme/ copies.
    pub backup: Option<PathBuf>,
    pub items: Vec<ItemResult>,
    /// git pull and push output.
    pub git_output: String,
    pub pushed: bool,
    pub health_before: Option<Health>,
    pub health_after: Option<Health>,
    /// Why the run stopped or the push failed.
    pub error: Option<String>,
    pub rollback: Option<String>,
}

impl RunRecord {
    /// The site answered before the run and doesn't after.
    pub fn broke_site(&self) -> bool {
        matches!((&self.health_before, &self.health_after), (Some(b), Some(a)) if b.ok && !a.ok)
    }

    /// Commits or copies to restore from.
    pub fn can_roll_back(&self) -> bool {
        self.rollback.is_none() && self.backup.as_ref().is_some_and(|b| b.is_dir()) && self.items.iter().any(ItemResult::changed)
    }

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
        if self.broke_site() {
            text += crate::i18n::trs("; the site stopped answering");
        }
        if self.rollback.is_some() {
            text += crate::i18n::trs("; rolled back");
        }
        text
    }
}

/// Pathspecs relative to the site folder.
fn scope(root: &Path, kind: ItemKind, slug: &str) -> Vec<String> {
    let mut v = match kind {
        ItemKind::Core => return vec![".".into()],
        ItemKind::Plugin if !root.join("wp-content/plugins").join(slug).is_dir() => vec![format!("wp-content/plugins/{slug}.php")],
        _ => vec![format!("{}/{slug}", kind.content_dir())],
    };
    // Its translations, if any (git warns about a missing folder before "did not match").
    let lang = format!("wp-content/languages/{}s", kind.key());
    if root.join(&lang).is_dir() {
        v.push(format!(":(glob){lang}/{slug}-*"));
    }
    v
}

// ---------------------------------------------------------------------------------------------
// Backups

/// No separators, not "." or "..".
pub fn path_safe(s: &str) -> bool {
    super::upstream::safe_slug(s) && !s.starts_with('.')
}

pub fn backups_dir(site: &str) -> PathBuf {
    crate::modules::backups_dir(crate::modules::ModuleKind::WordPress, site, "site")
}

/// A plugin or theme folder (or single-file plugin).
fn item_path(root: &Path, kind: ItemKind, slug: &str) -> Option<PathBuf> {
    if kind == ItemKind::Core || !path_safe(slug) {
        return None;
    }
    let base = root.join(kind.content_dir());
    let dir = base.join(slug);
    if dir.is_dir() {
        return Some(dir);
    }
    let file = base.join(format!("{slug}.php"));
    (kind == ItemKind::Plugin && file.is_file()).then_some(file)
}

/// Links are skipped.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_file() {
        if let Some(p) = to.parent() {
            fs::create_dir_all(p)?;
        }
        fs::copy(from, to)?;
        return Ok(());
    }
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        copy_tree(&e.path(), &to.join(e.file_name()))?;
    }
    Ok(())
}

fn remove_path(p: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(p),
        Ok(_) => fs::remove_file(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn backup_item(root: &Path, backup: &Path, kind: ItemKind, slug: &str) -> Result<(), String> {
    let Some(src) = item_path(root, kind, slug) else { return Ok(()) };
    let dest = backup.join(kind.key()).join(src.file_name().unwrap_or_default());
    copy_tree(&src, &dest).map_err(|e| e.to_string())
}

fn restore_item(root: &Path, backup: &Path, kind: ItemKind, slug: &str) -> Result<(), String> {
    if !path_safe(slug) {
        return Err("That name can't be a folder.".into());
    }
    let saved = backup.join(kind.key());
    let src = [saved.join(slug), saved.join(format!("{slug}.php"))].into_iter().find(|p| p.exists()).ok_or("No copy of it was kept.")?;
    let live = root.join(kind.content_dir()).join(src.file_name().unwrap_or_default());
    remove_path(&live).map_err(|e| format!("couldn't remove the new version: {e}"))?;
    copy_tree(&src, &live).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------------------------
// The run

/// ClassicPress's core slug ("wordpress" for WordPress).
pub const CLASSICPRESS: &str = "classicpress";

/// Core files at the site's top: wp-admin, wp-includes and loose files (not wp-config.php or wp-content).
fn core_entries(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            if p.is_dir() {
                name == "wp-admin" || name == "wp-includes"
            } else {
                name != "wp-config.php" && (name.ends_with(".php") || name == "license.txt" || name == "readme.html")
            }
        })
        .collect();
    v.sort();
    v
}

fn backup_core(root: &Path, backup: &Path) -> Result<(), String> {
    let dest = backup.join("core");
    for p in core_entries(root) {
        copy_tree(&p, &dest.join(p.file_name().unwrap_or_default())).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

/// Restore the core files copied before the update.
fn restore_core(root: &Path, backup: &Path) -> Result<(), String> {
    let saved = backup.join("core");
    if !saved.join("wp-includes").is_dir() {
        return Err("No copy of the core files was kept.".into());
    }
    for e in fs::read_dir(&saved).map_err(|e| e.to_string())?.flatten() {
        let live = root.join(e.file_name());
        if e.path().is_dir() {
            // wp-admin and wp-includes as they were (files the update added go too).
            remove_path(&live).map_err(|err| format!("couldn't remove {}: {err}", live.display()))?;
        }
        copy_tree(&e.path(), &live).map_err(|err| err.to_string())?;
    }
    Ok(())
}

/// Updates ClassicPress with its own Core_Upgrader (its own update server, not wordpress.org).
/// Prints JSON between markers, apart from PHP warnings. Run with `wp eval-file`.
const CP_UPDATE_PHP: &str = r#"<?php
// Written by Localwi: updates ClassicPress with its own upgrader (`wp core update` would install WordPress).
if ( ! defined( 'ABSPATH' ) ) {
	exit( 1 );
}
$localwi_out = function ( $status, $error = null, $messages = array() ) {
	echo "\n@@LOCALWI-JSON@@" . json_encode( array( 'status' => $status, 'error' => $error, 'output' => implode( "\n", $messages ) ) ) . "@@LOCALWI-JSON@@\n";
};
require_once ABSPATH . 'wp-admin/includes/plugin.php';
require_once ABSPATH . 'wp-admin/includes/update.php';
require_once ABSPATH . 'wp-admin/includes/file.php';
require_once ABSPATH . 'wp-admin/includes/misc.php';
require_once ABSPATH . 'wp-admin/includes/class-wp-upgrader.php';
if ( 'direct' !== get_filesystem_method( array(), WP_CONTENT_DIR ) ) {
	$localwi_out( 'failed', "The site doesn't write files directly. Add define('FS_METHOD', 'direct'); to wp-config.php." );
	return;
}
if ( function_exists( 'set_time_limit' ) ) {
	@set_time_limit( 0 );
}
wp_version_check( array(), true );
$localwi_best = null;
foreach ( (array) get_core_updates( array( 'dismissed' => true ) ) as $u ) {
	if ( isset( $u->response, $u->version ) && 'upgrade' === $u->response && ( null === $localwi_best || version_compare( $u->version, $localwi_best->version, '>' ) ) ) {
		$localwi_best = $u;
	}
}
if ( ! $localwi_best ) {
	$localwi_out( 'skipped' );
	return;
}
$localwi_skin   = new Automatic_Upgrader_Skin();
$localwi_result = ( new Core_Upgrader( $localwi_skin ) )->upgrade( $localwi_best );
$localwi_msgs   = array_map( 'wp_strip_all_tags', (array) $localwi_skin->get_upgrade_messages() );
if ( is_wp_error( $localwi_result ) ) {
	$localwi_out( 'failed', $localwi_result->get_error_message(), $localwi_msgs );
	return;
}
if ( false === $localwi_result || null === $localwi_result ) {
	$localwi_out( 'failed', 'The upgrader stopped without saying why.', $localwi_msgs );
	return;
}
require_once ABSPATH . 'wp-admin/includes/upgrade.php';
wp_upgrade();
$localwi_out( 'done', null, $localwi_msgs );
"#;

/// (ok, output, error)
fn classicpress_update(wp: &Wp, root: &Path) -> (bool, String, String) {
    let script = super::super::data_dir(super::super::ModuleKind::WordPress).join("classicpress-core-update.php");
    if let Some(d) = script.parent() {
        let _ = fs::create_dir_all(d);
    }
    if let Err(e) = fs::write(&script, CP_UPDATE_PHP) {
        return (false, String::new(), format!("Couldn't write {}: {e}", script.display()));
    }
    let o = wp.run(root, &["eval-file", &script.to_string_lossy(), "--skip-plugins", "--skip-themes"], Duration::from_secs(900));
    parse_cp_result(&format!("{}\n{}", o.stdout, o.stderr), &o)
}

fn parse_cp_result(raw: &str, o: &wpcli::Out) -> (bool, String, String) {
    const MARK: &str = "@@LOCALWI-JSON@@";
    let mut parts = raw.split(MARK);
    let before = parts.next().unwrap_or_default().trim().to_string();
    let Some(v) = parts.next().and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok()) else {
        return (false, raw.trim().to_string(), wpcli::error_line(o));
    };
    let text = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string();
    let output = format!("{}\n{before}", text("output")).trim().to_string();
    let ok = matches!(text("status").as_str(), "done" | "skipped");
    let error = if ok { String::new() } else { Some(text("error")).filter(|e| !e.is_empty()).unwrap_or_else(|| "ClassicPress's upgrader failed.".into()) };
    (ok, output, error)
}

fn installed(wp: &Wp, root: &Path, kind: ItemKind, slug: &str) -> Option<String> {
    match kind {
        ItemKind::Core => audit::core_version_at(root),
        _ => wp.value(root, &[kind.key(), "get", slug, "--field=version", "--skip-plugins", "--skip-themes"]),
    }
    .filter(|v| status::is_valid(v))
}

/// Stops before anything when git isn't ready.
pub fn update_site(wp: &Wp, git: Option<&Path>, t: &super::Target, mut items: Vec<Item>, mode: GitMode, step: &dyn Fn(&str)) -> RunRecord {
    let now = chrono::Local::now();
    let mut rec = RunRecord {
        id: now.format("%Y%m%d-%H%M%S").to_string(),
        site: t.name.clone(),
        at: now.format("%Y-%m-%d %H:%M").to_string(),
        git_mode: mode,
        ..Default::default()
    };
    items.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.slug.cmp(&b.slug)));
    items.dedup();
    let root = t.root.as_path();
    let stop = |mut rec: RunRecord, why: String| {
        rec.items =
            items.iter().map(|i| ItemResult { status: ItemStatus::NotRun, error: Some("The run stopped before it.".into()), ..ItemResult::new(i) }).collect();
        rec.error = Some(why);
        rec
    };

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

    // The run folder: copies of plugins and themes (and ClassicPress's core files).
    let dir = backups_dir(&t.name).join(&rec.id);
    if let Err(e) = fs::create_dir_all(&dir) {
        return stop(rec, format!("Couldn't create the backup folder {}: {e}", dir.display()));
    }
    rec.backup = Some(dir.clone());
    crate::modules::rotate(&backups_dir(&t.name), KEEP_BACKUPS);

    if let Some(web) = &t.web {
        step("Checking the site answers");
        rec.health_before = Some(audit::check_health(web));
    }

    let mut commits = 0;
    for it in &items {
        step(&format!("Updating {}", it.display()));
        let mut res = update_item(wp, repo.as_ref(), root, &dir, it);
        crate::modules::keep_tail(&mut res.output, KEEP_OUTPUT);
        commits += usize::from(res.sha.is_some());
        rec.items.push(res);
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

    if let Some(web) = &t.web {
        step("Checking the site still answers");
        rec.health_after = Some(audit::check_health(web));
    }
    rec
}

fn update_item(wp: &Wp, repo: Option<&Repo>, root: &Path, backup: &Path, it: &Item) -> ItemResult {
    let mut res = ItemResult::new(it);
    let fail = |mut res: ItemResult, e: String| {
        res.error = Some(e);
        res
    };
    if it.kind != ItemKind::Core && !path_safe(&it.slug) {
        return fail(res, "That name can't be a folder.".into());
    }
    res.from = installed(wp, root, it.kind, &it.slug).or_else(|| it.from.clone());
    let before = scope(root, it.kind, &it.slug);
    let exclude = match repo.map(|r| r.prepare(&before, it.kind == ItemKind::Core)) {
        Some(Err(e)) => return fail(res, e),
        Some(Ok(x)) => x,
        None => Vec::new(),
    };

    let (ok, output, error) = if it.kind == ItemKind::Core && it.slug == CLASSICPRESS {
        // `wp core update` would install WordPress over ClassicPress: use its own upgrader, after
        // copying the core files (`wp core download` can't restore ClassicPress).
        if let Err(e) = backup_core(root, backup) {
            return fail(res, format!("Couldn't keep a copy of the core files, so it wasn't updated: {e}"));
        }
        classicpress_update(wp, root)
    } else {
        let args: Vec<&str> = match it.kind {
            ItemKind::Core => vec!["core", "update"],
            _ => {
                if let Err(e) = backup_item(root, backup, it.kind, &it.slug) {
                    return fail(res, format!("Couldn't keep a copy of its files, so it wasn't updated: {e}"));
                }
                // WordPress caches the update check for 12 hours and `plugin update` trusts it, so a newer
                // release would end as "already updated".
                let transient = if it.kind == ItemKind::Plugin { "update_plugins" } else { "update_themes" };
                wp.run(root, &["transient", "delete", transient, "--network"], Duration::from_secs(120));
                vec![it.kind.key(), "update", &it.slug]
            }
        };
        let o = wp.run(root, &args, Duration::from_secs(900));
        let mut output = o.text();
        if o.ok {
            if it.kind == ItemKind::Core {
                output = format!("{output}\n{}", wp.run(root, &["core", "update-db"], Duration::from_secs(300)).text());
            }
            // Translations go in the same commit.
            let lang: Vec<&str> = match it.kind {
                ItemKind::Core => vec!["language", "core", "update"],
                _ => vec!["language", it.kind.key(), "update", &it.slug],
            };
            output = format!("{output}\n{}", wp.run(root, &lang, Duration::from_secs(300)).text());
        }
        (o.ok, output, wpcli::error_line(&o))
    };
    res.output = output;
    res.now = installed(wp, root, it.kind, &it.slug);
    if !ok {
        return fail(res, error);
    }

    let unchanged = match (&res.now, &res.from) {
        (None, _) => true,
        (Some(n), Some(f)) => status::compare(n, f).is_le(),
        (Some(_), None) => false,
    };
    if unchanged {
        // "No change" counts only at the version the audit saw.
        let at = res.now.clone().or_else(|| res.from.clone());
        if let (Some(to), Some(at)) = (&it.to, at) {
            if status::is_valid(to) && status::compare(&at, to).is_lt() {
                return fail(
                    res,
                    format!(
                        "WordPress didn't offer version {to}; it's still on {at}. A fresh release can take a few hours to be offered: try again later. \
                         If it persists, check the new version's requirements (PHP, WordPress) or whether a plugin blocks updates."
                    ),
                );
            }
        }
        res.status = ItemStatus::Skipped;
        return res;
    }

    if let Some(r) = repo {
        let version = res.now.clone().unwrap_or_default();
        // Again: the update may have brought the first translations.
        let mut excludes: Vec<String> = exclude.iter().map(|p| format!(":(top,exclude,literal){p}")).collect();
        // WordPress's scratch folder during updates. Named only when not ignored: git add fails on
        // a pathspec naming an ignored path.
        if !r.ignored("wp-content/upgrade") {
            excludes.push(":(exclude)wp-content/upgrade".into());
        }
        match r.commit(&it.kind.commit_message(&it.slug, &version), &scope(root, it.kind, &it.slug), &excludes) {
            Ok(sha) => res.sha = sha,
            Err(e) => return fail(res, e),
        }
        if !exclude.is_empty() {
            let shown: Vec<&str> = exclude.iter().take(10).map(String::as_str).collect();
            res.output = format!(
                "{}\n\nLeft out of the commit: {} file(s) already changed before the update: {}{}",
                res.output,
                exclude.len(),
                shown.join(", "),
                if exclude.len() > 10 { "..." } else { "" }
            );
        }
    }
    res.status = ItemStatus::Done;
    res
}

/// Revert the run's commits (or restore the copies). The database stays as is.
/// (all went well, what was done)
pub fn rollback(wp: &Wp, git: Option<&Path>, root: &Path, rec: &RunRecord, step: &dyn Fn(&str)) -> (bool, String) {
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

    for r in rec.items.iter().rev().filter(|r| r.changed()) {
        if reverted && r.sha.is_some() {
            continue;
        }
        let name = r.item.display();
        let from = r.from.clone().unwrap_or_default();
        step(&format!("Putting {name} back"));
        let done = match r.item.kind {
            ItemKind::Core if r.item.slug == CLASSICPRESS => restore_core(root, dir),
            ItemKind::Core if status::is_valid(&from) => {
                let o = wp.run(root, &["core", "download", &format!("--version={from}"), "--force", "--skip-content"], Duration::from_secs(900));
                if o.ok {
                    Ok(())
                } else {
                    Err(wpcli::error_line(&o))
                }
            }
            ItemKind::Core => Err("the version before isn't known".into()),
            k => restore_item(root, dir, k, &r.item.slug),
        };
        match done {
            Ok(()) => log.push(format!("{name} is back on {from}.")),
            Err(e) => {
                ok = false;
                log.push(format!("{name}: {e}"));
            }
        }
    }

    (ok, log.join("\n"))
}

// ---------------------------------------------------------------------------------------------
// History (runs.jsonl, newest last)

pub fn load_runs() -> Vec<RunRecord> {
    crate::modules::load_jsonl(crate::modules::ModuleKind::WordPress, "runs.jsonl")
}

pub fn save_runs(list: &[RunRecord]) {
    crate::modules::save_jsonl(crate::modules::ModuleKind::WordPress, "runs.jsonl", list, KEEP_RUNS);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::gitops::parse_porcelain_z;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("localwi-wpupd-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// Needs a throwaway site with old versions, in git, with a database:
    /// LOCALWI_PHP=<php.exe> LOCALWI_WP_SITE=<folder> cargo test real_wp_update -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_wp_update() {
        let php = std::env::var("LOCALWI_PHP").expect("LOCALWI_PHP");
        let root = PathBuf::from(std::env::var("LOCALWI_WP_SITE").expect("LOCALWI_WP_SITE"));
        let tools_root = std::env::temp_dir().join("localwi-wp-audit");
        let wp = Wp::with(php.into(), crate::tools::path(&tools_root, crate::tools::Tool::WpCli).expect("run real_wp_audit first"), tools_root.join("cache"));
        let git = crate::git::git_bin(Path::new("")).expect("git");
        let t = super::super::Target { name: "wptest".into(), root: root.clone(), web: None, site_url: None };
        let mut a = audit::SiteAudit::default();
        assert!(audit::inspect_cli(&wp, &root, &mut a), "WP-CLI loads the site");
        let mut items: Vec<Item> = a
            .components
            .iter()
            .filter(|c| c.update.is_some())
            .map(|c| Item {
                kind: if c.kind == audit::CompKind::Theme { ItemKind::Theme } else { ItemKind::Plugin },
                slug: c.slug.clone(),
                name: c.name.clone(),
                from: c.version.clone(),
                to: c.update.clone(),
            })
            .collect();
        // ClassicPress: not in the audit (it comes from GitHub); the upgrader finds it.
        let cp = audit::is_classicpress(&root);
        let core_from = audit::core_version_at(&root);
        items.push(Item {
            kind: ItemKind::Core,
            slug: if cp { CLASSICPRESS.into() } else { "wordpress".into() },
            name: String::new(),
            from: core_from,
            to: if cp { None } else { a.core_update.clone() },
        });
        println!("items: {:?}", items.iter().map(|i| format!("{} {:?}->{:?}", i.slug, i.from, i.to)).collect::<Vec<_>>());
        // Database contents: the rollback leaves them alone.
        wp.run(&root, &["option", "update", "localwi_marker", "before"], Duration::from_secs(60));

        let t0 = std::time::Instant::now();
        // LOCALWI_WP_GIT=none: no commits; rollback uses the copies and wordpress.org.
        let mode = if std::env::var("LOCALWI_WP_GIT").is_ok_and(|v| v == "none") { GitMode::None } else { GitMode::Commit };
        let rec = update_site(&wp, Some(&git), &t, items, mode, &|s| println!("  {s}"));
        println!("summary: {} error: {:?} backup: {:?} ({:?})", rec.summary(), rec.error, rec.backup, t0.elapsed());
        for r in &rec.items {
            println!("  {:<18} {:?} {:?}->{:?} sha={:?} err={:?}", r.item.slug, r.status, r.from, r.now, r.sha, r.error);
        }
        assert!(rec.error.is_none());
        assert!(rec.items.iter().all(|r| r.status == ItemStatus::Done && r.sha.is_some() == mode.commits()), "every item updated (and committed)");
        if mode.commits() {
            let log = crate::git::act(&git, &root, &["log", "--format=%s", "-6"], Duration::from_secs(30)).unwrap();
            println!("git log:\n{log}");
            assert!(log.contains(if cp { "update cp " } else { "update wp " }));
            let dirty = crate::git::act(&git, &root, &["status", "--porcelain"], Duration::from_secs(30)).unwrap();
            assert!(dirty.lines().all(|l| l.contains("wp-content/upgrade")), "nothing left uncommitted: {dirty}");
        }
        wp.run(&root, &["option", "update", "localwi_marker", "after"], Duration::from_secs(60));

        let (ok, log) = rollback(&wp, Some(&git), &root, &rec, &|s| println!("  {s}"));
        println!("rollback ok={ok}\n{log}");
        assert!(ok);
        assert_eq!(audit::core_version_at(&root), rec.items.iter().find(|r| r.item.kind == ItemKind::Core).unwrap().from);
        for r in rec.items.iter().filter(|r| r.item.kind != ItemKind::Core) {
            assert_eq!(installed(&wp, &root, r.item.kind, &r.item.slug), r.from, "{} back", r.item.slug);
        }
        assert_eq!(wp.value(&root, &["option", "get", "localwi_marker"]).as_deref(), Some("after"), "the database isn't restored");
        let dirty = crate::git::act(&git, &root, &["status", "--porcelain"], Duration::from_secs(30)).unwrap();
        if mode.commits() {
            assert!(dirty.lines().all(|l| l.contains("wp-content/upgrade")), "the revert is committed: {dirty}");
        } else {
            println!(
                "left over against the first commit:
{dirty}"
            );
        }
    }

    #[test]
    fn classicpress_result() {
        let o = wpcli::Out { ok: true, stdout: String::new(), stderr: String::new() };
        let raw = "Warning: x\n@@LOCALWI-JSON@@{\"status\":\"done\",\"error\":null,\"output\":\"Updating to 2.4.1\"}@@LOCALWI-JSON@@\n";
        let (ok, out, _) = parse_cp_result(raw, &o);
        assert!(ok);
        assert!(out.starts_with("Updating to 2.4.1") && out.contains("Warning: x"));
        let raw = "@@LOCALWI-JSON@@{\"status\":\"failed\",\"error\":\"Download failed.\",\"output\":\"\"}@@LOCALWI-JSON@@";
        assert_eq!(parse_cp_result(raw, &o), (false, String::new(), "Download failed.".into()));
        let bad = wpcli::Out { ok: false, stdout: String::new(), stderr: "Error: Error establishing a database connection.".into() };
        let (ok, _, e) = parse_cp_result("Error: Error establishing a database connection.", &bad);
        assert!(!ok && e.contains("database connection"));
    }

    #[test]
    fn copies_and_restores_the_core() {
        let site = tmp("cpsite");
        let backup = tmp("cpbackup");
        fs::create_dir_all(site.join("wp-includes")).unwrap();
        fs::create_dir_all(site.join("wp-admin")).unwrap();
        fs::create_dir_all(site.join("wp-content/plugins")).unwrap();
        fs::write(site.join("wp-includes/version.php"), "old").unwrap();
        fs::write(site.join("wp-admin/a.php"), "old").unwrap();
        fs::write(site.join("index.php"), "old").unwrap();
        fs::write(site.join("wp-config.php"), "secret").unwrap();
        fs::write(site.join("wp-content/plugins/p.php"), "mine").unwrap();
        backup_core(&site, &backup).unwrap();
        assert!(!backup.join("core/wp-config.php").exists() && !backup.join("core/wp-content").exists());
        // The update changes and adds files; the site's own files change too.
        fs::write(site.join("wp-includes/version.php"), "new").unwrap();
        fs::write(site.join("wp-includes/added.php"), "new").unwrap();
        fs::write(site.join("index.php"), "new").unwrap();
        fs::write(site.join("wp-config.php"), "secret2").unwrap();
        restore_core(&site, &backup).unwrap();
        assert_eq!(fs::read_to_string(site.join("wp-includes/version.php")).unwrap(), "old");
        assert!(!site.join("wp-includes/added.php").exists());
        assert_eq!(fs::read_to_string(site.join("index.php")).unwrap(), "old");
        assert_eq!(fs::read_to_string(site.join("wp-config.php")).unwrap(), "secret2", "the site's config is left alone");
        assert_eq!(fs::read_to_string(site.join("wp-content/plugins/p.php")).unwrap(), "mine");
        let _ = fs::remove_dir_all(site);
        let _ = fs::remove_dir_all(backup);
    }

    #[test]
    fn porcelain_paths() {
        let out = " M wp-includes/version.php\0?? wp-content/x.txt\0R  new.php\0old.php\0";
        assert_eq!(parse_porcelain_z(out), vec!["wp-includes/version.php", "wp-content/x.txt", "new.php", "old.php"]);
    }

    #[test]
    fn unsafe_slugs_are_not_paths() {
        assert!(path_safe("contact-form-7"));
        assert!(!path_safe(".."));
        assert!(!path_safe("a/b"));
        assert!(!path_safe("..\\x"));
    }

    #[test]
    fn copies_and_restores_a_plugin() {
        let site = tmp("site");
        let backup = tmp("backup");
        let p = site.join("wp-content/plugins/acme");
        fs::create_dir_all(p.join("inc")).unwrap();
        fs::write(p.join("acme.php"), "v1").unwrap();
        fs::write(p.join("inc/a.php"), "a1").unwrap();
        fs::write(site.join("wp-content/plugins/hello.php"), "dolly").unwrap();
        backup_item(&site, &backup, ItemKind::Plugin, "acme").unwrap();
        backup_item(&site, &backup, ItemKind::Plugin, "hello").unwrap();
        // The update changes, adds and removes files.
        fs::write(p.join("acme.php"), "v2").unwrap();
        fs::write(p.join("new.php"), "n").unwrap();
        fs::remove_file(p.join("inc/a.php")).unwrap();
        fs::write(site.join("wp-content/plugins/hello.php"), "changed").unwrap();
        restore_item(&site, &backup, ItemKind::Plugin, "acme").unwrap();
        restore_item(&site, &backup, ItemKind::Plugin, "hello").unwrap();
        assert_eq!(fs::read_to_string(p.join("acme.php")).unwrap(), "v1");
        assert_eq!(fs::read_to_string(p.join("inc/a.php")).unwrap(), "a1");
        assert!(!p.join("new.php").exists());
        assert_eq!(fs::read_to_string(site.join("wp-content/plugins/hello.php")).unwrap(), "dolly");
        assert!(restore_item(&site, &backup, ItemKind::Theme, "nope").is_err());
        let _ = fs::remove_dir_all(site);
        let _ = fs::remove_dir_all(backup);
    }

    #[test]
    fn rotation_keeps_the_newest() {
        let d = tmp("rotate");
        for id in ["20261101-100000", "20261102-100000", "20261103-100000", "20261104-100000"] {
            fs::create_dir_all(d.join(id)).unwrap();
        }
        crate::modules::rotate(&d, 2);
        let mut left: Vec<String> = fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        left.sort();
        assert_eq!(left, vec!["20261103-100000", "20261104-100000"]);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_run_that_broke_the_site() {
        let ok = Health { ok: true, checks: vec![] };
        let bad = Health { ok: false, checks: vec![] };
        let it = Item { kind: ItemKind::Plugin, slug: "a".into(), name: String::new(), from: Some("1.0".into()), to: Some("1.1".into()) };
        let mut r = RunRecord { health_before: Some(ok.clone()), health_after: Some(bad.clone()), ..Default::default() };
        r.items.push(ItemResult { status: ItemStatus::Done, now: Some("1.1".into()), ..ItemResult::new(&it) });
        r.items.push(ItemResult { status: ItemStatus::Skipped, now: Some("2.0".into()), from: Some("2.0".into()), ..ItemResult::new(&it) });
        assert!(r.broke_site());
        assert_eq!(r.summary(), "1 updated, 1 no change; the site stopped answering");
        assert!(r.items[0].changed() && !r.items[1].changed());
        r.health_before = Some(bad);
        assert!(!r.broke_site(), "it was already down");
    }
}
