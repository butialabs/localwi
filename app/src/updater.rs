//! Self-update from GitHub releases (built by .github/workflows/release.yml from tags like 0.4.0).
//! Windows: download this machine's portable zip, verify it against SHA256SUMS.txt, swap
//! localwi.exe for the running one (Windows allows renaming a running program), start the new
//! one and quit; the old file is deleted on next start. The setup.exe is for first installs only.
//! macOS: the whole Localwi.app is swapped (its signature covers the bundle); the old one waits
//! as .Localwi-old.app until the new one starts.

use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::catalog;

pub const REPO: &str = "butialabs/localwi";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    /// `asset`: (file name, URL); `sums`: the SHA256SUMS.txt URL.
    Available {
        version: String,
        notes: String,
        page: String,
        asset: Option<(String, String)>,
        sums: Option<String>,
    },
    Downloading,
    Ready,
    Failed(String),
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

pub struct Updater {
    pub state: State,
    pub history: History,
    last_check: Option<Instant>,
    /// Read once: the name changes after the swap.
    exe: Option<PathBuf>,
}

pub type Shared = Arc<Mutex<Updater>>;

pub fn new() -> Shared {
    // Remove what the last update left behind.
    let exe = std::env::current_exe().ok();
    if let Some(e) = &exe {
        let _ = std::fs::remove_file(e.with_extension("old.exe"));
    }
    if let Some(old) = old_bundle() {
        let _ = std::fs::remove_dir_all(old);
    }
    Arc::new(Mutex::new(Updater { state: State::Idle, history: History::Idle, last_check: None, exe }))
}

#[derive(Clone, Default)]
pub enum History {
    #[default]
    Idle,
    Loading,
    Loaded(Arc<Vec<ReleaseNote>>),
    Failed(String),
}

pub struct ReleaseNote {
    pub tag: String,
    pub date: String,
    pub body: String,
    pub page: String,
}

fn parse_history(json: &str) -> Result<Vec<ReleaseNote>, String> {
    let releases: Vec<Release> = serde_json::from_str(json).map_err(|e| crate::trf!("Unexpected answer from GitHub: {e}", e))?;
    let mut notes: Vec<_> = releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .map(|r| ReleaseNote { tag: r.tag_name, date: r.published_at.unwrap_or_default(), body: r.body.unwrap_or_default(), page: r.html_url })
        .collect();
    notes.sort_by(|a, b| b.date.cmp(&a.date));
    notes.truncate(5);
    Ok(notes)
}

pub fn load_history(u: &Shared, ctx: &eframe::egui::Context) {
    let Ok(mut g) = u.lock() else { return };
    if matches!(g.history, History::Loading) {
        return;
    }
    g.history = History::Loading;
    drop(g);
    let (u, ctx) = (u.clone(), ctx.clone());
    std::thread::spawn(move || {
        let history = match catalog::fetch_text(&format!("https://api.github.com/repos/{REPO}/releases?per_page=30")).and_then(|text| parse_history(&text)) {
            Ok(notes) => History::Loaded(Arc::new(notes)),
            Err(e) => History::Failed(e),
        };
        if let Ok(mut g) = u.lock() {
            g.history = history;
        }
        ctx.request_repaint();
    });
}

fn nums(v: &str) -> Vec<u64> {
    v.trim_start_matches(['v', 'V']).split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).map(|x| x.parse().unwrap_or(0)).collect()
}

/// Numeric parts in order, so "1.0.0" counts as newer than "1.0" (release tags always have three).
pub fn is_newer(remote: &str, current: &str) -> bool {
    nums(remote) > nums(current)
}

/// As release file names spell it.
pub fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    }
}

/// As release file names spell it.
const OS_KEY: &str = if cfg!(target_os = "macos") { "macos" } else { "windows" };

/// macOS: where the old app waits until the new one starts.
fn old_bundle() -> Option<PathBuf> {
    let b = crate::platform::app_bundle()?;
    Some(b.parent()?.join(".Localwi-old.app"))
}

/// The portable zip for this system and architecture.
fn pick_asset(assets: &[Asset], arch: &str) -> Option<(String, String)> {
    let zip = format!("-{OS_KEY}-{arch}.zip");
    assets
        .iter()
        .find(|a| {
            let n = a.name.to_lowercase();
            n.starts_with("localwi") && n.ends_with(&zip)
        })
        .map(|a| (a.name.clone(), a.browser_download_url.clone()))
}

/// From SHA256SUMS.txt ("<hex>  <name>" lines).
fn listed_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut parts = l.split_whitespace();
        let hash = parts.next()?;
        let file = parts.next()?.trim_start_matches('*');
        (file.eq_ignore_ascii_case(name) && hash.len() == 64).then(|| hash.to_lowercase())
    })
}

pub fn file_sha256(path: &std::path::Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).map_err(|e| e.to_string())?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The installer's per-user uninstall entry, so Windows' app list shows the new version.
/// Same AppId as packaging/windows/localwi.iss.
#[cfg(windows)]
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6D3B7C1E-4A2F-4E8B-9C5D-1F0A2B3C4D5E}_is1";

#[cfg(not(windows))]
fn note_installed_version(_version: &str) {}

#[cfg(windows)]
fn note_installed_version(version: &str) {
    let mut q = crate::services::system_cmd("reg");
    q.args(["query", UNINSTALL_KEY]);
    crate::services::hide_window(&mut q);
    if q.output().is_ok_and(|o| o.status.success()) {
        let mut c = crate::services::system_cmd("reg");
        c.args(["add", UNINSTALL_KEY, "/v", "DisplayVersion", "/d", version, "/f"]);
        crate::services::hide_window(&mut c);
        let _ = c.output();
    }
}

fn set(u: &Shared, s: State) {
    if let Ok(mut g) = u.lock() {
        g.state = s;
    }
}

/// In the background.
pub fn check(u: &Shared, ctx: &eframe::egui::Context) {
    if let Ok(mut g) = u.lock() {
        if matches!(g.state, State::Checking | State::Downloading) {
            return;
        }
        g.state = State::Checking;
        g.last_check = Some(Instant::now());
    }
    let u = u.clone();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
        let st = match catalog::fetch_text(&url) {
            Ok(text) => match serde_json::from_str::<Release>(&text) {
                Ok(r) if !r.draft && !r.prerelease && is_newer(&r.tag_name, CURRENT) => State::Available {
                    version: r.tag_name.trim_start_matches(['v', 'V']).to_string(),
                    notes: r.body.unwrap_or_default(),
                    page: r.html_url,
                    asset: pick_asset(&r.assets, arch()),
                    sums: r.assets.iter().find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt")).map(|a| a.browser_download_url.clone()),
                },
                Ok(_) => State::UpToDate,
                Err(e) => State::Failed(crate::trf!("Unexpected answer from GitHub: {e}", e)),
            },
            Err(e) => State::Failed(crate::trf!("Couldn't reach GitHub: {e}", e)),
        };
        set(&u, st);
        ctx.request_repaint();
    });
}

/// At start and every 6 hours, when automatic checks are on.
pub fn tick(u: &Shared, ctx: &eframe::egui::Context, auto: bool) {
    if !auto {
        return;
    }
    let due = u.lock().map(|g| g.last_check.is_none_or(|t| t.elapsed() >= CHECK_EVERY)).unwrap_or(false);
    if due {
        check(u, ctx);
    }
}

pub fn download_and_swap(u: &Shared, ctx: &eframe::egui::Context) {
    let exe = match u.lock().ok().and_then(|g| g.exe.clone()) {
        Some(e) => e,
        None => {
            set(u, State::Failed(crate::i18n::tr("Couldn't tell where Localwi is installed.")));
            return;
        }
    };
    let (asset_name, asset, sums, version) = match u.lock().map(|g| g.state.clone()) {
        Ok(State::Available { asset: Some((n, a)), sums, version, .. }) => (n, a, sums, version),
        Ok(State::Available { asset: None, .. }) => {
            set(
                u,
                State::Failed(crate::trf!(
                    "This release has no download for {os} {arch} yet. Use its release page.",
                    os = crate::platform::OS_NAME,
                    arch = arch()
                )),
            );
            return;
        }
        _ => return,
    };
    #[cfg(target_os = "macos")]
    if crate::platform::app_bundle().is_none() {
        set(u, State::Failed(crate::i18n::tr("Only Localwi.app updates itself. Download the new version from its release page.")));
        return;
    }
    set(u, State::Downloading);
    let u = u.clone();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let r = (|| -> Result<(), String> {
            let tmp = std::env::temp_dir().join("localwi-update");
            let _ = std::fs::remove_dir_all(&tmp);
            std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
            let file = tmp.join("update.zip");
            catalog::download(&asset, &file)?;
            // The download must match the release's checksum; a release without one isn't installed.
            let sums_url = sums.as_ref().ok_or_else(|| crate::i18n::tr("This release has no SHA256SUMS.txt, so the update wasn't installed."))?;
            let list = catalog::fetch_text(sums_url).map_err(|e| crate::trf!("Couldn't read the release's checksums: {e}", e))?;
            let want = listed_sum(&list, &asset_name).ok_or_else(|| crate::i18n::tr("The release's checksums don't list this download."))?;
            if file_sha256(&file)? != want {
                return Err(crate::i18n::tr("The download doesn't match the release's checksum, so it wasn't installed."));
            }
            #[cfg(target_os = "macos")]
            {
                let _ = &exe;
                swap_bundle(&file, &tmp)?;
                note_installed_version(&version);
                Ok(())
            }
            #[cfg(not(target_os = "macos"))]
            {
                let mut tar = crate::services::system_cmd("tar");
                tar.arg("-xf").arg(&file).arg("-C").arg(&tmp);
                crate::services::hide_window(&mut tar);
                if !tar.status().map_err(|e| e.to_string())?.success() {
                    return Err(crate::i18n::tr("Couldn't unpack the update."));
                }
                let new_exe: PathBuf =
                    crate::services::find_exe(&tmp, "localwi.exe", 3).ok_or_else(|| crate::i18n::tr("The download has no localwi.exe inside."))?;
                // The new version goes where the old one was.
                let old = exe.with_extension("old.exe");
                let _ = std::fs::remove_file(&old);
                std::fs::rename(&exe, &old).map_err(|e| crate::trf!("Couldn't move the running program aside: {e}", e))?;
                if let Err(e) = std::fs::copy(&new_exe, &exe) {
                    let _ = std::fs::rename(&old, &exe);
                    return Err(crate::trf!("Couldn't put the new version in place: {e}", e));
                }
                note_installed_version(&version);
                Ok(())
            }
        })();
        set(
            &u,
            match r {
                Ok(()) => State::Ready,
                Err(e) => State::Failed(e),
            },
        );
        ctx.request_repaint();
    });
}

/// macOS: unpack with ditto (keeps links and attributes), check for Localwi.app, swap it in
/// and move the running one aside.
#[cfg(target_os = "macos")]
fn swap_bundle(zip: &std::path::Path, tmp: &std::path::Path) -> Result<(), String> {
    let bundle = crate::platform::app_bundle().ok_or_else(|| crate::i18n::tr("Localwi isn't running from Localwi.app."))?;
    let out = Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(zip).arg(tmp).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(crate::i18n::tr("Couldn't unpack the update."));
    }
    let new = tmp.join("Localwi.app");
    if !new.join("Contents").join("MacOS").join("localwi").is_file() {
        return Err(crate::i18n::tr("The download has no Localwi.app inside."));
    }
    // Clear the quarantine mark; the checksum was verified.
    let _ = Command::new("/usr/bin/xattr").args(["-dr", "com.apple.quarantine"]).arg(&new).output();
    let old = old_bundle().ok_or_else(|| crate::i18n::tr("Couldn't tell where Localwi is installed."))?;
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(&bundle, &old).map_err(|e| crate::trf!("Couldn't move the running app aside: {e}", e))?;
    // Copied, not moved: the temp folder may be on another volume.
    let copied = Command::new("/usr/bin/ditto").arg(&new).arg(&bundle).status().map_err(|e| e.to_string());
    if !matches!(copied, Ok(s) if s.success()) {
        let _ = std::fs::remove_dir_all(&bundle);
        let _ = std::fs::rename(&old, &bundle);
        return Err(crate::i18n::tr("Couldn't put the new version in place."));
    }
    Ok(())
}

/// Start the new program with `--after-update <pid>`: it waits for this process to end, since
/// this one runs the services until it quits and their ports would look taken.
pub fn relaunch(u: &Shared) {
    // macOS: through LaunchServices, so the new app gets its own Dock icon.
    #[cfg(target_os = "macos")]
    if let Some(b) = crate::platform::app_bundle() {
        let _ = Command::new("/usr/bin/open").arg("-n").arg(&b).arg("--args").arg(AFTER_UPDATE).arg(std::process::id().to_string()).spawn();
        return;
    }
    if let Some(exe) = u.lock().ok().and_then(|g| g.exe.clone()) {
        let _ = Command::new(exe).arg(AFTER_UPDATE).arg(std::process::id().to_string()).spawn();
    }
}

/// Delete localwi.old.exe once the old version ends (Windows locks a running program's file),
/// trying up to `limit`.
pub fn wait_for_old_exe(limit: std::time::Duration) {
    if let Some(old) = std::env::current_exe().ok().map(|e| e.with_extension("old.exe")) {
        wait_to_remove(&old, limit);
    }
}

fn wait_to_remove(old: &std::path::Path, limit: std::time::Duration) {
    let start = std::time::Instant::now();
    while old.exists() && start.elapsed() < limit {
        if std::fs::remove_file(old).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Passed to the new version, followed by the old one's PID.
pub const AFTER_UPDATE: &str = "--after-update";

/// Up to `limit`; returns at once when it's already gone.
#[cfg(windows)]
pub fn wait_for_exit(pid: u32, limit: std::time::Duration) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    // SAFETY: the handle is checked, waited on and closed here.
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return;
        }
        WaitForSingleObject(h, limit.as_millis().min(u32::MAX as u128) as u32);
        CloseHandle(h);
    }
}
#[cfg(not(windows))]
pub fn wait_for_exit(pid: u32, limit: std::time::Duration) {
    let start = std::time::Instant::now();
    while crate::platform::pid_alive(pid) && start.elapsed() < limit {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changelog_shows_stable_releases_by_publication_date() {
        let json = r#"[
            {"tag_name":"v2-beta","prerelease":true,"html_url":"preview"},
            {"tag_name":"v1","published_at":"2026-01-01","html_url":"first"},
            {"tag_name":"v3","draft":true,"html_url":"draft"},
            {"tag_name":"v2","published_at":"2026-06-01","body":"New features","html_url":"second"}
        ]"#;
        let notes = parse_history(json).unwrap();
        assert_eq!(notes.iter().map(|r| (r.tag.as_str(), r.body.as_str())).collect::<Vec<_>>(), [("v2", "New features"), ("v1", "")]);
    }
    /// The wait ends when the old program ends and its file is gone. (A copy of PING.EXE stands in.)
    #[cfg(windows)]
    #[test]
    fn waits_for_the_old_version_to_end() {
        let dir = std::env::temp_dir().join(format!("localwi-oldexe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("localwi.old.exe");
        std::fs::copy(crate::services::system_exe("PING"), &old).unwrap();
        let mut child = Command::new(&old).args(["-n", "3", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let start = std::time::Instant::now();
        wait_to_remove(&old, std::time::Duration::from_secs(20));
        let waited = start.elapsed();
        assert!(child.try_wait().unwrap().is_some(), "returned only after the old program ended");
        assert!(!old.exists(), "and removed it");
        assert!(waited >= std::time::Duration::from_millis(1500), "it did wait ({waited:?})");
        // Nothing to wait for: returns at once.
        let start = std::time::Instant::now();
        wait_to_remove(&old, std::time::Duration::from_secs(20));
        assert!(start.elapsed() < std::time::Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn versions() {
        assert!(is_newer("v0.4.0", "0.3.0"));
        assert!(is_newer("0.3.1", "0.3.0"));
        assert!(!is_newer("v0.3.0", "0.3.0"));
        assert!(!is_newer("0.2.9", "0.3.0"));
        assert!(is_newer("1.0", "0.9.9"));
    }

    #[test]
    fn picks_the_macos_file_on_macos() {
        let a = |n: &str| Asset { name: n.into(), browser_download_url: format!("https://x/{n}") };
        let assets = vec![a("localwi-0.10.0-windows-arm64.zip"), a("localwi-0.10.0-macos-arm64.zip"), a("SHA256SUMS.txt")];
        let want = if cfg!(target_os = "macos") { "localwi-0.10.0-macos-arm64.zip" } else { "localwi-0.10.0-windows-arm64.zip" };
        assert_eq!(pick_asset(&assets, "arm64").unwrap().0, want);
    }

    #[cfg(windows)]
    #[test]
    fn picks_this_machines_file() {
        let a = |n: &str| Asset { name: n.into(), browser_download_url: format!("https://x/{n}") };
        let assets = vec![
            a("localwi-0.4.0-windows-x64-setup.exe"),
            a("localwi-0.4.0-windows-arm64-setup.exe"),
            a("localwi-0.4.0-windows-x64.zip"),
            a("localwi-0.4.0-windows-arm64.zip"),
            // 0.0.1 also shipped the bare program; the zip is still the one picked.
            a("localwi-0.4.0-windows-x64.exe"),
            a("SHA256SUMS.txt"),
        ];
        assert_eq!(pick_asset(&assets, "x64").unwrap().0, "localwi-0.4.0-windows-x64.zip");
        assert_eq!(pick_asset(&assets, "arm64").unwrap().0, "localwi-0.4.0-windows-arm64.zip");
        let x64_only = vec![a("localwi-0.4.0-windows-x64.zip"), a("localwi-0.4.0-windows-x64-setup.exe")];
        assert!(pick_asset(&x64_only, "arm64").is_none());
        let installer_only = vec![a("localwi-0.4.0-windows-x64-setup.exe")];
        assert!(pick_asset(&installer_only, "x64").is_none());
        let sums = "ab12  other.zip\n".to_string() + &"c".repeat(64) + "  localwi-0.4.0-windows-x64.zip\n";
        assert_eq!(listed_sum(&sums, "localwi-0.4.0-windows-x64.zip"), Some("c".repeat(64)));
        assert_eq!(listed_sum(&sums, "missing.exe"), None);
    }
}
