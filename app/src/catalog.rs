//! Supported services and their installable versions. Each service has a JSON list
//! (catalog/<service>.json, indexed by catalog.json), built in and synced from GitHub weekly
//! or on "Check for new versions", so new versions need no app release. The last synced copy
//! in usr\catalog works offline.
//! Windows: download with curl from the official site (OFFICIAL_SOURCES), unpack with tar
//! into <install>\bin\<service>\<folder>, then prepare first-run data.
//! macOS: most versions are Nix packages (`nix` attribute, pinned nixpkgs archive as `url`),
//! built with `nix build` and linked as the version folder (see platform::nix_build).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::services::{self, ServiceKind, ALL_SERVICES};

/// app/ in the repository.
const REMOTE_BASE: &str = "https://raw.githubusercontent.com/butialabs/localwi/main/app/";
const USER_AGENT: &str = "Localwi";
const SYNC_EVERY_DAYS: i64 = 7;
/// Retry delay after a failed weekly sync.
const RETRY_AFTER: Duration = Duration::from_secs(6 * 3600);

/// Same files as in the repository.
const BUILTIN: [(&str, &str); 9] = [
    ("nginx", include_str!("../catalog/nginx.json")),
    ("php", include_str!("../catalog/php.json")),
    ("mysql", include_str!("../catalog/mysql.json")),
    ("postgresql", include_str!("../catalog/postgresql.json")),
    ("mongodb", include_str!("../catalog/mongodb.json")),
    ("redis", include_str!("../catalog/redis.json")),
    ("memcached", include_str!("../catalog/memcached.json")),
    ("mailpit", include_str!("../catalog/mailpit.json")),
    ("rustfs", include_str!("../catalog/rustfs.json")),
];

/// windows-x64, windows-arm64 or macos-arm64.
pub fn platform() -> String {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        std::env::consts::OS
    };
    format!("{os}-{}", crate::updater::arch())
}

/// Fallback platforms: Windows on Arm runs x64 programs.
fn fallback(platform: &str) -> Option<&'static str> {
    match platform {
        "windows-arm64" => Some("windows-x64"),
        _ => None,
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Download {
    pub url: String,
    /// Folder under bin\<service>\ (defaults to the version's folder).
    #[serde(default)]
    pub folder: Option<String>,
    /// A nixpkgs attribute (php84): built with Nix from the revision whose archive is `url`.
    #[serde(default)]
    pub nix: Option<String>,
    /// PHP: Xdebug for this build. Windows: the official zip with php_xdebug.dll. macOS: a
    /// nixpkgs attribute (php84Extensions.xdebug) from the same pinned revision.
    #[serde(default)]
    pub xdebug: Option<String>,
    #[serde(default)]
    pub pecl: BTreeMap<String, String>,
}

pub const PECL_EXTENSIONS: [&str; 4] = ["apcu", "imagick", "mongodb", "redis"];

#[derive(Clone, Debug, Deserialize)]
struct Listed {
    name: String,
    version: String,
    #[serde(default)]
    downloads: HashMap<String, Download>,
    /// Folder for downloads that don't name their own.
    #[serde(default)]
    folder: Option<String>,
    /// Oldest Localwi version that can use it.
    #[serde(default)]
    min_app: Option<String>,
}

/// A version installable here, with the download picked for this platform.
#[derive(Clone, Debug)]
pub struct Package {
    pub service: String,
    pub name: String,
    pub version: String,
    pub folder: String,
    pub url: String,
    pub min_app: Option<String>,
    pub platform: String,
    /// Another platform's download this one can run (x64 on Windows on Arm).
    pub emulated: bool,
    /// Nix: `url` is the flake reference (github:NixOS/nixpkgs/<rev>#attr^out).
    pub nix: bool,
    pub xdebug: Option<String>,
    pub pecl: BTreeMap<String, String>,
}

impl Package {
    pub fn kind(&self) -> Option<ServiceKind> {
        ALL_SERVICES.iter().copied().find(|k| k.def().key == self.service)
    }

    /// Allowed by min_app.
    pub fn usable(&self) -> bool {
        self.min_app.as_deref().is_none_or(|m| !crate::updater::is_newer(m, crate::updater::CURRENT))
    }
}

impl Listed {
    /// Its own download, else one it can run; None when neither.
    fn resolve(self, service: &str, platform: &str) -> Option<Package> {
        let mut downloads = self.downloads;
        let (picked, emulated) = match downloads.remove(platform) {
            Some(d) => (Some((platform.to_string(), d)), false),
            None => (fallback(platform).and_then(|f| downloads.remove(f).map(|d| (f.to_string(), d))), true),
        };
        let (plat, d) = picked?;
        let folder = d.folder.or(self.folder).unwrap_or_else(|| format!("{service}-{}", self.version));
        // A Nix package needs a pinned nixpkgs and a plain attribute.
        let ext_source = |s: &str| match &d.nix {
            Some(_) => crate::platform::nix_ext_ref(&d.url, s),
            None => official_url(s).then(|| s.to_string()),
        };
        let xdebug = d.xdebug.as_deref().and_then(ext_source);
        let pecl = d.pecl.iter().filter(|(n, _)| PECL_EXTENSIONS.contains(&n.as_str())).filter_map(|(n, s)| ext_source(s).map(|s| (n.clone(), s))).collect();
        let (url, nix) = match &d.nix {
            Some(attr) => (crate::platform::nix_ref(&d.url, attr)?, true),
            None => (d.url, false),
        };
        Some(Package {
            service: service.to_string(),
            name: self.name,
            version: self.version,
            folder,
            url,
            min_app: self.min_app,
            platform: plat,
            emulated,
            nix,
            xdebug,
            pecl,
        })
    }
}

#[derive(Deserialize)]
struct ServiceFile {
    service: String,
    #[serde(default)]
    packages: Vec<Listed>,
}

#[derive(Deserialize)]
struct IndexFile {
    #[serde(default)]
    services: HashMap<String, String>,
}

/// None when the file doesn't parse or names another service.
fn parse_for(key: &str, text: &str, platform: &str) -> Option<Vec<Package>> {
    let f: ServiceFile = serde_json::from_str(text).ok()?;
    if f.service != key {
        return None;
    }
    Some(f.packages.into_iter().filter_map(|l| l.resolve(key, platform)).collect())
}

fn parse_service(key: &str, text: &str) -> Option<Vec<Package>> {
    parse_for(key, text, &platform())
}

pub fn builtin() -> Vec<Package> {
    BUILTIN.iter().flat_map(|(k, t)| parse_service(k, t).unwrap_or_default()).collect()
}

fn cache_dir() -> PathBuf {
    crate::settings::app_data_dir().join("catalog")
}

/// curl from System32. Fetches https only (and file:// lists in tests); redirects must stay https.
fn curl() -> Command {
    let mut c = services::system_cmd("curl");
    c.args(["--proto", "=https,file", "--proto-redir", "=https"]);
    services::hide_window(&mut c);
    c
}

/// Allowed download sources, all https. The last three are community builds for systems the
/// project doesn't publish for (Redis and Memcached on Windows, PHP on macOS). CI checks
/// app/catalog against this list.
pub const OFFICIAL_SOURCES: &[&str] = &[
    "nginx.org",
    "windows.php.net",
    "downloads.php.net/~windows/pecl/releases/xdebug",
    "downloads.php.net/~windows/pecl/releases/apcu",
    "downloads.php.net/~windows/pecl/releases/imagick",
    "downloads.php.net/~windows/pecl/releases/mongodb",
    "downloads.php.net/~windows/pecl/releases/redis",
    "cdn.mysql.com",
    "archive.mariadb.org",
    "get.enterprisedb.com",
    "fastdl.mongodb.org",
    "github.com/axllent/mailpit",
    "github.com/rustfs/rustfs",
    "github.com/redis-windows/redis-windows",
    "github.com/tporadowski/redis",
    "github.com/jefyt/memcached-windows",
    "dl.static-php.dev",
    // Nix (macOS): pinned revisions only, see platform::nixpkgs_rev.
    "github.com/nixos/nixpkgs",
];

pub fn official_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let rest = rest.to_ascii_lowercase();
    OFFICIAL_SOURCES.iter().any(|s| rest.starts_with(&format!("{s}/")))
}

/// GET keeping the HTTP status (a 404 is an answer): Ok((status, body)). Err only when nothing
/// came back.
pub fn fetch_status(url: &str) -> Result<(u16, String), String> {
    let out = curl()
        // -g: brackets in the URL (wordpress.org's request[slug]) are literal.
        .args(["-s", "-g", "-L", "--max-time", "25", "-A", USER_AGENT, "-w", "\n%{http_code}", url])
        .output()
        .map_err(|e| e.to_string())?;
    status_and_body(url, &out.stdout)
}

/// With an Accept header (npm registry's short metadata).
pub fn fetch_status_accept(url: &str, accept: &str) -> Result<(u16, String), String> {
    let out = curl()
        .args(["-s", "-g", "-L", "--max-time", "25", "-A", USER_AGENT, "-H", &format!("Accept: {accept}"), "-w", "\n%{http_code}", url])
        .output()
        .map_err(|e| e.to_string())?;
    status_and_body(url, &out.stdout)
}

/// Body sent on stdin, so its size doesn't matter. Ok((status, body)).
pub fn post_json(url: &str, body: &str) -> Result<(u16, String), String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut c = curl();
    c.args(["-s", "-L", "--max-time", "60", "-A", USER_AGENT, "-X", "POST", "-H", "Content-Type: application/json", "--data-binary", "@-"])
        .args(["-w", "\n%{http_code}", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    if let Some(mut i) = child.stdin.take() {
        let _ = i.write_all(body.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    status_and_body(url, &out.stdout)
}

fn status_and_body(url: &str, stdout: &[u8]) -> Result<(u16, String), String> {
    let text = String::from_utf8_lossy(stdout).to_string();
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", text.as_str()));
    match code.trim().parse::<u16>() {
        Ok(c) if c > 0 => Ok((c, body.to_string())),
        _ => Err(crate::trf!("No answer from {url}", url)),
    }
}

pub fn fetch_text(url: &str) -> Result<String, String> {
    let out = curl().args(["-s", "-L", "-f", "--max-time", "20", "-A", USER_AGENT, url]).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(crate::trf!("{url} didn't answer (curl exit {code})", url, code = out.status.code().unwrap_or(-1)))
    }
}

/// The caller polls the file size for progress.
pub fn download(url: &str, to: &Path) -> Result<(), String> {
    let out = curl().args(["-s", "-S", "-L", "-f", "--retry", "2", "-A", USER_AGENT, "-o"]).arg(to).arg(url).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(crate::trf!("Download failed: {e}", e = String::from_utf8_lossy(&out.stderr).trim()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    BuiltIn,
    Saved,
    GitHub,
}

pub struct Catalog {
    pub packages: Vec<Package>,
    pub source: Source,
    /// Last successful sync.
    pub synced: Option<chrono::DateTime<chrono::Local>>,
    pub last_try: Option<Instant>,
    pub syncing: bool,
    pub error: Option<String>,
    /// Set to request a sync now.
    wake: bool,
}

pub type Shared = Arc<Mutex<Catalog>>;

fn sort(v: &mut [Package]) {
    let order = |s: &str| ALL_SERVICES.iter().position(|k| k.def().key == s).unwrap_or(99);
    v.sort_by(|a, b| order(&a.service).cmp(&order(&b.service)).then(a.name.cmp(&b.name)).then(version_cmp(&b.version, &a.version)));
}

/// Built in, with each service's saved copy over it.
fn initial() -> (Vec<Package>, Source) {
    let mut out = Vec::new();
    let mut saved_any = false;
    for (key, text) in BUILTIN {
        let saved = fs::read_to_string(cache_dir().join(format!("{key}.json"))).ok().and_then(|t| parse_service(key, &t));
        match saved {
            Some(v) => {
                saved_any = true;
                out.extend(v);
            }
            None => out.extend(parse_service(key, text).unwrap_or_default()),
        }
    }
    sort(&mut out);
    (out, if saved_any { Source::Saved } else { Source::BuiltIn })
}

fn synced_file() -> PathBuf {
    cache_dir().join("last-sync.txt")
}

fn saved_sync_time() -> Option<chrono::DateTime<chrono::Local>> {
    let text = fs::read_to_string(synced_file()).ok()?;
    chrono::DateTime::parse_from_rfc3339(text.trim()).ok().map(|t| t.with_timezone(&chrono::Local))
}

/// Never synced, or the last sync is a week old.
fn weekly_due(last: Option<chrono::DateTime<chrono::Local>>, now: chrono::DateTime<chrono::Local>) -> bool {
    last.is_none_or(|t| now.signed_duration_since(t) >= chrono::Duration::days(SYNC_EVERY_DAYS))
}

/// Built in only, no sync (screenshot mode).
pub fn fixed() -> Shared {
    let mut v = builtin();
    sort(&mut v);
    Arc::new(Mutex::new(Catalog { packages: v, source: Source::BuiltIn, synced: None, last_try: None, syncing: false, error: None, wake: false }))
}

/// The repository, or LOCALWI_CATALOG_BASE (a mirror or a file:/// folder for tests), ending in "/".
fn remote_base() -> String {
    std::env::var("LOCALWI_CATALOG_BASE").ok().filter(|b| !b.is_empty()).unwrap_or_else(|| REMOTE_BASE.to_string())
}

/// A missing or broken file keeps the old list; a valid one replaces it, so versions can be withdrawn.
fn sync_once(current: &[Package]) -> Result<Vec<Package>, String> {
    let base = remote_base();
    // A changing query bypasses GitHub's cache.
    let bust = if base.starts_with("http") { format!("?t={}", chrono::Local::now().timestamp()) } else { String::new() };
    let index = fetch_text(&format!("{base}catalog.json{bust}"))?;
    let paths = serde_json::from_str::<IndexFile>(&index).map(|i| i.services).unwrap_or_default();
    let mut out = Vec::new();
    let mut fetched = 0;
    for (key, _) in BUILTIN {
        let path = paths.get(key).cloned().unwrap_or_else(|| format!("catalog/{key}.json"));
        let remote = fetch_text(&format!("{base}{path}{bust}")).ok().and_then(|t| parse_service(key, &t).map(|v| (t, v)));
        match remote {
            Some((text, v)) => {
                fetched += 1;
                let _ = fs::create_dir_all(cache_dir());
                let _ = fs::write(cache_dir().join(format!("{key}.json")), text);
                out.extend(v);
            }
            None => out.extend(current.iter().filter(|p| p.service == key).cloned()),
        }
    }
    if fetched == 0 {
        return Err(crate::i18n::tr("GitHub had none of the version lists."));
    }
    sort(&mut out);
    Ok(out)
}

/// Returns the shared lists, usable at once.
pub fn start(ctx: eframe::egui::Context) -> Shared {
    let (packages, source) = initial();
    let synced = saved_sync_time();
    let shared: Shared = Arc::new(Mutex::new(Catalog { packages, source, synced, last_try: None, syncing: false, error: None, wake: false }));
    let s = shared.clone();
    std::thread::spawn(move || loop {
        let due =
            s.lock().map(|g| g.wake || (weekly_due(g.synced, chrono::Local::now()) && g.last_try.is_none_or(|t| t.elapsed() >= RETRY_AFTER))).unwrap_or(false);
        if due {
            let current = match s.lock() {
                Ok(mut g) => {
                    g.wake = false;
                    g.syncing = true;
                    g.last_try = Some(Instant::now());
                    g.packages.clone()
                }
                Err(_) => return,
            };
            ctx.request_repaint();
            let r = sync_once(&current);
            if let Ok(mut g) = s.lock() {
                g.syncing = false;
                match r {
                    Ok(v) => {
                        g.packages = v;
                        g.source = Source::GitHub;
                        let now = chrono::Local::now();
                        g.synced = Some(now);
                        g.error = None;
                        let _ = fs::create_dir_all(cache_dir());
                        let _ = fs::write(synced_file(), now.to_rfc3339());
                    }
                    Err(e) => g.error = Some(e),
                }
            }
            ctx.request_repaint();
        }
        // Wakes often enough to answer "Check for new versions" quickly.
        std::thread::sleep(Duration::from_millis(500));
    });
    shared
}

pub fn request_sync(c: &Shared) {
    if let Ok(mut g) = c.lock() {
        if !g.syncing {
            g.wake = true;
        }
    }
}

fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let k = |s: &str| s.split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).map(|x| x.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    k(a).cmp(&k(b))
}

// ---------------------------------------------------------------- installing

#[derive(Clone, Debug, PartialEq)]
pub enum InstallState {
    Downloading {
        file: PathBuf,
        total: Option<u64>,
    },
    /// Nix is fetching the package from cache.nixos.org.
    Building,
    Unpacking,
    Preparing,
    Done(String),
    Failed(String),
}

pub type Installs = Arc<Mutex<HashMap<String, InstallState>>>;

fn set(i: &Installs, url: &str, st: InstallState) {
    if let Ok(mut g) = i.lock() {
        g.insert(url.to_string(), st);
    }
}

fn content_length(url: &str) -> Option<u64> {
    let out = curl().args(["-s", "-I", "-L", "--max-time", "15", "-A", USER_AGENT, url]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
    text.lines().filter_map(|l| l.strip_prefix("content-length:")).filter_map(|v| v.trim().parse::<u64>().ok()).rfind(|n| *n > 0)
}

/// `data_dir`: where databases keep their data.
pub fn install(pkg: Package, root: PathBuf, data_dir: PathBuf, protect_databases: bool, installs: Installs, ctx: eframe::egui::Context) {
    std::thread::spawn(move || {
        let progress = |st: InstallState| {
            set(&installs, &pkg.url, st);
            ctx.request_repaint();
        };
        let r = install_blocking(&pkg, &root, &data_dir, protect_databases, &progress);
        set(
            &installs,
            &pkg.url,
            match r {
                Ok(m) => InstallState::Done(m),
                Err(e) => InstallState::Failed(e),
            },
        );
        ctx.request_repaint();
    });
}

/// On this thread; `progress` gets each step. Ok(what was done).
pub fn install_blocking(pkg: &Package, root: &Path, data_dir: &Path, protect_databases: bool, progress: &dyn Fn(InstallState)) -> Result<String, String> {
    (|| -> Result<String, String> {
        let kind = pkg.kind().ok_or(format!("Unknown service \"{}\"", pkg.service))?;
        let base = root.join("bin").join(kind.def().key);
        let dest = base.join(&pkg.folder);
        if dest.exists() {
            return Err(crate::trf!("{name} {version} is already installed.", name = pkg.name, version = pkg.version));
        }
        if pkg.nix {
            if crate::platform::nix_exe().is_none() {
                return Err(crate::i18n::tr("Nix isn't installed. Install it once (see this page), then try again."));
            }
            fs::create_dir_all(&base).map_err(|e| e.to_string())?;
            progress(InstallState::Building);
            let log = crate::settings::app_data_dir().join("logs").join(format!("nix-{}.log", pkg.folder));
            if let Some(p) = log.parent() {
                let _ = fs::create_dir_all(p);
            }
            crate::platform::nix_build(&pkg.url, &dest, &log).map_err(|e| crate::trf!("Nix couldn't install it: {e}", e))?;
            progress(InstallState::Preparing);
            let note = prepare(kind, &dest, pkg, data_dir, protect_databases);
            return Ok(format!(
                "{}{note}",
                crate::trf!("{name} {version} installed from Nix in {folder}.", name = pkg.name, version = pkg.version, folder = dest.display())
            ));
        }
        if !official_url(&pkg.url) {
            return Err(crate::trf!("{url} isn't one of the projects' official download sites, so it wasn't installed.", url = pkg.url));
        }
        fs::create_dir_all(&base).map_err(|e| e.to_string())?;
        let ext = if pkg.url.ends_with(".tar.gz") {
            "tar.gz"
        } else if pkg.url.ends_with(".tgz") {
            "tgz"
        } else {
            "zip"
        };
        let tmp = std::env::temp_dir().join(format!("localwi-{}-{}.{ext}", pkg.service, pkg.version));
        let total = content_length(&pkg.url);
        progress(InstallState::Downloading { file: tmp.clone(), total });
        download(&pkg.url, &tmp)?;

        progress(InstallState::Unpacking);
        let staging = base.join(format!(".localwi-unpack-{}", pkg.folder));
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
        let mut tar = crate::services::system_cmd("tar");
        tar.arg("-xf").arg(&tmp).arg("-C").arg(&staging);
        services::hide_window(&mut tar);
        let out = tar.output().map_err(|e| e.to_string())?;
        let _ = fs::remove_file(&tmp);
        if !out.status.success() {
            let _ = fs::remove_dir_all(&staging);
            return Err(crate::trf!("Couldn't unpack: {e}", e = String::from_utf8_lossy(&out.stderr).trim()));
        }
        // A single top folder in the zip becomes the version folder; otherwise the staging folder does.
        let entries: Vec<PathBuf> = fs::read_dir(&staging).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
        let src = if entries.len() == 1 && entries[0].is_dir() { entries[0].clone() } else { staging.clone() };
        fs::rename(&src, &dest).map_err(|e| crate::trf!("Couldn't move it into place: {e}", e))?;
        let _ = fs::remove_dir_all(&staging);
        // macOS: set the executable bit, and ad-hoc sign what isn't signed.
        #[cfg(unix)]
        crate::platform::make_runnable(&dest);

        progress(InstallState::Preparing);
        let note = prepare(kind, &dest, pkg, data_dir, protect_databases);
        Ok(format!("{}{note}", crate::trf!("{name} {version} installed in {folder}.", name = pkg.name, version = pkg.version, folder = dest.display())))
    })()
}

// ---------------------------------------------------------------- Xdebug

fn php_build(folder: &str) -> Option<String> {
    let lower = folder.to_lowercase();
    let (version, build) = lower.strip_prefix("php-")?.split_once('-')?;
    let mut nums = version.split('.');
    let (major, minor) = (nums.next()?, nums.next()?);
    build.contains("win32").then(|| format!("{major}.{minor}-{build}"))
}

fn php_ext_source(list: &[Package], folder: &str, source: impl Fn(&Package) -> Option<String>) -> Option<(String, bool)> {
    let php = || list.iter().filter(|p| p.service == ServiceKind::Php.def().key);
    if let Some(p) = php().find(|p| p.folder == folder) {
        return source(p).map(|s| (s, p.nix));
    }
    let build = php_build(folder)?;
    php().filter(|p| !p.nix && php_build(&p.folder).as_deref() == Some(build.as_str())).find_map(|p| source(p).map(|s| (s, false)))
}

/// Where Xdebug for an installed PHP version folder comes from: (source, is a Nix reference).
pub fn xdebug_source(c: &Shared, folder: &str) -> Option<(String, bool)> {
    php_ext_source(&c.lock().ok()?.packages, folder, |p| p.xdebug.clone())
}

/// Xdebug into the version's folder (see services::xdebug_install_dir); php.ini is left alone,
/// only the Xdebug php-cgi loads it.
pub fn install_xdebug_blocking(settings: &crate::settings::Settings, folder: &str, source: &str, nix: bool) -> Result<String, String> {
    let short = services::short_version(folder);
    let dir = services::xdebug_install_dir(settings, folder).ok_or_else(|| crate::trf!("PHP {short} isn't installed.", short))?;
    fetch_php_ext(folder, "xdebug", source, nix, &dir, |staging| copy_ext_dll(staging, "xdebug", &dir).map(drop))?;
    services::xdebug_path(settings, folder).ok_or_else(|| crate::trf!("Xdebug for PHP {short} wasn't found after installing.", short))?;
    Ok(crate::trf!("Xdebug installed for PHP {short}.", short))
}

fn fetch_php_ext(folder: &str, name: &str, source: &str, nix: bool, nix_link: &Path, place: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
    if nix {
        if crate::platform::nix_exe().is_none() {
            return Err(crate::i18n::tr("Nix isn't installed. Install it once (see this page), then try again."));
        }
        if let Some(p) = nix_link.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let _ = fs::remove_file(nix_link);
        let log = crate::settings::app_data_dir().join("logs").join(format!("nix-{name}-{folder}.log"));
        if let Some(p) = log.parent() {
            let _ = fs::create_dir_all(p);
        }
        return crate::platform::nix_build(source, nix_link, &log).map_err(|e| crate::trf!("Nix couldn't install it: {e}", e));
    }
    if !official_url(source) {
        return Err(crate::trf!("{url} isn't one of the projects' official download sites, so it wasn't installed.", url = source));
    }
    let tmp = std::env::temp_dir().join(format!("localwi-{name}-{folder}.zip"));
    download(source, &tmp)?;
    let staging = std::env::temp_dir().join(format!("localwi-{name}-{folder}"));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let mut tar = services::system_cmd("tar");
    tar.arg("-xf").arg(&tmp).arg("-C").arg(&staging);
    services::hide_window(&mut tar);
    let out = tar.output().map_err(|e| e.to_string());
    let _ = fs::remove_file(&tmp);
    let result = (|| {
        let out = out?;
        if !out.status.success() {
            return Err(crate::trf!("Couldn't unpack: {e}", e = String::from_utf8_lossy(&out.stderr).trim()));
        }
        place(&staging)
    })();
    let _ = fs::remove_dir_all(&staging);
    result
}

/// php_<name>.dll from an unpacked download into `ext`.
fn copy_ext_dll(staging: &Path, name: &str, ext: &Path) -> Result<PathBuf, String> {
    let file = format!("php_{name}.dll");
    let dll = services::find_exe(staging, &file, 2).ok_or_else(|| crate::trf!("The download has no {file}.", file))?;
    fs::create_dir_all(ext).map_err(|e| e.to_string())?;
    fs::copy(&dll, ext.join(&file)).map_err(|e| crate::trf!("Couldn't copy {file} (stop PHP and try again): {e}", file, e))?;
    Ok(dll)
}

// ---------------------------------------------------------------- PECL extensions

pub fn pecl_source(c: &Shared, folder: &str, name: &str) -> Option<(String, bool)> {
    static BUILTIN_PHP: std::sync::OnceLock<Vec<Package>> = std::sync::OnceLock::new();
    let find = |list: &[Package]| php_ext_source(list, folder, |p| p.pecl.get(name).cloned());
    let synced = c.lock().ok().and_then(|g| find(&g.packages));
    synced.or_else(|| find(BUILTIN_PHP.get_or_init(|| BUILTIN.iter().find(|(k, _)| *k == "php").and_then(|(k, t)| parse_service(k, t)).unwrap_or_default())))
}

pub fn install_pecl_blocking(settings: &crate::settings::Settings, folder: &str, name: &str, source: &str, nix: bool) -> Result<String, String> {
    let short = services::short_version(folder);
    if !PECL_EXTENSIONS.contains(&name) {
        return Err(crate::trf!("{name} isn't an extension Localwi can download.", name));
    }
    let dir = services::pecl_install_dir(settings, folder, name).ok_or_else(|| crate::trf!("PHP {short} isn't installed.", short))?;
    fetch_php_ext(folder, name, source, nix, &dir, |staging| {
        let dll = copy_ext_dll(staging, name, &dir)?;
        // Libraries it needs (ImageMagick's CORE_RL_*, IM_MOD_RL_*... for imagick) go next to
        let exe_dir = dir.parent().ok_or("no PHP folder")?;
        let libs = dll.parent().ok_or("no folder")?;
        for e in fs::read_dir(libs).map_err(|e| e.to_string())?.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.to_ascii_lowercase().ends_with(".dll") && !n.eq_ignore_ascii_case(&format!("php_{name}.dll")) {
                fs::copy(e.path(), exe_dir.join(&n)).map_err(|e| crate::trf!("Couldn't copy {file} (stop PHP and try again): {e}", file = n, e))?;
            }
        }
        Ok(())
    })?;
    services::pecl_path(settings, folder, name).ok_or_else(|| crate::trf!("{name} for PHP {short} wasn't found after installing.", name, short))?;
    services::set_php_extension(settings, folder, name, true)?;
    Ok(crate::trf!("{name} installed and turned on for PHP {short}.", name, short))
}

// ---------------------------------------------------------------- removing

/// Files that mark a server's data folder: MySQL/MariaDB, PostgreSQL, MongoDB, RustFS.
const DATA_MARKS: [&str; 4] = ["ibdata1", "PG_VERSION", "WiredTiger", ".rustfs.sys"];
/// Config files a version keeps in its own folder on Windows (see services::own_conf_dir).
const CONFIG_FILES: [&str; 5] = ["php.ini", "my.ini", "redis.conf", "postgresql.conf", "mongod.conf"];
/// Temporary name under bin\<service>\ during removal.
const REMOVING: &str = ".localwi-remove-";

fn is_data_dir(dir: &Path) -> bool {
    DATA_MARKS.iter().any(|m| dir.join(m).exists())
}

/// Redis on Windows saves next to its program: dump.rdb, appendonly.aof, appendonlydir.
fn is_data_name(lower: &str) -> bool {
    lower.ends_with(".rdb") || lower.ends_with(".aof") || lower == "appendonlydir"
}

/// The person's files in a version folder (data folders, Redis data, config files), up to `depth` deep.
fn keepsakes(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_lowercase();
        // Links are never followed: their targets aren't in the version folder.
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_symlink() {
            continue;
        }
        if is_data_name(&name) || (kind.is_dir() && is_data_dir(&p)) || (kind.is_file() && CONFIG_FILES.contains(&name.as_str())) {
            out.push(p);
        } else if kind.is_dir() && depth > 0 {
            keepsakes(&p, depth - 1, out);
        }
    }
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        fs::create_dir_all(to)?;
        for e in fs::read_dir(from)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(from, to).map(|_| ())
    }
}

/// A running program in the folder (up to `depth` deep). Windows allows renaming the folder
/// while it runs but fails halfway through deleting it, so check first: a running program's
/// file can't be opened for writing (sharing violation). Nothing is written.
fn running_program(dir: &Path, depth: u32) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    const SHARING_VIOLATION: i32 = 32;
    for e in fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() && depth > 0 {
            if let Some(found) = running_program(&p, depth - 1) {
                return Some(found);
            }
        } else if kind.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) {
            if let Err(err) = fs::OpenOptions::new().write(true).open(&p) {
                if err.raw_os_error() == Some(SHARING_VIOLATION) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// `inner` is `outer` or inside it, as the system resolves them.
fn is_inside(inner: &Path, outer: &Path) -> bool {
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    inner.starts_with(outer) || real(inner).starts_with(real(outer))
}

/// Move the person's files out of `trash` into <data>\kept\<folder>, then delete the rest.
/// Ok(Some(kept)) when something was kept. Err((message, true)): nothing deleted, moved files restored.
fn rescue_and_delete(trash: &Path, folder: &str, data_dir: &Path) -> Result<Option<PathBuf>, (String, bool)> {
    let mut found = Vec::new();
    keepsakes(trash, 3, &mut found);
    let mut kept = None;
    if !found.is_empty() {
        let base = data_dir.join("kept");
        let dir = (1..)
            .map(|n| if n == 1 { base.join(folder) } else { base.join(format!("{folder}-{n}")) })
            .find(|d| !d.exists())
            .unwrap_or_else(|| base.join(folder));
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        let r = (|| -> Result<(), String> {
            for from in &found {
                let to = dir.join(from.strip_prefix(trash).map_err(|e| e.to_string())?);
                if let Some(p) = to.parent() {
                    fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
                }
                if fs::rename(from, &to).is_ok() {
                    moved.push((from.clone(), to));
                } else {
                    // Another disk: copied; the original goes with the rest once all is safe.
                    copy_tree(from, &to).map_err(|e| format!("{}: {e}", from.display()))?;
                }
            }
            Ok(())
        })();
        if let Err(e) = r {
            for (from, to) in moved.iter().rev() {
                let _ = fs::rename(to, from);
            }
            return Err((crate::trf!("its data and settings couldn't be moved to {folder} ({e})", folder = dir.display(), e), true));
        }
        kept = Some(dir);
    }
    fs::remove_dir_all(trash)
        .map_err(|e| (crate::trf!("some of its files couldn't be deleted ({e}); what is left is in {folder}", e, folder = trash.display()), false))?;
    Ok(kept)
}

/// Remove bin\<service>\<folder>. Data and config inside it (Redis' dump.rdb, a `data` folder,
/// php.ini, my.ini) move to <data>\kept\<folder> first; if that fails, nothing changes. The data
/// folder is never touched. The caller stops the service first. Ok(what was done).
pub fn remove_blocking(kind: ServiceKind, root: &Path, data_dir: &Path, folder: &str) -> Result<String, String> {
    if folder.is_empty() || folder.starts_with('.') || folder.contains(['/', '\\']) || folder.contains("..") {
        return Err(crate::trf!("\"{folder}\" isn't a version folder.", folder));
    }
    let base = root.join("bin").join(kind.def().key);
    let dest = base.join(folder);
    let meta = fs::symlink_metadata(&dest).map_err(|_| crate::trf!("{folder} isn't installed.", folder))?;
    // macOS: the folder is a link to a Nix package. Only the link goes; Nix's garbage collector
    // deletes the package.
    if meta.file_type().is_symlink() {
        fs::remove_file(&dest).or_else(|_| fs::remove_dir(&dest)).map_err(|e| crate::trf!("Couldn't remove {folder}: {e}", folder, e))?;
        return Ok(crate::trf!("{folder} was removed.", folder));
    }
    if !meta.is_dir() {
        return Err(crate::trf!("{folder} isn't installed.", folder));
    }
    if is_inside(data_dir, &dest) {
        return Err(crate::trf!(
            "{folder} wasn't removed: the data folder {data} is inside it. Choose another data folder in Preferences first.",
            folder,
            data = data_dir.display()
        ));
    }
    if is_data_dir(&dest) {
        return Err(crate::trf!("{folder} wasn't removed: the folder itself holds a database's data.", folder));
    }
    // Finish a removal cut short earlier, keeping the person's files.
    if let Ok(rd) = fs::read_dir(&base) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(old) = name.strip_prefix(REMOVING) {
                let _ = rescue_and_delete(&e.path(), old, data_dir);
            }
        }
    }
    // Rename first: it fails while a program inside still runs, before anything is lost. Waits
    // briefly for just-stopped programs.
    let trash = base.join(format!("{REMOVING}{folder}"));
    let mut tries = 0;
    loop {
        let r = match running_program(&dest, 3) {
            Some(p) => Err(crate::trf!("{program} is running", program = p.display())),
            None => fs::rename(&dest, &trash).map_err(|e| e.to_string()),
        };
        match r {
            Ok(()) => break,
            Err(e) if tries >= 20 => {
                return Err(crate::trf!("{folder} wasn't removed: its files are in use ({e}). Stop what runs from it and try again.", folder, e));
            }
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    match rescue_and_delete(&trash, folder, data_dir) {
        Ok(Some(kept)) => Ok(crate::trf!("{folder} was removed. Its data and settings files were kept in {kept}.", folder, kept = kept.display())),
        Ok(None) => Ok(crate::trf!("{folder} was removed.", folder)),
        Err((e, true)) => {
            let back = fs::rename(&trash, &dest).is_ok();
            Err(crate::trf!("{folder} wasn't removed: {e}.", folder, e) + &if back { String::new() } else { format!(" {}", trash.display()) })
        }
        Err((e, false)) => Err(crate::trf!("{folder} was removed, but {e}.", folder, e)),
    }
}

fn run_quiet(exe: &Path, args: &[String]) -> Result<(), String> {
    let mut c = Command::new(exe);
    c.args(args);
    if let Some(d) = exe.parent() {
        c.current_dir(d);
    }
    services::hide_window(&mut c);
    let out = c.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        // Some tools (mariadb-install-db) print errors on stdout.
        let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let line = error_line(&text);
        Err(if line.is_empty() { format!("{} ended with {}", exe.display(), out.status) } else { line })
    }
}

/// The last line naming an error, else the last line (mariadb-install-db ends with advice
/// paragraphs and a link).
fn error_line(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.iter().rfind(|l| l.to_lowercase().contains("error")).or(lines.last()).map(|l| l.to_string()).unwrap_or_default()
}

/// A temp file with one line for a database tool (init statement or password), deleted on drop.
struct TempSecret(PathBuf);
impl TempSecret {
    fn new(name: &str, text: &str) -> Result<TempSecret, String> {
        let p = std::env::temp_dir().join(format!("localwi-{name}-{}.txt", std::process::id()));
        fs::write(&p, text).map_err(|e| e.to_string())?;
        Ok(TempSecret(p))
    }
}
impl Drop for TempSecret {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Save the password a data folder was created with.
fn kept_password(dir: &Path, pw: &Option<String>, who: &str) -> String {
    match pw {
        Some(p) => match crate::settings::save_db_password(dir, p) {
            Ok(()) => crate::trf!(" User {who} has a password; it's shown on this service's page.", who),
            Err(e) => crate::trf!(" User {who} has a password, but it couldn't be saved ({e}): {p}", who, e, p),
        },
        None => crate::trf!(" User {who} has no password.", who),
    }
}

/// macOS: mariadb-install-db is a script; give it the server's folder and have root use a
/// password as on Windows. It has no --password, so with `pw` the server runs once in bootstrap
/// mode (no network) to set it. It splits an unquoted --basedir at spaces, and the version folder
/// is under "Application Support", so it gets the /nix/store/... target instead.
fn mariadb_init_unix(tool: &Path, dest: &Path, dir: &Path, pw: &Option<String>) -> Result<String, String> {
    let base = fs::canonicalize(dest).unwrap_or_else(|_| dest.to_path_buf());
    let args = vec![format!("--datadir={}", dir.display()), format!("--basedir={}", base.display()), "--auth-root-authentication-method=normal".to_string()];
    run_quiet(tool, &args)?;
    if let Some(p) = pw {
        let server = services::find_exe(dest, "mariadbd", 3).or_else(|| services::find_exe(dest, "mysqld", 3)).ok_or("mariadbd isn't in its folder")?;
        // SQL string literal: backslashes and quotes escaped.
        let q = p.replace('\\', "\\\\").replace('\'', "\\'");
        let sql = ["localhost", "127.0.0.1", "::1"]
            .iter()
            .fold("FLUSH PRIVILEGES;\n".to_string(), |acc, host| acc + &format!("ALTER USER IF EXISTS 'root'@'{host}' IDENTIFIED BY '{q}';\n"));
        let mut c = Command::new(&server);
        c.args(["--no-defaults", "--bootstrap", "--skip-networking"])
            .arg(format!("--basedir={}", base.display()))
            .arg(format!("--datadir={}", dir.display()))
            // Temp folder: socket paths are limited to about 100 characters.
            .arg(format!("--socket={}", std::env::temp_dir().join("localwi-mysql-bootstrap.sock").display()));
        c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let mut child = c.spawn().map_err(|e| format!("mariadbd: {e}"))?;
        if let Some(mut i) = child.stdin.take() {
            use std::io::Write;
            i.write_all(sql.as_bytes()).map_err(|e| e.to_string())?;
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            let text = String::from_utf8_lossy(&out.stderr);
            let last = text.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("").to_string();
            return Err(crate::trf!("the root password couldn't be set: {last}", last));
        }
    }
    Ok(format!("{}{}", crate::trf!(" Data folder created in {folder}.", folder = dir.display()), kept_password(dir, pw, "root")))
}

/// First-run setup: php.ini, database data folders. `protect`: the superuser gets a generated password.
fn prepare(kind: ServiceKind, dest: &Path, pkg: &Package, data_dir: &Path, protect: bool) -> String {
    if kind == ServiceKind::Php {
        // php.ini next to php-cgi.exe, with the usual extensions on.
        let dir = services::find_exe(dest, ServiceKind::Php.def().exe, 3).and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_else(|| dest.to_path_buf());
        return match services::ensure_php_ini(&dir) {
            Ok(Some(n)) => format!(" {n}"),
            Ok(None) => String::new(),
            Err(e) => crate::trf!(" PHP: {e}.", e),
        };
    }
    match init_data(kind, dest, &pkg.folder, &pkg.version, data_dir, protect) {
        Ok(note) => note,
        Err(e) => crate::trf!(" Couldn't create its data folder: {e}. Localwi tries again when you start it.", e),
    }
}

/// Create a MySQL/MariaDB or PostgreSQL data folder if missing, at install and at start.
/// `folder`: version folder name (mariadb-11.8.9-winx64); `version`: 11.8.9. Ok(note).
pub fn init_data(kind: ServiceKind, dest: &Path, folder: &str, version: &str, data_dir: &Path, protect: bool) -> Result<String, String> {
    // The tools create the data folder but not its parents.
    fs::create_dir_all(data_dir).map_err(|e| format!("couldn't create {}: {e}", data_dir.display()))?;
    let pw = protect.then(crate::settings::new_password);
    let r = match kind {
        ServiceKind::MySql => {
            let lower = folder.to_lowercase();
            let nums: Vec<&str> = version.split('.').collect();
            if lower.starts_with("mariadb") {
                let dir = data_dir.join(format!("mariadb-{}.{}", nums[0], nums.get(1).unwrap_or(&"0")));
                if dir.exists() {
                    return Ok(crate::trf!(" Its data folder {folder} already exists and was kept.", folder = dir.display()));
                }
                match services::find_exe(dest, crate::platform::exe!("mariadb-install-db"), 3) {
                    Some(tool) => {
                        if !cfg!(windows) {
                            return mariadb_init_unix(&tool, dest, &dir, &pw);
                        }
                        let mut args = vec![format!("--datadir={}", dir.display())];
                        if let Some(p) = &pw {
                            args.push(format!("--password={p}"));
                        }
                        run_quiet(&tool, &args).map(|()| {
                            format!("{}{}", crate::trf!(" Data folder created in {folder}.", folder = dir.display()), kept_password(&dir, &pw, "root"))
                        })
                    }
                    None => Err(format!("{} isn't in its folder", crate::platform::exe!("mariadb-install-db"))),
                }
            } else {
                let dir = data_dir.join(format!("mysql-{}", nums[0]));
                if dir.exists() {
                    return Ok(crate::trf!(" Its data folder {folder} already exists and was kept.", folder = dir.display()));
                }
                match services::find_exe(dest, crate::platform::exe!("mysqld"), 3) {
                    Some(tool) => {
                        let mut args = vec!["--initialize-insecure".to_string(), format!("--datadir={}", dir.display())];
                        // MySQL runs --init-file's statements while creating the data folder.
                        let init = match &pw {
                            Some(p) => match TempSecret::new("mysql-init", &format!("ALTER USER 'root'@'localhost' IDENTIFIED BY '{p}';\n")) {
                                Ok(t) => Some(t),
                                Err(e) => return Err(crate::trf!("couldn't prepare the root password: {e}", e)),
                            },
                            None => None,
                        };
                        if let Some(t) = &init {
                            args.push(format!("--init-file={}", t.0.display()));
                        }
                        run_quiet(&tool, &args).map(|()| {
                            format!("{}{}", crate::trf!(" Data folder created in {folder}.", folder = dir.display()), kept_password(&dir, &pw, "root"))
                        })
                    }
                    None => Err(format!("{} isn't in its folder", crate::platform::exe!("mysqld"))),
                }
            }
        }
        ServiceKind::PostgreSql => {
            let dir = data_dir.join("postgresql");
            if dir.exists() {
                return Ok(String::new());
            }
            match services::find_exe(dest, crate::platform::exe!("initdb"), 3) {
                Some(tool) => {
                    let mut args = vec!["-D".to_string(), dir.display().to_string(), "-U".into(), "postgres".into(), "-E".into(), "UTF8".into()];
                    let pwfile = match &pw {
                        Some(p) => match TempSecret::new("pg-pw", &format!("{p}\n")) {
                            Ok(t) => Some(t),
                            Err(e) => return Err(crate::trf!("couldn't prepare the postgres password: {e}", e)),
                        },
                        None => None,
                    };
                    match &pwfile {
                        Some(t) => args.extend(["-A".into(), "scram-sha-256".into(), format!("--pwfile={}", t.0.display())]),
                        None => args.extend(["-A".into(), "trust".into()]),
                    }
                    run_quiet(&tool, &args).map(|()| {
                        format!("{}{}", crate::trf!(" Data folder created in {folder}.", folder = dir.display()), kept_password(&dir, &pw, "postgres"))
                    })
                }
                None => Err(format!("{} isn't in its folder", crate::platform::exe!("initdb"))),
            }
        }
        _ => Ok(String::new()),
    };
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Platform names used by the version lists (CI checks the files against these too).
    const PLATFORMS: [&str; 3] = ["windows-x64", "windows-arm64", "macos-arm64"];

    /// Needs a MariaDB in C:\localwi: the data folder is created even when its parents don't exist.
    /// Slow (runs mariadb-install-db): cargo test -- --ignored
    #[test]
    #[ignore]
    fn mariadb_data_folder_in_a_new_data_dir() {
        let Some(dest) = fs::read_dir(r"C:\localwi\bin\mysql")
            .ok()
            .and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("mariadb"))))
        else {
            return;
        };
        let folder = dest.file_name().unwrap().to_string_lossy().to_string();
        let version = services::version_token(&folder).unwrap().to_string();
        let tmp = std::env::temp_dir().join(format!("localwi-mdb-{}", std::process::id()));
        let data = tmp.join("not").join("there").join("data");
        let note = init_data(ServiceKind::MySql, &dest, &folder, &version, &data, false).unwrap();
        assert!(note.contains("Data folder created"), "{note}");
        let nums: Vec<&str> = version.split('.').collect();
        assert!(data.join(format!("mariadb-{}.{}", nums[0], nums[1])).join("mysql").is_dir());
        let _ = fs::remove_dir_all(&tmp);
    }

    /// A fake install: (root, data folder), with one Redis version folder holding `files`.
    fn fake_install(name: &str, folder: &str, files: &[&str]) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("localwi-remove-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let data = root.join("data");
        fs::create_dir_all(data.join("mariadb-11.8")).unwrap();
        fs::write(data.join("mariadb-11.8").join("ibdata1"), "the databases").unwrap();
        let dest = root.join("bin").join("redis").join(folder);
        for f in files {
            let p = dest.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, format!("content of {f}")).unwrap();
        }
        (root, data)
    }

    #[test]
    fn removing_a_version_leaves_the_data_folder() {
        let (root, data) = fake_install("plain", "redis-8.0.0", &["redis-server.exe", "docs/readme.txt"]);
        let note = remove_blocking(ServiceKind::Redis, &root, &data, "redis-8.0.0").unwrap();
        assert!(!note.contains("kept"), "{note}");
        assert!(!root.join("bin").join("redis").join("redis-8.0.0").exists());
        assert_eq!(fs::read_dir(root.join("bin").join("redis")).unwrap().count(), 0, "nothing left behind");
        assert_eq!(fs::read_to_string(data.join("mariadb-11.8").join("ibdata1")).unwrap(), "the databases");
        assert!(!data.join("kept").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn removing_a_version_keeps_what_is_the_persons() {
        let files = [
            "redis-server.exe",
            "dump.rdb",
            "redis.conf",
            "data/ibdata1",
            "data/shop/orders.ibd",
            "pgsql/data/PG_VERSION",
            "bin/php.ini",
            "bin/php.ini-development",
        ];
        let (root, data) = fake_install("keeps", "redis-8.0.0", &files);
        let note = remove_blocking(ServiceKind::Redis, &root, &data, "redis-8.0.0").unwrap();
        let kept = data.join("kept").join("redis-8.0.0");
        assert!(note.contains(&kept.display().to_string()), "{note}");
        assert!(!root.join("bin").join("redis").join("redis-8.0.0").exists());
        for f in ["dump.rdb", "redis.conf", "data/ibdata1", "data/shop/orders.ibd", "pgsql/data/PG_VERSION", "bin/php.ini"] {
            assert_eq!(fs::read_to_string(kept.join(f)).unwrap(), format!("content of {f}"), "{f} is kept");
        }
        assert!(!kept.join("redis-server.exe").exists() && !kept.join("bin").join("php.ini-development").exists(), "the download's own files go");
        // Installed and removed again: a second folder, nothing overwritten.
        fs::create_dir_all(root.join("bin").join("redis").join("redis-8.0.0")).unwrap();
        fs::write(root.join("bin").join("redis").join("redis-8.0.0").join("dump.rdb"), "newer").unwrap();
        remove_blocking(ServiceKind::Redis, &root, &data, "redis-8.0.0").unwrap();
        assert_eq!(fs::read_to_string(kept.join("dump.rdb")).unwrap(), "content of dump.rdb");
        assert_eq!(fs::read_to_string(data.join("kept").join("redis-8.0.0-2").join("dump.rdb")).unwrap(), "newer");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn removal_is_refused_when_it_would_take_data() {
        let (root, data) = fake_install("refused", "redis-8.0.0", &["redis-server.exe", "mydata/db.txt"]);
        let dest = root.join("bin").join("redis").join("redis-8.0.0");
        // Data folder set inside the version folder.
        assert!(remove_blocking(ServiceKind::Redis, &root, &dest.join("mydata"), "redis-8.0.0").is_err());
        assert!(remove_blocking(ServiceKind::Redis, &root, &dest, "redis-8.0.0").is_err());
        assert!(dest.join("mydata").join("db.txt").is_file() && dest.join("redis-server.exe").is_file(), "nothing was deleted");
        // Not a version folder's name.
        for bad in ["", "..", "../redis", r"..\..\data", "a/b", ".localwi-remove-x", "nope-1.0"] {
            assert!(remove_blocking(ServiceKind::Redis, &root, &data, bad).is_err(), "{bad:?}");
        }
        assert!(data.join("mariadb-11.8").join("ibdata1").is_file() && dest.is_dir());
        // The version folder itself is a database's data.
        fs::write(dest.join("ibdata1"), "x").unwrap();
        assert!(remove_blocking(ServiceKind::Redis, &root, &data, "redis-8.0.0").is_err());
        assert!(dest.join("ibdata1").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    /// Windows: a version with a running program is left whole.
    #[cfg(windows)]
    #[test]
    fn a_version_that_runs_is_not_removed() {
        let (root, _) = fake_install("running", "redis-8.0.0", &["redis.conf"]);
        let dest = root.join("bin").join("redis").join("redis-8.0.0");
        let exe = dest.join("bin").join("ping.exe");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::copy(services::system_exe("ping"), &exe).unwrap();
        let mut child =
            Command::new(&exe).args(["-n", "60", "127.0.0.1"]).current_dir(std::env::temp_dir()).stdout(std::process::Stdio::null()).spawn().unwrap();
        assert_eq!(running_program(&dest, 3), Some(exe.clone()));
        let _ = child.kill();
        let _ = child.wait();
        // Once it ended, the folder can go.
        let waited = Instant::now();
        while running_program(&dest, 3).is_some() && waited.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(running_program(&dest, 3), None);
        assert!(exe.is_file() && dest.join("redis.conf").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    /// macOS: only the link to the Nix package goes.
    #[cfg(unix)]
    #[test]
    fn removing_a_linked_version_leaves_what_it_points_to() {
        let (root, data) = fake_install("link", "unused", &["x"]);
        let package = root.join("store").join("redis-8.0.0");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("dump.rdb"), "kept where it is").unwrap();
        let link = root.join("bin").join("redis").join("redis-8.0.0");
        std::os::unix::fs::symlink(&package, &link).unwrap();
        remove_blocking(ServiceKind::Redis, &root, &data, "redis-8.0.0").unwrap();
        assert!(fs::symlink_metadata(&link).is_err());
        assert_eq!(fs::read_to_string(package.join("dump.rdb")).unwrap(), "kept where it is");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn error_line_of_a_tool() {
        let out = "\nFATAL ERROR: Could not find my_print_defaults\n\nThe following directories were searched:\n\n    /Users/me/Library/Application/bin\n\nIf you are using a binary release, you must either be at the top\npointing to that location.\n\nThe latest information about mariadb-install-db is available at\nhttps://mariadb.com/docs/server/clients-and-utilities/deployment-tools/mariadb-install-db\n";
        assert_eq!(error_line(out), "FATAL ERROR: Could not find my_print_defaults");
        assert_eq!(error_line("first\n  the reason  \n\n"), "the reason");
        assert_eq!(error_line(" \n"), "");
    }

    #[test]
    fn built_in_lists_and_index_agree() {
        let all = builtin();
        for (key, _) in BUILTIN {
            assert!(all.iter().any(|p| p.service == key), "no {key} versions built in");
        }
        assert!(all.iter().all(|p| p.kind().is_some() && (p.url.starts_with("https://") || p.nix) && !p.folder.is_empty()));
        let index: IndexFile = serde_json::from_str(include_str!("../catalog.json")).unwrap();
        for (key, _) in BUILTIN {
            assert_eq!(index.services.get(key).map(String::as_str), Some(format!("catalog/{key}.json").as_str()));
        }
    }

    /// Sync from a repository-like folder: a changed list replaces the built-in one and is saved;
    /// a broken one keeps what was there.
    #[test]
    fn sync_replaces_and_saves() {
        let tmp = std::env::temp_dir().join(format!("localwi-catalog-sync-{}", std::process::id()));
        let repo = tmp.join("repo");
        fs::create_dir_all(repo.join("catalog")).unwrap();
        fs::write(repo.join("catalog.json"), include_str!("../catalog.json")).unwrap();
        for (key, text) in BUILTIN {
            fs::write(repo.join("catalog").join(format!("{key}.json")), text).unwrap();
        }
        fs::write(
            repo.join("catalog").join("nginx.json"),
            format!(
                r#"{{"service":"nginx","packages":[{{"name":"Nginx","version":"9.9.9","downloads":{{"{}":{{"url":"https://nginx.org/download/nginx-9.9.9.zip","folder":"nginx-9.9.9"}}}}}}]}}"#,
                platform()
            ),
        )
        .unwrap();
        fs::write(repo.join("catalog").join("php.json"), "not json").unwrap();
        std::env::set_var("LOCALWI_HOME", tmp.join("home"));
        std::env::set_var("LOCALWI_CATALOG_BASE", format!("file:///{}/", repo.display().to_string().replace('\\', "/")));
        let before = builtin();
        let after = sync_once(&before).unwrap();
        let nginx: Vec<&str> = after.iter().filter(|p| p.service == "nginx").map(|p| p.version.as_str()).collect();
        assert_eq!(nginx, vec!["9.9.9"], "the synced Nginx list replaces the built-in one");
        let php = |v: &[Package]| v.iter().filter(|p| p.service == "php").count();
        assert_eq!(php(&after), php(&before), "a broken PHP list keeps the versions it had");
        assert!(cache_dir().join("nginx.json").is_file(), "the synced list is saved for offline starts");
        let (next_start, source) = initial();
        assert_eq!(source, Source::Saved);
        assert!(next_start.iter().any(|p| p.version == "9.9.9"));
        std::env::remove_var("LOCALWI_CATALOG_BASE");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn official_sites() {
        assert!(official_url("https://nginx.org/download/nginx-1.27.3.zip"));
        assert!(official_url("https://github.com/axllent/mailpit/releases/download/v1/m.zip"));
        assert!(!official_url("http://nginx.org/download/nginx-1.27.3.zip"), "plain http");
        assert!(!official_url("https://nginx.org.evil.test/x.zip"));
        assert!(!official_url("https://github.com/someone/mailpit/x.zip"));
        assert!(!official_url("https://github.com/axllent/mailpit-fork/x.zip"));
    }

    #[test]
    fn weekly() {
        let now = chrono::Local::now();
        assert!(weekly_due(None, now), "never synced: sync");
        assert!(!weekly_due(Some(now - chrono::Duration::days(6)), now), "six days old: wait");
        assert!(weekly_due(Some(now - chrono::Duration::days(7)), now), "a week old: sync");
    }

    #[test]
    fn file_rules() {
        // Another service's file is refused.
        assert!(parse_for("php", r#"{"service":"nginx","packages":[]}"#, "windows-x64").is_none());
        let file = r#"{"service":"mailpit","packages":[
            {"name":"Mailpit","version":"9.0.0","downloads":{
                "windows-x64":{"url":"https://x/win-amd64.zip","folder":"w64"},
                "macos-arm64":{"url":"https://x/darwin-arm64.tar.gz"}}},
            {"name":"Mailpit","version":"8.0.0","downloads":{
                "windows-arm64":{"url":"https://x/win-arm64.zip"}}},
            {"name":"Mailpit","version":"7.0.0","folder":"old","min_app":"99.0.0","downloads":{
                "windows-x64":{"url":"https://x/seven.zip"}}}]}"#;
        let pick = |plat: &str| parse_for("mailpit", file, plat).unwrap();
        // Windows x64: its own downloads; a download with no folder takes the version's.
        let w = pick("windows-x64");
        assert_eq!(w.iter().map(|p| p.version.as_str()).collect::<Vec<_>>(), vec!["9.0.0", "7.0.0"]);
        assert_eq!((w[0].url.as_str(), w[0].folder.as_str(), w[0].emulated), ("https://x/win-amd64.zip", "w64", false));
        assert_eq!(w[1].folder, "old");
        assert!(!w[1].usable(), "needs a newer Localwi");
        // Windows on Arm: its own download, else the x64 one (emulated).
        let a = pick("windows-arm64");
        let v9 = a.iter().find(|p| p.version == "9.0.0").unwrap();
        assert!(v9.emulated && v9.platform == "windows-x64");
        let v8 = a.iter().find(|p| p.version == "8.0.0").unwrap();
        assert!(!v8.emulated && v8.url == "https://x/win-arm64.zip" && v8.folder == "mailpit-8.0.0");
        // macOS: only versions with a macOS download.
        let m = pick("macos-arm64");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].url, "https://x/darwin-arm64.tar.gz");
        assert!(!m[0].nix);
    }

    #[test]
    fn nix_packages() {
        let rev = "f68407657ad294471eb4b2e65d193df26edf729f";
        let file = format!(
            r#"{{"service":"php","packages":[
            {{"name":"PHP","version":"8.4.27","downloads":{{"macos-arm64":{{"url":"https://github.com/NixOS/nixpkgs/archive/{rev}.tar.gz","nix":"php84","folder":"php-8.4.27"}}}}}},
            {{"name":"PHP","version":"8.3.0","downloads":{{"macos-arm64":{{"url":"https://github.com/NixOS/nixpkgs/archive/main.tar.gz","nix":"php83","folder":"php-8.3.0"}}}}}},
            {{"name":"PHP","version":"8.2.0","downloads":{{"macos-arm64":{{"url":"https://github.com/NixOS/nixpkgs/archive/{rev}.tar.gz","nix":"php82 --impure","folder":"php-8.2.0"}}}}}}]}}"#
        );
        let m = parse_for("php", &file, "macos-arm64").unwrap();
        assert_eq!(m.len(), 1, "a moving branch and a strange attribute are left out");
        assert!(m[0].nix);
        assert_eq!(m[0].url, crate::trf!("github:NixOS/nixpkgs/{rev}#php84^out", rev));
        assert!(parse_for("php", &file, "windows-x64").unwrap().is_empty());
    }

    /// A PHP replaced in the lists by a newer patch still finds its extensions.
    #[test]
    fn extensions_of_a_replaced_php() {
        let x = "https://downloads.php.net/~windows/pecl/releases/xdebug/3.5.3/php_xdebug-3.5.3-8.4-nts-vs17-x64.zip";
        let file = format!(
            r#"{{"service":"php","packages":[
            {{"name":"PHP","version":"8.4.28","downloads":{{"windows-x64":{{"url":"https://windows.php.net/a.zip","folder":"php-8.4.28-nts-Win32-vs17-x64","xdebug":"{x}"}}}}}}]}}"#
        );
        let list = parse_for("php", &file, "windows-x64").unwrap();
        let find = |folder: &str| php_ext_source(&list, folder, |p| p.xdebug.clone());
        let hit = Some((x.to_string(), false));
        assert_eq!(find("php-8.4.28-nts-Win32-vs17-x64"), hit);
        assert_eq!(find("php-8.4.12-nts-Win32-vs17-x64"), hit, "same build, older patch");
        for other in
            ["php-8.3.14-nts-Win32-vs17-x64", "php-8.4.12-nts-Win32-vs16-x64", "php-8.4.12-Win32-vs17-x64", "php-8.4.12-nts-Win32-vs17-x86", "php-8.4.12"]
        {
            assert_eq!(find(other), None, "{other}");
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn pecl_for_real() {
        let Some(src) = fs::read_dir(r"C:\localwi\bin\php").ok().and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.join("php.exe").is_file())) else {
            return;
        };
        let folder = src.file_name().unwrap().to_string_lossy().to_string();
        let pkg = parse_for("php", BUILTIN.iter().find(|(k, _)| *k == "php").unwrap().1, "windows-x64")
            .unwrap()
            .into_iter()
            .find(|p| p.folder == folder)
            .expect("catalog has this PHP");
        let tmp = std::env::temp_dir().join(format!("localwi-pecl-{}", std::process::id()));
        let dest = tmp.join("bin").join("php").join(&folder);
        fs::create_dir_all(dest.join("ext")).unwrap();
        for e in fs::read_dir(&src).unwrap().flatten() {
            if e.path().is_file() && e.file_name() != "php.ini" {
                fs::copy(e.path(), dest.join(e.file_name())).unwrap();
            }
        }
        for e in fs::read_dir(src.join("ext")).unwrap().flatten() {
            fs::copy(e.path(), dest.join("ext").join(e.file_name())).unwrap();
        }
        let settings = crate::settings::Settings::from_ini(tmp.clone(), &Default::default());
        for name in PECL_EXTENSIONS {
            let url = &pkg.pecl[name];
            install_pecl_blocking(&settings, &folder, name, url, false).unwrap();
        }
        let listed = services::php_extensions(&settings, &folder);
        assert!(PECL_EXTENSIONS.iter().all(|n| listed.iter().any(|e| e.name == *n && e.on && e.installed && e.pecl)), "{listed:?}");
        let out = Command::new(dest.join("php.exe")).arg("-c").arg(dest.join("php.ini")).arg("-m").output().unwrap();
        let mods = String::from_utf8_lossy(&out.stdout).to_lowercase();
        let errs = String::from_utf8_lossy(&out.stderr).to_string();
        let ok = PECL_EXTENSIONS.iter().all(|n| mods.lines().any(|l| l.trim() == *n)) && !mods.contains("warning") && !errs.to_lowercase().contains("warning");
        // Turning one off takes it out of php -m.
        services::set_php_extension(&settings, &folder, "redis", false).unwrap();
        let off = Command::new(dest.join("php.exe")).arg("-c").arg(dest.join("php.ini")).arg("-m").output().unwrap();
        let off_mods = String::from_utf8_lossy(&off.stdout).to_lowercase();
        let _ = fs::remove_dir_all(&tmp);
        assert!(ok, "{mods}\n{errs}");
        assert!(!off_mods.lines().any(|l| l.trim() == "redis"), "{off_mods}");
    }

    /// Every built-in version has a download from OFFICIAL_SOURCES with a folder; Nix packages are
    /// macOS ones with a pinned nixpkgs and a plain attribute; every service has Windows x64 and
    /// macOS versions.
    #[test]
    fn built_in_platforms() {
        for (key, text) in BUILTIN {
            let f: ServiceFile = serde_json::from_str(text).unwrap();
            for l in &f.packages {
                assert!(!l.downloads.is_empty(), "{key} {} has no download", l.version);
                for (plat, d) in &l.downloads {
                    assert!(PLATFORMS.contains(&plat.as_str()), "{key} {}: unknown platform {plat}", l.version);
                    assert!(d.url.starts_with("https://") && d.folder.as_deref().is_some_and(|f| !f.is_empty()));
                    assert!(official_url(&d.url), "{key} {} {plat}: {} isn't an official download site", l.version, d.url);
                    if let Some(attr) = &d.nix {
                        assert_eq!(plat, "macos-arm64", "{key} {}: Nix only on macOS", l.version);
                        assert!(crate::platform::nix_ref(&d.url, attr).is_some(), "{key} {}: bad Nix package {} {attr}", l.version, d.url);
                    }
                    if let Some(x) = &d.xdebug {
                        assert_eq!(key, "php", "only PHP has Xdebug");
                        let ok = if d.nix.is_some() { crate::platform::nix_ext_ref(&d.url, x).is_some() } else { official_url(x) && x.ends_with(".zip") };
                        assert!(ok, "{key} {} {plat}: bad Xdebug source {x}", l.version);
                    }
                    for (name, x) in &d.pecl {
                        assert_eq!(key, "php", "only PHP has PECL extensions");
                        assert!(PECL_EXTENSIONS.contains(&name.as_str()), "{key} {} {plat}: unknown PECL extension {name}", l.version);
                        let ok = if d.nix.is_some() {
                            crate::platform::nix_ext_ref(&d.url, x).is_some() && x.ends_with(&format!("Extensions.{name}"))
                        } else {
                            official_url(x) && x.ends_with(".zip") && x.contains(&format!("/php_{name}-"))
                        };
                        assert!(ok, "{key} {} {plat}: bad {name} source {x}", l.version);
                    }
                }
            }
            for plat in ["windows-x64", "macos-arm64"] {
                assert!(!parse_for(key, text, plat).unwrap().is_empty(), "{key} has no version for {plat}");
            }
            for plat in PLATFORMS {
                let n = parse_for(key, text, plat).unwrap().len();
                println!("{key} on {plat}: {n} versions");
            }
        }
    }
}
