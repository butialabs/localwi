//! The services Localwi runs: where they are on disk, and how they start and stop.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::platform::{self, exe};
use crate::recovery::ManagedChild;
use crate::settings::{app_data_dir, Settings};
use crate::sites;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum ServiceKind {
    Nginx,
    Php,
    MySql,
    PostgreSql,
    MongoDb,
    Memcached,
    Redis,
    Mailpit,
    RustFs,
}

pub const ALL_SERVICES: [ServiceKind; 9] = [
    ServiceKind::Nginx,
    ServiceKind::Php,
    ServiceKind::MySql,
    ServiceKind::PostgreSql,
    ServiceKind::MongoDb,
    ServiceKind::Memcached,
    ServiceKind::Redis,
    ServiceKind::Mailpit,
    ServiceKind::RustFs,
];

pub const STOP_ORDER: [ServiceKind; 9] = [
    ServiceKind::MySql,
    ServiceKind::MongoDb,
    ServiceKind::PostgreSql,
    ServiceKind::Mailpit,
    ServiceKind::Php,
    ServiceKind::Memcached,
    ServiceKind::Redis,
    ServiceKind::RustFs,
    ServiceKind::Nginx,
];

pub struct ServiceDef {
    pub name: &'static str,
    pub key: &'static str,
    pub exe: &'static str,
    pub port: u16,
    pub ssl_port: u16,
    pub has_ssl: bool,
    pub config: &'static str,
}

pub const MAILPIT_WEB_PORT: u16 = 8025;
/// RustFS's web console (the S3 API is on the service's port, 9000).
pub const RUSTFS_CONSOLE_PORT: u16 = 9001;

impl ServiceKind {
    pub fn def(self) -> ServiceDef {
        // Default ports. PHP runs as FastCGI on 10987.
        match self {
            ServiceKind::Nginx => ServiceDef { name: "Nginx", key: "nginx", exe: exe!("nginx"), port: 80, ssl_port: 443, has_ssl: true, config: "" },
            ServiceKind::Php => ServiceDef { name: "PHP", key: "php", exe: exe!("php-cgi"), port: 10987, ssl_port: 0, has_ssl: false, config: "php.ini" },
            ServiceKind::MySql => ServiceDef { name: "MySQL", key: "mysql", exe: exe!("mysqld"), port: 3306, ssl_port: 0, has_ssl: false, config: "my.ini" },
            ServiceKind::MongoDb => {
                ServiceDef { name: "MongoDB", key: "mongodb", exe: exe!("mongod"), port: 27017, ssl_port: 0, has_ssl: false, config: "mongod.conf" }
            }
            ServiceKind::PostgreSql => {
                ServiceDef { name: "PostgreSQL", key: "postgresql", exe: exe!("postgres"), port: 5432, ssl_port: 0, has_ssl: false, config: "postgresql.conf" }
            }
            ServiceKind::Memcached => {
                ServiceDef { name: "Memcached", key: "memcached", exe: exe!("memcached"), port: 11211, ssl_port: 0, has_ssl: false, config: "" }
            }
            ServiceKind::Redis => {
                ServiceDef { name: "Redis", key: "redis", exe: exe!("redis-server"), port: 6379, ssl_port: 0, has_ssl: false, config: "redis.conf" }
            }
            ServiceKind::Mailpit => ServiceDef { name: "Mailpit", key: "mailpit", exe: exe!("mailpit"), port: 1025, ssl_port: 0, has_ssl: false, config: "" },
            ServiceKind::RustFs => ServiceDef { name: "RustFS", key: "rustfs", exe: exe!("rustfs"), port: 9000, ssl_port: 0, has_ssl: false, config: "" },
        }
    }
}

pub fn port_is_valid(p: u32) -> bool {
    p > 1 && p < 0x10000
}

/// Folders under <root>\bin\<key>.
pub fn versions(settings: &Settings, kind: ServiceKind) -> Vec<String> {
    let dir = settings.root.join("bin").join(kind.def().key);
    let mut out: Vec<String> = fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().to_string())
                // Skip installs and removals in progress (.localwi-unpack-...).
                .filter(|n| !n.starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| natural_cmp(a, b));
    out
}

/// The first "2.4.68"-like part of a folder name (skips "x64", "win64").
pub fn version_token(s: &str) -> Option<&str> {
    s.split(['-', '_', ' ']).find(|t| t.contains('.') && t.chars().next().is_some_and(|c| c.is_ascii_digit()))
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| -> Vec<u64> {
        version_token(s).unwrap_or("").split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(0)).collect()
    };
    key(a).cmp(&key(b)).then(a.cmp(b))
}

pub fn current_version(settings: &Settings, kind: ServiceKind) -> Option<String> {
    let all = versions(settings, kind);
    let chosen = &settings.services[&kind].version;
    if !chosen.is_empty() && all.contains(chosen) {
        return Some(chosen.clone());
    }
    all.last().cloned()
}

/// "nginx-1.30.4" stays, "redis-x64-5.0.14.1" -> "redis-5.0.14.1".
pub fn short_version(folder: &str) -> String {
    let first = folder.split('-').next().unwrap_or(folder);
    match version_token(folder) {
        Some(v) if v == first => v.to_string(),
        Some(v) => format!("{}-{}", first.to_lowercase(), v),
        None => folder.to_string(),
    }
}

pub fn version_dir(settings: &Settings, kind: ServiceKind) -> Option<PathBuf> {
    current_version(settings, kind).map(|v| settings.root.join("bin").join(kind.def().key).join(v))
}

/// Up to three levels deep.
pub fn find_exe(dir: &Path, exe: &str, depth: u32) -> Option<PathBuf> {
    let direct = dir.join(exe);
    if direct.is_file() {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    let mut subs: Vec<PathBuf> = fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    subs.sort_by_key(|p| if p.ends_with("bin") { 0 } else { 1 });
    subs.iter().find_map(|s| find_exe(s, exe, depth - 1))
}

pub fn exe_path(settings: &Settings, kind: ServiceKind) -> Option<PathBuf> {
    let def = kind.def();
    version_dir(settings, kind).and_then(|d| find_exe(&d, def.exe, 3))
}

// ---------------------------------------------------------------- PHP per project

/// php-cgi.exe's folder for a PHP version folder name.
pub fn php_dir(settings: &Settings, folder: &str) -> Option<PathBuf> {
    if folder.is_empty() || folder.contains(['/', '\\']) || folder.contains("..") {
        return None;
    }
    let d = settings.root.join("bin").join(ServiceKind::Php.def().key).join(folder);
    find_exe(&d, ServiceKind::Php.def().exe, 3).and_then(|e| e.parent().map(Path::to_path_buf))
}

/// The version a project is set to, while installed. None: the active version.
pub fn site_php_extra(settings: &Settings, site: &sites::Site) -> Option<String> {
    let v = site.php_version.trim();
    if v.is_empty() || !site.kind.uses_php() {
        return None;
    }
    if current_version(settings, ServiceKind::Php).as_deref() == Some(v) {
        return None;
    }
    versions(settings, ServiceKind::Php).iter().any(|x| x == v).then(|| v.to_string())
}

/// PHP versions, besides the active one, that enabled projects use.
pub fn php_extra_versions(settings: &Settings, sites: &[sites::Site]) -> std::collections::BTreeSet<String> {
    sites.iter().filter(|s| s.enabled).filter_map(|s| site_php_extra(settings, s)).collect()
}

/// A port per extra PHP version, saved in settings (the active one keeps PHP's port).
/// True when a port was added.
pub fn assign_php_ports(settings: &mut Settings, folders: &std::collections::BTreeSet<String>, reserved: &[u16]) -> bool {
    let mut changed = false;
    let mut keys: Vec<_> = folders.iter().cloned().collect();
    // ':' can't occur in a Windows folder name. Keep existing ports and allocate worker ports
    // around them (up to the end of the u16 range).
    if cfg!(windows) {
        for f in std::iter::once("").chain(folders.iter().map(String::as_str)) {
            keys.extend((1..4).map(|i| format!("{f}:worker{i}")));
        }
    }
    if settings.xdebug {
        keys.extend(std::iter::once("").chain(folders.iter().map(String::as_str)).map(xdebug_key));
    }
    for f in keys {
        let conflicts = |p: u16| reserved.contains(&p) || p == MAILPIT_WEB_PORT || settings.services.values().any(|s| [s.port, s.ssl_port].contains(&p));
        if settings.php_ports.get(&f).is_some_and(|p| !conflicts(*p) && !settings.php_ports.iter().any(|(other, q)| other != &f && q == p)) {
            continue;
        }
        let taken: std::collections::HashSet<u16> = settings
            .services
            .values()
            .flat_map(|s| [s.port, s.ssl_port])
            .chain(settings.php_ports.values().copied())
            .chain([MAILPIT_WEB_PORT])
            .chain(reserved.iter().copied())
            .collect();
        let mut p = settings.services[&ServiceKind::Php].port.saturating_add(1).max(1025);
        let first = p;
        while taken.contains(&p) || port_open(p) {
            p = if p == u16::MAX { 1025 } else { p + 1 };
            if p == first {
                return changed;
            }
        }
        settings.php_ports.insert(f, p);
        changed = true;
    }
    changed
}

/// Nginx upstream name of an extra PHP version.
pub fn php_upstream_name(folder: &str) -> String {
    let safe: String = folder.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    format!("php_{safe}")
}

/// The project's own version's upstream, or the active one's.
pub fn site_php_upstream(settings: &Settings, site: &sites::Site) -> String {
    match site_php_extra(settings, site) {
        Some(f) if settings.php_ports.contains_key(&f) => php_upstream_name(&f),
        _ => "php_upstream".into(),
    }
}

pub fn php_extra_log(folder: &str) -> PathBuf {
    app_data_dir().join("logs").join(format!("php-{folder}.log"))
}

/// Start php-cgi of an extra PHP version on a port.
pub fn start_php_version(settings: &Settings, folder: &str, port: u16) -> Result<ManagedChild, String> {
    let exe_dir = php_dir(settings, folder).ok_or_else(|| format!("PHP {folder} is not installed"))?;
    let mut cmd = Command::new(exe_dir.join(ServiceKind::Php.def().exe));
    cmd.current_dir(&exe_dir);
    php_args(&mut cmd, &exe_dir, port);
    spawn_logged(cmd, &php_extra_log(folder), &format!("PHP {}", short_version(folder)), ServiceKind::Php)
}

/// Its own php.ini and the FastCGI address.
fn php_args(cmd: &mut Command, exe_dir: &Path, port: u16) {
    let ini = php_ini_path(exe_dir);
    if ini.is_file() {
        cmd.arg("-c").arg(&ini);
    }
    cmd.arg("-b").arg(format!("127.0.0.1:{port}"));
    // php-cgi quits after 500 requests unless told otherwise.
    cmd.env("PHP_FCGI_MAX_REQUESTS", "0");
    cmd.envs(php_openssl_env(exe_dir));
    // macOS: a parent and this many children in one process group, ended together.
    // Windows gets separate loopback listeners.
    if cfg!(unix) {
        cmd.env("PHP_FCGI_CHILDREN", "4");
    }
}

/// Hidden window, output to a log file.
fn spawn_logged(mut cmd: Command, log: &Path, name: &str, kind: ServiceKind) -> Result<ManagedChild, String> {
    if let Some(p) = log.parent() {
        let _ = fs::create_dir_all(p);
    }
    match fs::File::create(log).and_then(|f| f.try_clone().map(|g| (f, g))) {
        Ok((out, err)) => {
            cmd.stdin(Stdio::null()).stdout(out).stderr(err);
        }
        Err(_) => {
            cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    hide_window(&mut cmd);
    platform::own_group(&mut cmd);
    ManagedChild::spawn(cmd, kind).map_err(|e| format!("Failed: {name} ({e})"))
}

/// Where a version's config files (php.ini, my.ini, redis.conf) live: its own folder on
/// Windows, usr/conf/<service>/<folder> on macOS (Nix packages are read-only).
pub fn own_conf_dir(kind: ServiceKind, version_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        return version_dir.to_path_buf();
    }
    let folder = version_dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    app_data_dir().join("conf").join(kind.def().key).join(folder)
}

/// The version folder (bin/<service>/<folder>) a program inside it belongs to.
fn version_dir_of(kind: ServiceKind, inside: &Path) -> Option<&Path> {
    inside.ancestors().find(|a| {
        let parent = a.parent();
        parent.and_then(Path::file_name).is_some_and(|n| n == kind.def().key)
            && parent.and_then(Path::parent).and_then(Path::file_name).is_some_and(|n| n == "bin")
    })
}

/// php.ini for the php-cgi in `exe_dir` (see own_conf_dir).
pub fn php_ini_path(exe_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        return exe_dir.join("php.ini");
    }
    let vd = version_dir_of(ServiceKind::Php, exe_dir).unwrap_or(exe_dir);
    own_conf_dir(ServiceKind::Php, vd).join("php.ini")
}

/// PHPRC folder for the php-cgi in `exe_dir`.
pub fn php_ini_dir(exe_dir: &Path) -> PathBuf {
    php_ini_path(exe_dir).parent().map(Path::to_path_buf).unwrap_or_else(|| exe_dir.to_path_buf())
}

pub fn php_openssl_env(exe_dir: &Path) -> Vec<(&'static str, PathBuf)> {
    if !cfg!(windows) {
        return Vec::new();
    }
    openssl_env_in(exe_dir)
}

fn openssl_env_in(exe_dir: &Path) -> Vec<(&'static str, PathBuf)> {
    let ssl = exe_dir.join("extras").join("ssl");
    let cnf = ssl.join("openssl.cnf");
    if !cnf.is_file() {
        return Vec::new();
    }
    let mut out = vec![("OPENSSL_CONF", cnf)];
    if ssl.join("legacy.dll").is_file() {
        out.push(("OPENSSL_MODULES", ssl));
    }
    out
}

/// The folder put on PATH for `php`. Windows: its own folder. macOS: a folder with a `php`
/// script that sets PHPRC, so terminals, cron, Procfiles and Composer use the sites' settings.
pub fn php_path_dir(exe_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        return exe_dir.to_path_buf();
    }
    let dir = php_ini_dir(exe_dir).join("bin");
    let php = exe_dir.join("php");
    if php.is_file() && fs::create_dir_all(&dir).is_ok() {
        let text = format!(
            "#!/bin/sh\n# Written by Localwi: this PHP with its php.ini.\nPHPRC={}; export PHPRC\nexec {} \"$@\"\n",
            platform::sh_quote(&php_ini_dir(exe_dir).display().to_string()),
            platform::sh_quote(&php.display().to_string())
        );
        let f = dir.join("php");
        if fs::read_to_string(&f).ok().as_deref() != Some(text.as_str()) {
            let _ = fs::write(&f, text);
            let _ = platform::make_executable(&f);
        }
    }
    dir
}

pub fn config_path(settings: &Settings, kind: ServiceKind) -> Option<PathBuf> {
    if kind == ServiceKind::Nginx {
        let p = sites::nginx_conf_path();
        return p.exists().then_some(p);
    }
    let def = kind.def();
    if def.config.is_empty() {
        return None;
    }
    let d = version_dir(settings, kind)?;
    if !cfg!(windows) {
        let own = own_conf_dir(kind, &d).join(def.config);
        if own.exists() {
            return Some(own);
        }
    }
    let p = d.join(def.config);
    if p.exists() {
        return Some(p);
    }
    let exe = exe_path(settings, kind)?;
    let alt = exe.parent()?.join(def.config);
    alt.exists().then_some(alt)
}

/// Windows reads the listening ports table instead of connecting: some servers log a dropped
/// connection (MariaDB: "Aborted connection ... unauthenticated"), and this runs every second or two.
#[cfg(windows)]
pub fn port_open(port: u16) -> bool {
    listening_ports().contains(&port)
}

#[cfg(not(windows))]
pub fn port_open(port: u16) -> bool {
    if let Some(open) = platform::port_listening(port) {
        // Another user's listener may not show in lsof: only then, connect to be sure.
        if open {
            return true;
        }
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok()
}

/// Every listening local TCP port (IPv4 and IPv6), from GetExtendedTcpTable.
#[cfg(windows)]
pub fn listening_ports() -> std::collections::HashSet<u16> {
    tcp_listeners().into_iter().map(|(p, _)| p).collect()
}

#[cfg(windows)]
pub fn hide_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}
#[cfg(not(windows))]
pub fn hide_window(_cmd: &mut Command) {}

/// Full path of a Windows tool (cmd, tar, reg, powershell...), looked up only in System32 and
/// the Windows folder so a same-named file elsewhere on PATH never runs instead.
#[cfg(windows)]
pub fn system_exe(name: &str) -> PathBuf {
    let sys = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()));
    let file = format!("{name}.exe");
    let candidates = [sys.join("System32").join(&file), sys.join("System32").join("WindowsPowerShell").join("v1.0").join(&file), sys.join(&file)];
    candidates.into_iter().find(|p| p.is_file()).unwrap_or_else(|| PathBuf::from(name))
}
#[cfg(not(windows))]
pub fn system_exe(name: &str) -> PathBuf {
    PathBuf::from(name)
}

pub fn system_cmd(name: &str) -> Command {
    Command::new(system_exe(name))
}

/// A MySQL/MariaDB version's data folder, existing or not: DataDir\mariadb-11.8, DataDir\mysql-8.
fn mysql_data_target(settings: &Settings, version: &str) -> Option<PathBuf> {
    let v = version.to_lowercase();
    let nums: Vec<&str> = version_token(&v)?.split('.').collect();
    if v.starts_with("mariadb") {
        Some(settings.data_dir.join(format!("mariadb-{}.{}", nums[0], nums.get(1).unwrap_or(&"0"))))
    } else if v.starts_with("mysql") {
        Some(settings.data_dir.join(format!("mysql-{}", nums[0])))
    } else {
        None
    }
}

/// The data folder a database still needs (install failed, or it was deleted).
pub fn missing_data_dir(settings: &Settings, kind: ServiceKind) -> Option<PathBuf> {
    match kind {
        ServiceKind::MySql => {
            let ver = current_version(settings, kind)?;
            mysql_data_target(settings, &ver).filter(|p| !p.is_dir())
        }
        ServiceKind::PostgreSql => {
            let d = settings.data_dir.join("postgresql");
            (!d.is_dir()).then_some(d)
        }
        _ => None,
    }
}

/// The version's data folder, when it exists.
fn mysql_data_dir(settings: &Settings, version: &str) -> Option<PathBuf> {
    mysql_data_target(settings, version).filter(|p| p.is_dir())
}

/// Nginx's -p prefix, ending in a separator (Nginx joins relative paths to it).
fn prefix_arg(prefix: &Path) -> String {
    format!("{}{}", prefix.display(), std::path::MAIN_SEPARATOR)
}

/// Our prefix and generated config. Outside Windows Nginx is kept in the foreground, so the
/// started process stays the server.
pub fn nginx_args() -> Vec<String> {
    let mut v = vec!["-p".into(), prefix_arg(&sites::nginx_prefix()), "-c".into(), sites::nginx_conf_path().display().to_string()];
    if cfg!(unix) {
        v.extend(["-g".into(), "daemon off;".into()]);
    }
    v
}

/// `nginx -s <signal>` against our config.
pub fn nginx_signal(settings: &Settings, signal: &str) -> Result<(), String> {
    let exe = exe_path(settings, ServiceKind::Nginx).ok_or_else(|| format!("{} not found", exe!("nginx")))?;
    let mut c = Command::new(&exe);
    c.current_dir(exe.parent().unwrap_or(Path::new(".")));
    c.args(nginx_args()).args(["-s", signal]);
    hide_window(&mut c);
    let out = c.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn nginx_test(settings: &Settings) -> Result<(), String> {
    nginx_test_at(settings, &sites::nginx_prefix())
}

/// `nginx -t` under another prefix (a scratch copy).
pub fn nginx_test_at(settings: &Settings, prefix: &Path) -> Result<(), String> {
    let exe = exe_path(settings, ServiceKind::Nginx).ok_or_else(|| format!("{} not found", exe!("nginx")))?;
    let mut c = Command::new(&exe);
    c.current_dir(exe.parent().unwrap_or(Path::new(".")));
    c.arg("-p").arg(prefix_arg(prefix));
    c.arg("-c").arg(prefix.join("conf").join("nginx.conf"));
    c.arg("-t");
    hide_window(&mut c);
    let out = c.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn start(settings: &Settings, kind: ServiceKind) -> Result<ManagedChild, String> {
    let def = kind.def();
    let sv = &settings.services[&kind];
    let dir =
        version_dir(settings, kind).ok_or_else(|| format!("{} is not installed (no folder in {})", def.name, Path::new("bin").join(def.key).display()))?;
    let exe = find_exe(&dir, def.exe, 3).ok_or_else(|| format!("{} not found in {}", def.exe, dir.display()))?;
    let exe_dir = exe.parent().unwrap_or(&dir).to_path_buf();
    let mut cmd = Command::new(&exe);
    cmd.current_dir(&exe_dir);
    match kind {
        ServiceKind::Nginx => {
            // Nginx can't rotate the per-project logs while it runs on Windows: trim them now.
            crate::sites::truncate_site_logs();
            cmd.args(nginx_args());
        }
        ServiceKind::Php => php_args(&mut cmd, &exe_dir, sv.port),
        ServiceKind::MySql => {
            let ini = own_conf_dir(kind, &dir).join("my.ini");
            if ini.is_file() {
                cmd.arg(format!("--defaults-file={}", ini.display()));
            }
            cmd.arg(format!("--port={}", sv.port));
            // Local connections only.
            cmd.arg("--bind-address=127.0.0.1");
            // Without --datadir it would look in bin\...\data.
            let ver = current_version(settings, kind).unwrap_or_default();
            if let Some(d) = mysql_data_target(settings, &ver) {
                // macOS: own socket in the short temp folder instead of /tmp/mysql.sock, which Homebrew's
                // MySQL may use (socket paths are limited to ~100 characters). X protocol (33060) off too.
                if !cfg!(windows) {
                    cmd.arg(format!("--socket={}", platform::mysql_socket().display()));
                    if !ver.to_lowercase().starts_with("mariadb") {
                        cmd.arg("--mysqlx=OFF");
                    }
                }
                cmd.arg(format!("--datadir={}", d.display()));
            }
        }
        ServiceKind::Redis => {
            if let Some(c) = config_path(settings, kind) {
                cmd.arg(redis_path_arg(&c, &exe_dir));
            }
            cmd.arg("--port").arg(sv.port.to_string());
            cmd.arg("--bind").arg("127.0.0.1");
            // macOS: otherwise dump.rdb goes into the read-only package folder.
            if !cfg!(windows) {
                let d = settings.data_dir.join("redis");
                let _ = fs::create_dir_all(&d);
                cmd.arg("--dir").arg(d);
            }
        }
        ServiceKind::Memcached => {
            // 256 MB of cache (default 64) and more connections.
            cmd.arg("-m").arg("256").arg("-c").arg("2048");
            cmd.arg("-p").arg(sv.port.to_string());
            cmd.arg("-l").arg("127.0.0.1");
            // A web page can drive the text protocol (POST to 127.0.0.1:11211), not the binary one.
            // Off by default because most PHP apps use text.
            if settings.memcached_binary_only {
                cmd.arg("-B").arg("binary");
            }
        }
        ServiceKind::Mailpit => {
            cmd.arg("--smtp").arg(format!("127.0.0.1:{}", sv.port));
            cmd.arg("--listen").arg(format!("127.0.0.1:{MAILPIT_WEB_PORT}"));
        }
        ServiceKind::RustFs => {
            // S3 API on the service's port, web console on 9001, local only.
            let data = settings.data_dir.join("rustfs");
            let _ = fs::create_dir_all(&data);
            cmd.env("RUSTFS_ADDRESS", format!("127.0.0.1:{}", sv.port));
            cmd.env("RUSTFS_CONSOLE_ENABLE", "true");
            cmd.env("RUSTFS_CONSOLE_ADDRESS", format!("127.0.0.1:{RUSTFS_CONSOLE_PORT}"));
            // RustFS splits its volume list at spaces, so a path with a space (~/Library/Application
            // Support, C:\Users\First Last) is given relative to the data folder.
            if data.to_string_lossy().contains(' ') {
                cmd.current_dir(&settings.data_dir);
                cmd.arg("rustfs");
            } else {
                cmd.arg(&data);
            }
        }
        ServiceKind::PostgreSql => {
            let data = settings.data_dir.join("postgresql");
            cmd.arg("-D").arg(data).arg("-p").arg(sv.port.to_string());
            cmd.arg("-c").arg("listen_addresses=127.0.0.1");
            // macOS: socket in the user's temp folder, not the shared /tmp.
            if !cfg!(windows) {
                cmd.arg("-k").arg(platform::postgres_socket_dir());
            }
            #[cfg(windows)]
            {
                cmd = crate::unprivileged::wrap(cmd).map_err(|e| format!("Failed: {} ({e})", def.name))?;
            }
        }
        ServiceKind::MongoDb => {
            let data = settings.data_dir.join("mongodb");
            let _ = fs::create_dir_all(&data);
            cmd.arg("--port").arg(sv.port.to_string()).arg("--dbpath").arg(data);
            cmd.arg("--bind_ip").arg("127.0.0.1");
        }
    }
    // Output goes to the service's log (its Logs tab).
    spawn_logged(cmd, &service_log(kind), def.name, kind)
}

/// Extensions most PHP projects need, turned on once in a new php.ini. Order matters: exif
/// needs mbstring first.
pub const PHP_DEFAULT_EXTENSIONS: [&str; 22] = [
    "curl",
    "fileinfo",
    "gd",
    "intl",
    "mbstring",
    "exif",
    "mysqli",
    "openssl",
    "pdo_mysql",
    "pdo_pgsql",
    "pdo_sqlite",
    "pgsql",
    "sodium",
    "sqlite3",
    "zip",
    "bz2",
    "ftp",
    "gettext",
    "gmp",
    "soap",
    "sockets",
    "xsl",
];

/// Left in php.ini after the defaults are on, so an extension the person turned off stays off.
pub const PHP_INI_MARK: &str = "; Localwi: default extensions were turned on here once; delete this line to do it again.";

fn ini_line(l: &str) -> Option<(bool, String, String)> {
    let t = l.trim();
    let (commented, t) = match t.strip_prefix(';') {
        Some(r) => (true, r.trim_start()),
        None => (false, t),
    };
    let (k, v) = t.split_once('=')?;
    let v = v.split(';').next().unwrap_or("").trim().trim_matches('"').to_string();
    Some((commented, k.trim().to_lowercase(), v))
}

fn ext_value_is(v: &str, name: &str) -> bool {
    let v = v.to_ascii_lowercase();
    let file = v.rsplit(['/', '\\']).next().unwrap_or(&v);
    file == name || file == format!("php_{name}.dll") || file == format!("php_{name}") || file == format!("{name}.so")
}

pub fn php_ini_ext_state(text: &str, name: &str) -> Option<bool> {
    let mut found = None;
    for l in text.lines() {
        if let Some((commented, k, v)) = ini_line(l) {
            if k == "extension" && ext_value_is(&v, name) {
                if !commented {
                    return Some(true);
                }
                found = Some(false);
            }
        }
    }
    found
}

pub fn php_ini_toggle(text: &str, name: &str, line: &str, on: bool) -> Option<String> {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let is_ext = |l: &str, commented: bool| matches!(ini_line(l), Some((c, k, v)) if c == commented && k == "extension" && ext_value_is(&v, name));
    let state = php_ini_ext_state(text, name);
    if on {
        match state {
            Some(true) => return None,
            Some(false) => {
                let i = lines.iter().position(|l| is_ext(l, true))?;
                lines[i] = lines[i].trim_start().trim_start_matches(';').trim_start().to_string();
            }
            None => {
                let last = lines.iter().rposition(|l| matches!(ini_line(l), Some((_, k, _)) if k == "extension"));
                lines.insert(last.map(|i| i + 1).unwrap_or(lines.len()), line.to_string());
            }
        }
    } else {
        if state != Some(true) {
            return None;
        }
        for l in lines.iter_mut().filter(|l| is_ext(l, false)) {
            *l = format!(";{}", l.trim_start());
        }
    }
    Some(lines.join(eol) + eol)
}

/// php.ini with `extension_dir` set to the version's ext folder (PHP defaults to C:\php\ext)
/// and, the first time, the default extensions on (uncommented or added), only those
/// `available` has. None when nothing changes.
pub fn php_ini_with_defaults(text: &str, ext_dir: &str, available: impl Fn(&str) -> bool) -> Option<String> {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut changed = false;
    let key_of = ini_line;
    let want_dir = format!("extension_dir = \"{ext_dir}\"");
    if !ext_dir.is_empty() && !lines.iter().any(|l| matches!(key_of(l), Some((false, k, _)) if k == "extension_dir")) {
        match lines.iter().position(|l| matches!(key_of(l), Some((true, k, v)) if k == "extension_dir" && v == "ext")) {
            Some(i) => lines.insert(i + 1, want_dir),
            None => lines.push(want_dir),
        }
        changed = true;
    }
    if !lines.iter().any(|l| l.trim() == PHP_INI_MARK) {
        let mut last_ext: Option<usize> = None;
        for name in PHP_DEFAULT_EXTENSIONS {
            if !available(name) {
                continue;
            }
            let is_ext = |l: &str, commented: bool| {
                matches!(key_of(l), Some((c, k, v)) if c == commented && k == "extension"
                    && (v == name || v == format!("php_{name}.dll") || v == format!("php_{name}")))
            };
            if let Some(i) = lines.iter().position(|l| is_ext(l, false)) {
                last_ext = Some(i);
                continue;
            }
            match lines.iter().position(|l| is_ext(l, true)) {
                Some(i) => {
                    lines[i] = lines[i].trim_start().trim_start_matches(';').trim_start().to_string();
                    last_ext = Some(i);
                }
                None => {
                    let at = last_ext.map(|i| i + 1).unwrap_or(lines.len());
                    lines.insert(at, format!("extension={name}"));
                    last_ext = Some(at);
                }
            }
        }
        // OPcache: load its DLL, except on PHP 8.5+ where it's built in.
        if available("opcache") && !lines.iter().any(|l| matches!(key_of(l), Some((false, k, v)) if k == "zend_extension" && v.contains("opcache"))) {
            match lines.iter().position(|l| matches!(key_of(l), Some((true, k, v)) if k == "zend_extension" && v.contains("opcache"))) {
                Some(i) => lines[i] = "zend_extension=opcache".into(),
                None => lines.push("zend_extension=opcache".into()),
            }
        }
        // Development settings: OPcache revalidates on every request (edits show at once), bigger
        // realpath cache and limits.
        for (key, value) in PHP_INI_SETTINGS {
            let line = format!("{key} = {value}");
            let pos = lines
                .iter()
                .position(|l| matches!(key_of(l), Some((false, k, _)) if k == *key))
                .or_else(|| lines.iter().position(|l| matches!(key_of(l), Some((true, k, _)) if k == *key)));
            match pos {
                Some(i) => lines[i] = line,
                None => lines.push(line),
            }
        }
        lines.insert(0, PHP_INI_MARK.to_string());
        lines.insert(1, PHP_TUNING_MARK.to_owned());
        changed = true;
    }
    changed.then(|| lines.join(eol) + eol)
}

const PHP_TUNING_MARK: &str = "; Localwi: development tuning v2";
pub const PHP_INI_SETTINGS: [(&str, &str); 16] = [
    ("memory_limit", "512M"),
    ("max_execution_time", "120"),
    ("upload_max_filesize", "128M"),
    ("post_max_size", "128M"),
    ("realpath_cache_size", "8192K"),
    ("realpath_cache_ttl", "1200"),
    ("max_input_vars", "5000"),
    ("output_buffering", "4096"),
    ("opcache.enable_cli", "1"),
    ("opcache.enable", "1"),
    ("opcache.memory_consumption", "256"),
    ("opcache.interned_strings_buffer", "32"),
    ("opcache.max_accelerated_files", "32531"),
    ("opcache.validate_timestamps", "1"),
    ("opcache.revalidate_freq", "0"),
    ("opcache.save_comments", "1"),
];

/// Make sure the PHP in `dir` has a php.ini loading its extensions, created from
/// php.ini-development if missing. Ok(Some(note)) when changed.
pub fn ensure_php_ini(dir: &Path) -> Result<Option<String>, String> {
    let ini = php_ini_path(dir);
    let mut note = Vec::new();
    if let Some(p) = ini.parent() {
        fs::create_dir_all(p).map_err(|e| format!("couldn't make {}: {e}", p.display()))?;
    }
    if !ini.exists() {
        let src = ["php.ini-development", "php.ini-production"].into_iter().find(|s| dir.join(s).is_file());
        match src {
            Some(s) => {
                fs::copy(dir.join(s), &ini).map_err(|e| format!("couldn't make php.ini: {e}"))?;
                note.push(format!("php.ini made from {s}"));
            }
            None => fs::write(&ini, if cfg!(windows) { "[PHP]\r\n" } else { "[PHP]\n" }).map_err(|e| format!("couldn't make php.ini: {e}"))?,
        }
    }
    let mut text = fs::read_to_string(&ini).map_err(|e| format!("couldn't read php.ini: {e}"))?;
    // macOS: mysqli and PDO default to Nix's /run/mysqld socket, which doesn't exist; point
    // "localhost" at Localwi's socket.
    if !cfg!(windows) && !text.contains("pdo_mysql.default_socket") {
        let s = platform::mysql_socket().display().to_string();
        text = format!(
            "{}\n; Localwi: MySQL/MariaDB's socket (DB_HOST=localhost).\nmysqli.default_socket = \"{s}\"\npdo_mysql.default_socket = \"{s}\"\n",
            text.trim_end()
        );
        fs::write(&ini, &text).map_err(|e| format!("couldn't write php.ini: {e}"))?;
    }
    let ext = dir.join("ext");
    // macOS: Nix's PHP loads extensions from its package's ini files, so php.ini gets settings only.
    let ext_dir = if cfg!(windows) { ext.display().to_string() } else { String::new() };
    if let Some(new) = php_ini_with_defaults(&text, &ext_dir, |n| cfg!(windows) && ext.join(format!("php_{n}.dll")).is_file()) {
        fs::write(&ini, new).map_err(|e| format!("couldn't write php.ini: {e}"))?;
        note.push(if cfg!(windows) {
            "its extensions folder set and the usual extensions (mysqli, pdo_mysql, curl, mbstring, gd, intl, zip, sockets, soap...) turned on".into()
        } else {
            "settings for development (memory, uploads, OPcache) added; its extensions come with it".into()
        });
    }
    Ok((!note.is_empty()).then(|| format!("PHP: {}.", note.join("; "))))
}

/// my.ini for a MySQL/MariaDB version without one: development speed settings. Port, data
/// folder and address come from the command line.
pub const MYSQL_INI: &str = "# Written by Localwi for local development (only when there was no my.ini).\r
# Port, data folder and address are set by Localwi when it starts the server; the rest is yours.\r
[mysqld]\r
character-set-server = utf8mb4\r
collation-server = utf8mb4_unicode_ci\r
max_connections = 200\r
max_allowed_packet = 256M\r
table_open_cache = 4000\r
tmp_table_size = 64M\r
max_heap_table_size = 64M\r
innodb_buffer_pool_size = 512M\r
innodb_log_buffer_size = 32M\r
# Writes go to disk about once a second instead of at every commit: much faster, and a crash\r
# loses at most the last second (fine for development).\r
innodb_flush_log_at_trx_commit = 2\r
innodb_file_per_table = 1\r
performance_schema = OFF\r
\r
[client]\r
default-character-set = utf8mb4\r
";

const DB_MARK: &str = "# Localwi: development tuning v2";
const DB_END: &str = "# End Localwi development tuning";

fn mysql_tuned(text: &str, version: &str) -> String {
    let maria = version.to_ascii_lowercase().starts_with("mariadb");
    let mut block = format!(
        "{DB_MARK}
[mysqld]
innodb_buffer_pool_size = 1G
innodb_log_buffer_size = 64M
innodb_io_capacity_max = 2000
innodb_io_capacity = 1000
innodb_flush_neighbors = 0
table_open_cache = 8000
table_definition_cache = 4000
thread_cache_size = 32
join_buffer_size = 2M
tmp_table_size = 128M
max_heap_table_size = 128M
skip-log-bin
# Enable skip-name-resolve only if account grants do not require hostnames.
"
    );
    if maria {
        block.push_str("aria_pagecache_buffer_size = 256M\n");
    } else if version_token(version).is_some_and(|v| v.starts_with("8.0.")) {
        block.push_str("innodb_buffer_pool_instances = 2\n");
    }
    let mut managed = false;
    let mut lines = Vec::new();
    for l in text.lines() {
        if l.trim() == DB_MARK && text.lines().any(|l| l.trim() == DB_END) {
            managed = true;
        }
        if !managed {
            lines.push(l);
        }
        if l.trim() == DB_END {
            managed = false;
        }
    }
    let result = format!("{}\n\n{block}{DB_END}\n", lines.join("\n").trim_end());
    if text.contains("\r\n") {
        result.replace('\n', "\r\n")
    } else {
        result
    }
}

pub fn php_worker_ports(settings: &Settings, folder: Option<&str>) -> Vec<u16> {
    let base = match folder {
        None => Some(settings.services[&ServiceKind::Php].port),
        Some(f) => settings.php_ports.get(f).copied(),
    };
    let Some(base) = base else { return vec![] };
    let mut ports = vec![base];
    if cfg!(windows) {
        let f = folder.unwrap_or("");
        ports.extend((1..4).filter_map(|i| settings.php_ports.get(&format!("{f}:worker{i}")).copied()));
    }
    ports
}

pub fn start_worker(settings: &Settings, folder: &str, port: u16) -> Result<ManagedChild, String> {
    if port_open(port) {
        return Err(format!("PHP worker port {port} is already in use."));
    }
    let exe_dir = php_dir(settings, folder).ok_or("PHP version not installed")?;
    let mut cmd = Command::new(exe_dir.join(ServiceKind::Php.def().exe));
    cmd.current_dir(&exe_dir);
    php_args(&mut cmd, &exe_dir, port);
    spawn_logged(cmd, &php_extra_log(&format!("{folder}-{port}")), "PHP worker", ServiceKind::Php)
}

// ---------------------------------------------------------------- Xdebug

/// php_ports key of a version's Xdebug php-cgi ("" is the active version).
pub fn xdebug_key(folder: &str) -> String {
    format!("{folder}:xdebug")
}

/// Where a version's Xdebug goes: its ext folder on Windows; on macOS the link to the Nix build
/// in usr/conf/php/<folder>/xdebug (Nix packages are read-only).
pub fn xdebug_install_dir(settings: &Settings, folder: &str) -> Option<PathBuf> {
    if folder.is_empty() || folder.contains(['/', '\\']) || folder.contains("..") {
        return None;
    }
    if cfg!(windows) {
        return php_dir(settings, folder).map(|d| d.join("ext"));
    }
    let vd = settings.root.join("bin").join(ServiceKind::Php.def().key).join(folder);
    vd.is_dir().then(|| own_conf_dir(ServiceKind::Php, &vd).join("xdebug"))
}

/// The installed Xdebug of a PHP version folder.
pub fn xdebug_path(settings: &Settings, folder: &str) -> Option<PathBuf> {
    let dir = xdebug_install_dir(settings, folder)?;
    if cfg!(windows) {
        let p = dir.join("php_xdebug.dll");
        p.is_file().then_some(p)
    } else {
        find_exe(&dir, "xdebug.so", 6)
    }
}

// ---------------------------------------------------------------- PHP extensions

pub fn pecl_install_dir(settings: &Settings, folder: &str, name: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        return xdebug_install_dir(settings, folder);
    }
    xdebug_install_dir(settings, folder)?.parent().map(|d| d.join(format!("ext-{name}")))
}

pub fn pecl_path(settings: &Settings, folder: &str, name: &str) -> Option<PathBuf> {
    let dir = pecl_install_dir(settings, folder, name)?;
    if cfg!(windows) {
        let p = dir.join(format!("php_{name}.dll"));
        p.is_file().then_some(p)
    } else {
        find_exe(&dir, &format!("{name}.so"), 6)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PhpExt {
    pub name: String,
    pub on: bool,
    /// One of catalog::PECL_EXTENSIONS.
    pub pecl: bool,
    /// Its file is there (false: a PECL extension to download).
    pub installed: bool,
}

pub fn php_extensions(settings: &Settings, folder: &str) -> Vec<PhpExt> {
    let Some(exe_dir) = php_dir(settings, folder) else { return Vec::new() };
    let text = fs::read_to_string(php_ini_path(&exe_dir)).unwrap_or_default();
    let mut names: Vec<String> = Vec::new();
    if cfg!(windows) {
        if let Ok(rd) = fs::read_dir(exe_dir.join("ext")) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                if let Some(name) = n.strip_prefix("php_").and_then(|n| n.strip_suffix(".dll")) {
                    if !matches!(name, "xdebug" | "opcache") {
                        names.push(name.to_string());
                    }
                }
            }
        }
    }
    for p in crate::catalog::PECL_EXTENSIONS {
        if !names.iter().any(|n| n == p) {
            names.push(p.to_string());
        }
    }
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let pecl = crate::catalog::PECL_EXTENSIONS.contains(&name.as_str());
            let installed = !pecl || pecl_path(settings, folder, &name).is_some();
            let on = installed && php_ini_ext_state(&text, &name) == Some(true);
            PhpExt { name, on, pecl, installed }
        })
        .collect()
}

pub fn set_php_extension(settings: &Settings, folder: &str, name: &str, on: bool) -> Result<bool, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("bad extension name {name}"));
    }
    let exe_dir = php_dir(settings, folder).ok_or_else(|| crate::trf!("PHP {short} isn't installed.", short = short_version(folder)))?;
    ensure_php_ini(&exe_dir)?;
    let ini = php_ini_path(&exe_dir);
    let text = fs::read_to_string(&ini).map_err(|e| format!("couldn't read php.ini: {e}"))?;
    let line = if cfg!(windows) || !on {
        format!("extension={name}")
    } else {
        let so =
            pecl_path(settings, folder, name).ok_or_else(|| crate::trf!("{name} isn't installed for PHP {short}.", name, short = short_version(folder)))?;
        format!("extension=\"{}\"", so.display())
    };
    match php_ini_toggle(&text, name, &line, on) {
        Some(new) => {
            fs::write(&ini, new).map_err(|e| format!("couldn't write php.ini: {e}"))?;
            Ok(true)
        }
        None => Ok(false),
    }
}

/// The version folder `folder` stands for (None: the active one).
fn php_folder(settings: &Settings, folder: Option<&str>) -> Option<String> {
    match folder {
        Some(f) => Some(f.to_string()),
        None => current_version(settings, ServiceKind::Php),
    }
}

/// The port of the Xdebug php-cgi for a version (None: the active one), when Xdebug requests
/// are on, that version has Xdebug and a port was assigned.
pub fn xdebug_port(settings: &Settings, folder: Option<&str>) -> Option<u16> {
    if !settings.xdebug {
        return None;
    }
    xdebug_path(settings, &php_folder(settings, folder)?)?;
    settings.php_ports.get(&xdebug_key(folder.unwrap_or(""))).copied()
}

/// php `-d` options that load Xdebug for step debugging. It connects to the IDE only when the
/// request (or command) has a trigger: XDEBUG_SESSION / XDEBUG_TRIGGER.
pub fn xdebug_args(settings: &Settings, ext: &Path) -> Vec<String> {
    [
        format!("zend_extension={}", ext.display()),
        "xdebug.mode=debug".into(),
        "xdebug.start_with_request=trigger".into(),
        "xdebug.client_host=127.0.0.1".into(),
        format!("xdebug.client_port={}", settings.xdebug_client_port),
    ]
    .into_iter()
    .flat_map(|d| ["-d".to_string(), d])
    .collect()
}

/// What a project's PHP location passes to: the variable Nginx's map sets (Xdebug pool or the
/// usual one) when its version has an Xdebug pool, else the upstream itself.
pub fn site_php_pass(settings: &Settings, site: &sites::Site) -> String {
    let up = site_php_upstream(settings, site);
    let folder = site_php_extra(settings, site).filter(|f| settings.php_ports.contains_key(f));
    if xdebug_port(settings, folder.as_deref()).is_some() {
        format!("$pass_{up}")
    } else {
        up
    }
}

/// The active version's location in nginx.conf (http://localhost).
pub fn default_php_pass(settings: &Settings) -> String {
    if xdebug_port(settings, None).is_some() {
        "$pass_php_upstream".into()
    } else {
        "php_upstream".into()
    }
}

/// One php-cgi with Xdebug loaded, for requests with a trigger.
pub fn start_php_xdebug(settings: &Settings, folder: &str, port: u16) -> Result<ManagedChild, String> {
    if port_open(port) {
        return Err(format!("PHP Xdebug port {port} is already in use."));
    }
    let exe_dir = php_dir(settings, folder).ok_or("PHP version not installed")?;
    let ext = xdebug_path(settings, folder).ok_or_else(|| format!("Xdebug isn't installed for PHP {}", short_version(folder)))?;
    let mut cmd = Command::new(exe_dir.join(ServiceKind::Php.def().exe));
    cmd.current_dir(&exe_dir);
    php_args(&mut cmd, &exe_dir, port);
    cmd.args(xdebug_args(settings, &ext));
    // A debug session holds its worker; one is enough and keeps memory low.
    if cfg!(unix) {
        cmd.env("PHP_FCGI_CHILDREN", "1");
    }
    spawn_logged(cmd, &php_extra_log(&format!("{folder}-xdebug")), &format!("PHP {} Xdebug", short_version(folder)), ServiceKind::Php)
}

/// `text` with Localwi's development settings, except in [PATH=]/[HOST=] sections.
fn php_tuned(text: &str) -> String {
    let mut lines = vec![PHP_TUNING_MARK.to_owned()];
    let mut seen = std::collections::HashSet::new();
    // Leave path- and host-specific overrides alone.
    let mut local = false;
    for l in text.lines().filter(|l| l.trim() != PHP_TUNING_MARK) {
        if l.trim_start().starts_with('[') {
            let section = l.trim_start().to_ascii_lowercase();
            local = section.starts_with("[path=") || section.starts_with("[host=");
        }
        if let Some((k, _)) = l.split_once('=') {
            if let Some(&(key, value)) = PHP_INI_SETTINGS.iter().find(|(key, _)| !local && k.trim().eq_ignore_ascii_case(key)) {
                seen.insert(key);
                lines.push(format!("{key} = {value}"));
                continue;
            }
        }
        lines.push(l.to_owned());
    }
    if seen.len() < PHP_INI_SETTINGS.len() {
        lines.splice(1..1, PHP_INI_SETTINGS.iter().filter(|(k, _)| !seen.contains(k)).map(|(k, v)| format!("{k} = {v}")));
    }
    let sep = if text.contains("\r\n") { "\r\n" } else { "\n" };
    lines.join(sep) + sep
}

fn install_tuning(path: &Path, previous: &str, next: &str, validate: Option<(&Path, bool)>) -> Result<(), String> {
    use std::io::Write;
    if previous == next && path.exists() {
        return Ok(());
    }
    let candidate = path.with_extension(format!("ini.{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&candidate).map_err(|e| e.to_string())?;
    let result = (|| {
        file.write_all(next.as_bytes()).and_then(|_| file.sync_all()).map_err(|e| e.to_string())?;
        drop(file);
        if let Some((exe, maria)) = validate {
            let mut cmd = Command::new(exe);
            cmd.arg(format!("--defaults-file={}", candidate.display()));
            if maria {
                cmd.args(["--verbose", "--help"]);
            } else {
                cmd.arg("--validate-config");
            }
            capture(cmd, Duration::from_secs(20))?;
        }
        if path.exists() {
            if fs::read_to_string(path).map_err(|e| e.to_string())? != previous {
                return Err("Configuration changed on disk; reload it first.".into());
            }
            fs::copy(path, path.with_extension("ini.bak")).map_err(|e| e.to_string())?;
        }
        fs::rename(&candidate, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(candidate);
    }
    result
}

pub fn apply_tuning(settings: &Settings, kind: ServiceKind, path: &Path, previous: &str) -> Result<(), String> {
    if kind == ServiceKind::Php {
        return install_tuning(path, previous, &php_tuned(previous), None);
    }
    let version = current_version(settings, kind).ok_or("Missing database version")?;
    let exe = exe_path(settings, kind).ok_or("Missing database server")?;
    install_tuning(path, previous, &mysql_tuned(previous, &version), Some((&exe, version.to_ascii_lowercase().starts_with("mariadb"))))
}

/// Appended once to postgresql.conf (later lines win).
pub const POSTGRES_CONF: &str = "\r
# Localwi: settings for speed on a development machine, added once. Change them here.\r
shared_buffers = 256MB\r
effective_cache_size = 1GB\r
work_mem = 16MB\r
maintenance_work_mem = 128MB\r
wal_buffers = 16MB\r
checkpoint_completion_target = 0.9\r
random_page_cost = 1.1\r
# A crash may lose the last moments of commits, never corrupts: fine for development.\r
synchronous_commit = off\r
";

/// Appended once to redis.conf: free deleted, expired and evicted keys in the background (Redis 4+).
pub const REDIS_CONF: &str = "\r
# Localwi: free deleted, expired and evicted keys in the background, added once.\r
lazyfree-lazy-eviction yes\r
lazyfree-lazy-expire yes\r
lazyfree-lazy-server-del yes\r
";

/// Turn \r\n text into this system's line ends.
fn native_eol(text: &str) -> std::borrow::Cow<'_, str> {
    if cfg!(windows) {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n"))
    }
}

/// Append `block` once (it starts with its own marker line).
fn append_once(path: &Path, block: &str) -> Result<bool, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    let mark = block.trim_start().lines().next().unwrap_or("").trim();
    if mark.is_empty() || text.lines().any(|l| l.trim() == mark) {
        return Ok(false);
    }
    let sep = if text.is_empty() || text.ends_with('\n') {
        ""
    } else if cfg!(windows) {
        "\r\n"
    } else {
        "\n"
    };
    fs::write(path, format!("{text}{sep}{}", native_eol(block))).map_err(|e| format!("couldn't write {}: {e}", path.display()))?;
    Ok(true)
}

/// Performance settings, applied once: my.ini when missing, a block at the end of
/// postgresql.conf and redis.conf. Ok(Some(note)) when something was done.
pub fn ensure_performance_config(settings: &Settings, kind: ServiceKind) -> Result<Option<String>, String> {
    let name = display_name(settings, kind);
    match kind {
        ServiceKind::MySql => {
            let Some(dir) = version_dir(settings, kind) else { return Ok(None) };
            let ini = own_conf_dir(kind, &dir).join("my.ini");
            if ini.exists() {
                return Ok(None);
            }
            if let Some(p) = ini.parent() {
                fs::create_dir_all(p).map_err(|e| format!("couldn't make {}: {e}", p.display()))?;
            }
            apply_tuning(settings, kind, &ini, &native_eol(MYSQL_INI))?;
            Ok(Some(format!("{name}: my.ini written with settings for speed (Config file tab).")))
        }
        ServiceKind::PostgreSql => {
            let conf = settings.data_dir.join("postgresql").join("postgresql.conf");
            if !conf.is_file() {
                return Ok(None);
            }
            Ok(append_once(&conf, POSTGRES_CONF)?.then(|| format!("{name}: settings for speed added to postgresql.conf.")))
        }
        ServiceKind::Redis => {
            // macOS: the package has no redis.conf; Localwi keeps its own.
            if !cfg!(windows) && config_path(settings, kind).is_none() {
                if let Some(dir) = version_dir(settings, kind) {
                    let own = own_conf_dir(kind, &dir).join(kind.def().config);
                    if let Some(p) = own.parent() {
                        fs::create_dir_all(p).map_err(|e| format!("couldn't make {}: {e}", p.display()))?;
                    }
                    fs::write(&own, "# Localwi's redis.conf: port, address and data folder come from Localwi.\n")
                        .map_err(|e| format!("couldn't write {}: {e}", own.display()))?;
                }
            }
            let Some(conf) = config_path(settings, kind) else { return Ok(None) };
            Ok(append_once(&conf, REDIS_CONF)?.then(|| format!("{name}: settings for speed added to redis.conf.")))
        }
        _ => Ok(None),
    }
}

/// Windows Redis builds (msys2/cygwin) read "C:\x\redis.conf" as relative to their own root.
/// Pass a bare name for a file in the working folder, else forward slashes (C:/x/redis.conf).
fn redis_path_arg(conf: &Path, cwd: &Path) -> String {
    if !cfg!(windows) {
        return conf.display().to_string();
    }
    match conf.strip_prefix(cwd) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string().replace('\\', "/"),
        _ => conf.display().to_string().replace('\\', "/"),
    }
}

/// `taskkill /f /t /PID`: the process and its children.
#[cfg(windows)]
pub fn kill_tree(child: &mut Child) {
    let mut c = crate::services::system_cmd("taskkill");
    c.args(["/f", "/t", "/PID", &child.id().to_string()]);
    c.stdout(Stdio::null()).stderr(Stdio::null());
    hide_window(&mut c);
    let _ = c.status();
    let _ = child.kill();
    let _ = child.wait();
}

/// The process group: asked first, forced after a few seconds.
#[cfg(not(windows))]
pub fn kill_tree(child: &mut Child) {
    platform::end_tree(child, platform::Ask::Terminate, Duration::from_secs(4));
}

/// Nginx is asked to stop first, then the process is ended.
pub fn stop(settings: &Settings, kind: ServiceKind, child: Option<&mut Child>) {
    if kind == ServiceKind::Nginx {
        let _ = nginx_signal(settings, "stop");
        std::thread::sleep(Duration::from_millis(10));
    }
    if let Some(child) = child {
        // PostgreSQL's quick clean stop is SIGINT; SIGTERM waits for clients to leave.
        #[cfg(not(windows))]
        if kind == ServiceKind::PostgreSql {
            platform::end_tree(child, platform::Ask::Interrupt, Duration::from_secs(6));
            return;
        }
        kill_tree(child);
    }
}

/// Explorer, or Finder on macOS.
pub fn open_target(target: &str) {
    #[cfg(windows)]
    let _ = crate::services::system_cmd("explorer").arg(target).spawn();
    #[cfg(not(windows))]
    platform::open(target);
}

pub fn open_url(url: &str) {
    #[cfg(windows)]
    let _ = crate::services::system_cmd("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    #[cfg(not(windows))]
    platform::open(url);
}

/// Notepad, or the default text editor on macOS.
pub fn edit_file(path: &Path) {
    #[cfg(windows)]
    let _ = crate::services::system_cmd("notepad").arg(path).spawn();
    #[cfg(not(windows))]
    platform::open_text(path);
}

pub fn name_is_valid(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|c| matches!(c, b'-' | b'.' | b'0'..=b'9' | b'A'..=b'Z' | b'_' | b'a'..=b'z'))
}

/// A hostname pattern such as "{name}.test".
pub fn check_hostname_format(fmt: &str) -> Result<(), String> {
    if !fmt.contains("{name}") {
        return Err(crate::i18n::tr("Wrong format! Must have project name pattern {name}.xxx!"));
    }
    let sample = fmt.replace("{name}", "x");
    if !name_is_valid(&sample) {
        return Err(crate::i18n::tr("Wrong format! Not a valid hostname!"));
    }
    Ok(())
}

pub fn service_log(kind: ServiceKind) -> PathBuf {
    app_data_dir().join("logs").join(format!("{}.log", kind.def().key))
}

/// Newest kinds first.
pub fn log_files(settings: &Settings, kind: ServiceKind) -> Vec<PathBuf> {
    let mut out = vec![service_log(kind)];
    match kind {
        ServiceKind::Nginx => {
            out.insert(0, sites::nginx_prefix().join("logs").join("error.log"));
            out.push(sites::nginx_prefix().join("logs").join("access.log"));
        }
        ServiceKind::MySql => {
            let ver = current_version(settings, kind).unwrap_or_default();
            if let Some(d) = mysql_data_dir(settings, &ver) {
                if let Ok(rd) = fs::read_dir(d) {
                    for e in rd.flatten() {
                        if e.path().extension().is_some_and(|x| x == "err" || x == "log") {
                            out.push(e.path());
                        }
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// Reads at most the last 256 KiB.
pub fn tail(path: &Path, max_lines: usize) -> Result<String, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = fs::File::open(path).map_err(|_| crate::i18n::tr("The log file does not exist"))?;
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(256 * 1024);
    f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&buf);
    let lines: Vec<&str> = text.lines().collect();
    let from = lines.len().saturating_sub(max_lines);
    Ok(lines[from..].join(
        "
",
    ))
}

/// In side-menu order.
pub const CATEGORIES: [(&str, &[ServiceKind]); 6] = [
    ("Webservice", &[ServiceKind::Nginx]),
    (crate::i18n::mark("Languages"), &[ServiceKind::Php]),
    ("Databases", &[ServiceKind::MySql, ServiceKind::PostgreSql, ServiceKind::MongoDb]),
    (crate::i18n::mark("Cache"), &[ServiceKind::Redis, ServiceKind::Memcached]),
    (crate::i18n::mark("Email"), &[ServiceKind::Mailpit]),
    (crate::i18n::mark("Storage"), &[ServiceKind::RustFs]),
];

impl ServiceKind {
    pub fn about(self) -> &'static str {
        match self {
            ServiceKind::Nginx => crate::i18n::trs("Webservice: serves your projects at their addresses."),
            ServiceKind::Php => crate::i18n::trs("PHP, run for Nginx as FastCGI."),
            ServiceKind::MySql => crate::i18n::trs("MySQL or MariaDB database server."),
            ServiceKind::PostgreSql => crate::i18n::trs("PostgreSQL database server."),
            ServiceKind::MongoDb => crate::i18n::trs("MongoDB document database."),
            ServiceKind::Redis => crate::i18n::trs("Redis in-memory store, for cache and queues."),
            ServiceKind::Memcached => crate::i18n::trs("Memcached in-memory cache."),
            ServiceKind::Mailpit => crate::i18n::trs("Catches the mail your apps send, with a web inbox."),
            ServiceKind::RustFs => crate::i18n::trs("S3-compatible object storage with a web console."),
        }
    }
}

/// The MySQL slot says MariaDB when a MariaDB version is in use.
pub fn display_name(settings: &Settings, kind: ServiceKind) -> String {
    if kind == ServiceKind::MySql && current_version(settings, kind).is_some_and(|v| v.to_lowercase().starts_with("mariadb")) {
        return "MariaDB".into();
    }
    kind.def().name.to_string()
}

// ---------------------------------------------------------------- kill

#[cfg(windows)]
fn run_text(mut c: Command) -> String {
    hide_window(&mut c);
    c.output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default()
}

/// From GetExtendedTcpTable, so it doesn't depend on netstat's text or language.
#[cfg(windows)]
pub fn port_owners(port: u16) -> Vec<u32> {
    let mut out = Vec::new();
    for (p, pid) in tcp_listeners() {
        if p == port && pid != 0 && !out.contains(&pid) {
            out.push(pid);
        }
    }
    out
}

/// (port, pid) of every listening TCP socket.
#[cfg(windows)]
pub(crate) fn tcp_listeners() -> Vec<(u16, u32)> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, TCP_TABLE_OWNER_PID_LISTENER};
    // (address family, row size, local port offset, PID offset)
    const FAMILIES: [(u32, usize, usize, usize); 2] = [(2, 24, 8, 20), (23, 56, 20, 52)];
    let mut out = Vec::new();
    for (af, row, port_at, pid_at) in FAMILIES {
        let mut size = 0u32;
        unsafe { GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0, af, TCP_TABLE_OWNER_PID_LISTENER, 0) };
        if size == 0 {
            continue;
        }
        // Room for a listener that appears between the two calls.
        size += 4096;
        let mut buf = vec![0u32; (size as usize).div_ceil(4)];
        if unsafe { GetExtendedTcpTable(buf.as_mut_ptr().cast(), &mut size, 0, af, TCP_TABLE_OWNER_PID_LISTENER, 0) } != 0 {
            continue;
        }
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, buf.len() * 4) };
        let u32_at = |o: usize| u32::from_ne_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
        let count = u32_at(0) as usize;
        for i in 0..count {
            let base = 4 + i * row;
            if base + row > bytes.len() {
                break;
            }
            // Port in network byte order, low 16 bits.
            let p = u16::from_be((u32_at(base + port_at) & 0xffff) as u16);
            out.push((p, u32_at(base + pid_at)));
        }
    }
    out
}

/// From `lsof`.
#[cfg(not(windows))]
pub fn port_owners(port: u16) -> Vec<u32> {
    let mut out = Vec::new();
    for (p, pid) in platform::tcp_listeners() {
        if p == port && pid != 0 && !out.contains(&pid) {
            out.push(pid);
        }
    }
    out
}

#[cfg(not(windows))]
pub fn pids_by_image(exe: &str) -> Vec<u32> {
    platform::pids_named(exe)
}

/// "" when it's gone.
#[cfg(not(windows))]
pub fn process_name(pid: u32) -> String {
    platform::process_name(pid)
}

/// Asked first, then forced.
#[cfg(not(windows))]
pub fn kill_pid(pid: u32) -> bool {
    platform::end_pid(pid)
}

#[cfg(windows)]
pub fn pids_by_image(exe: &str) -> Vec<u32> {
    let mut c = crate::services::system_cmd("tasklist");
    c.args(["/FI", &format!("IMAGENAME eq {exe}"), "/FO", "CSV", "/NH"]);
    run_text(c)
        .lines()
        .filter_map(|l| {
            let cols: Vec<&str> = l.split("\",\"").collect();
            cols.get(1).and_then(|p| p.trim_matches('"').parse::<u32>().ok())
        })
        .collect()
}

/// "" when it's gone.
#[cfg(windows)]
pub fn process_name(pid: u32) -> String {
    let mut c = crate::services::system_cmd("tasklist");
    c.args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]);
    run_text(c)
        .lines()
        .next()
        .and_then(|l| l.split("\",\"").next())
        .map(|n| n.trim_matches('"').to_string())
        .filter(|n| !n.starts_with("INFO:"))
        .unwrap_or_default()
}

#[cfg(windows)]
pub fn kill_pid(pid: u32) -> bool {
    let mut c = crate::services::system_cmd("taskkill");
    c.args(["/f", "/t", "/PID", &pid.to_string()]);
    c.stdout(Stdio::null()).stderr(Stdio::null());
    hide_window(&mut c);
    c.status().map(|s| s.success()).unwrap_or(false)
}

#[cfg(test)]
mod start_args_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn worker_ports_preserve_old_assignments_and_avoid_reserved_ports() {
        let mut settings = Settings::from_ini(PathBuf::from("test"), &Default::default());
        settings.services.get_mut(&ServiceKind::Php).unwrap().port = u16::MAX;
        settings.php_ports.insert("older".into(), 60321);
        let folders = ["older".to_string()].into_iter().collect();
        assign_php_ports(&mut settings, &folders, &[1025, 1026]);
        let active = php_worker_ports(&settings, None);
        let older = php_worker_ports(&settings, Some("older"));
        assert_eq!((active[0], older[0]), (u16::MAX, 60321));
        let ports: std::collections::HashSet<_> = active.into_iter().chain(older).collect();
        assert_eq!(ports.len(), 8);
        assert!(!ports.contains(&1025) && !ports.contains(&1026));
        assert!(!assign_php_ports(&mut settings, &folders, &[1025, 1026]));
    }

    #[test]
    fn openssl_env_points_at_the_versions_own_config() {
        let tmp = std::env::temp_dir().join(format!("localwi-openssl-{}", std::process::id()));
        let ssl = tmp.join("extras").join("ssl");
        fs::create_dir_all(&ssl).unwrap();
        assert!(openssl_env_in(&tmp).is_empty());
        fs::write(ssl.join("openssl.cnf"), "").unwrap();
        assert_eq!(openssl_env_in(&tmp), vec![("OPENSSL_CONF", ssl.join("openssl.cnf"))]);
        fs::write(ssl.join("legacy.dll"), "").unwrap();
        assert_eq!(openssl_env_in(&tmp)[1], ("OPENSSL_MODULES", ssl.clone()));
        let _ = fs::remove_dir_all(&tmp);
    }

    /// Needs a PHP in C:\localwi: Localwi's php.ini makes php.exe load mysqli, pdo_mysql, mbstring
    /// and opcache. Run with: cargo test -- --ignored
    #[test]
    #[ignore]
    fn php_ini_loads_extensions_for_real() {
        let Some(dir) = fs::read_dir(r"C:\localwi\bin\php").ok().and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.join("php.exe").is_file())) else {
            return;
        };
        let src = dir.join("php.ini-development");
        let tmp = std::env::temp_dir().join(format!("localwi-phpini-{}", std::process::id()));
        fs::create_dir_all(&tmp).unwrap();
        let ini = tmp.join("php.ini");
        fs::copy(&src, &ini).unwrap();
        let ext = dir.join("ext");
        let text = fs::read_to_string(&ini).unwrap();
        let new = php_ini_with_defaults(&text, &ext.display().to_string(), |n| ext.join(format!("php_{n}.dll")).is_file()).unwrap();
        fs::write(&ini, new).unwrap();
        let out = Command::new(dir.join("php.exe")).arg("-c").arg(&ini).arg("-m").output().unwrap();
        let mods = String::from_utf8_lossy(&out.stdout).to_lowercase();
        let errs = String::from_utf8_lossy(&out.stderr).to_string();
        let key = Command::new(dir.join("php.exe"))
            .arg("-c")
            .arg(&ini)
            .args(["-r", "var_dump(openssl_pkey_new() !== false);"])
            .env_remove("OPENSSL_CONF")
            .envs(php_openssl_env(&dir))
            .output()
            .unwrap();
        let _ = fs::remove_dir_all(&tmp);
        let key_out = String::from_utf8_lossy(&key.stdout);
        assert!(key_out.contains("bool(true)"), "openssl_pkey_new failed:\n{key_out}{}", String::from_utf8_lossy(&key.stderr));
        for m in [
            "mysqli",
            "pdo_mysql",
            "mbstring",
            "curl",
            "openssl",
            "intl",
            "gd",
            "zip",
            "sockets",
            "soap",
            "xsl",
            "gmp",
            "bz2",
            "ftp",
            "gettext",
            "zend opcache",
        ] {
            assert!(mods.contains(m), "{m} not loaded:\n{mods}\n{errs}");
        }
        assert!(!mods.contains("warning") && !errs.to_lowercase().contains("warning"), "{mods}{errs}");
    }

    #[test]
    fn tuning_is_stable_and_preserves_local_overrides() {
        let text = "[PHP]\r\nmemory_limit = 2G\r\nrealpath_cache_size = 4096K\r\n[HOST=demo.test]\r\nrealpath_cache_size=100K\r\n";
        let tuned = php_tuned(text);
        assert!(tuned.contains("memory_limit = 512M\r\n") && tuned.contains("realpath_cache_size = 8192K\r\n"));
        assert!(tuned.ends_with("[HOST=demo.test]\r\nrealpath_cache_size=100K\r\n"));
        assert_eq!(php_tuned(&tuned), tuned);
        for (version, aria, instances) in [("mariadb-10.11.10", true, false), ("mysql-8.0.40", false, true), ("mysql-8.4.3", false, false)] {
            let next = mysql_tuned(MYSQL_INI, version);
            assert_eq!(next.contains("aria_pagecache"), aria);
            assert_eq!(next.contains("buffer_pool_instances"), instances);
            assert_eq!(mysql_tuned(&next, version), next);
        }
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the locally installed MariaDB binary"]
    fn mariadb_accepts_generated_tuning() {
        let base = Path::new(r"C:\localwi\bin\mysql");
        let dir = fs::read_dir(base).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with("mariadb")).unwrap().path();
        let tmp = std::env::temp_dir().join(format!("db-tuning-{}", std::process::id()));
        fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("my.ini");
        fs::write(&path, MYSQL_INI).unwrap();
        let tuned = mysql_tuned(MYSQL_INI, "mariadb");
        let result = install_tuning(&path, MYSQL_INI, &tuned, Some((&dir.join("bin/mysqld.exe"), true)));
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(fs::read_to_string(path.with_extension("ini.bak")).unwrap(), MYSQL_INI);
        assert_eq!(fs::read_to_string(path).unwrap(), tuned);
        fs::remove_dir_all(tmp).unwrap();
    }

    #[test]
    fn config_blocks_are_added_once() {
        let tmp = std::env::temp_dir().join(format!("localwi-conf-test-{}", std::process::id()));
        fs::create_dir_all(&tmp).unwrap();
        let f = tmp.join("redis.conf");
        fs::write(&f, "port 6379").unwrap();
        assert!(append_once(&f, REDIS_CONF).unwrap());
        assert!(!append_once(&f, REDIS_CONF).unwrap());
        let text = fs::read_to_string(&f).unwrap();
        let eol = if cfg!(windows) { "\r\n" } else { "\n" };
        assert!(text.starts_with(&format!("port 6379{eol}{eol}# Localwi:")), "{text:?}");
        assert_eq!(text.matches("lazyfree-lazy-expire yes").count(), 1);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn php_ini_defaults_once() {
        let dev = "[PHP]\r\n;extension_dir = \"./\"\r\n; On windows:\r\n;extension_dir = \"ext\"\r\n;extension=curl\r\n;extension=mbstring\r\n;extension=exif      ; Must be after mbstring\r\n;extension=mysqli\r\n;extension=ldap\r\n";
        let have = |n: &str| n != "gd";
        let once = php_ini_with_defaults(dev, r"C:\l\php\ext", have).unwrap();
        let lines: Vec<&str> = once.lines().collect();
        assert_eq!(lines[0], PHP_INI_MARK);
        assert!(once.contains("\r\nextension_dir = \"C:\\l\\php\\ext\"\r\n"));
        assert!(once.contains("\r\nextension=curl\r\n") && once.contains("\r\nextension=mysqli\r\n"));
        assert!(once.contains("\r\nextension=exif      ; Must be after mbstring\r\n"));
        assert!(once.contains("\r\n;extension=ldap\r\n"), "not a default: stays off");
        assert!(!once.contains("extension=gd"), "no DLL: not added");
        assert!(once.contains("\r\nextension=pdo_mysql\r\n"), "missing line: added");
        assert!(once.contains("\r\nextension=sockets\r\n"), "missing line: added");
        let pos = |s: &str| lines.iter().position(|l| *l == s).unwrap();
        assert!(pos("extension=mbstring") < pos("extension=exif      ; Must be after mbstring"));
        // Second run changes nothing, and an extension turned off stays off.
        assert_eq!(php_ini_with_defaults(&once, r"C:\l\php\ext", have), None);
        let off = once.replace("\r\nextension=mysqli\r\n", "\r\n;extension=mysqli\r\n");
        assert_eq!(php_ini_with_defaults(&off, r"C:\l\php\ext", have), None);
    }

    #[test]
    fn php_ini_turns_extensions_on_and_off() {
        let ini = "[PHP]\r\nextension=curl\r\n;extension=ldap\r\nextension=php_gd.dll\r\nmemory_limit = 512M\r\n";
        assert_eq!(php_ini_ext_state(ini, "curl"), Some(true));
        assert_eq!(php_ini_ext_state(ini, "ldap"), Some(false));
        assert_eq!(php_ini_ext_state(ini, "gd"), Some(true));
        assert_eq!(php_ini_ext_state(ini, "redis"), None);
        // Already in that state: nothing to write.
        assert_eq!(php_ini_toggle(ini, "curl", "extension=curl", true), None);
        assert_eq!(php_ini_toggle(ini, "ldap", "extension=ldap", false), None);
        assert_eq!(php_ini_toggle(ini, "redis", "extension=redis", false), None);
        let on = php_ini_toggle(ini, "ldap", "extension=ldap", true).unwrap();
        assert!(on.contains("\r\nextension=curl\r\nextension=ldap\r\n"), "{on:?}");
        let added = php_ini_toggle(ini, "redis", "extension=redis", true).unwrap();
        assert!(added.contains("\r\nextension=php_gd.dll\r\nextension=redis\r\nmemory_limit"), "{added:?}");
        let off = php_ini_toggle(ini, "gd", "extension=gd", false).unwrap();
        assert!(off.contains("\r\n;extension=php_gd.dll\r\n") && php_ini_ext_state(&off, "gd") == Some(false), "{off:?}");
        let mac = "[PHP]\n";
        let so = "extension=\"/Users/x/Library/localwi/conf/php/php-8.4/ext-redis/lib/php/extensions/redis.so\"";
        let m = php_ini_toggle(mac, "redis", so, true).unwrap();
        assert_eq!(php_ini_ext_state(&m, "redis"), Some(true));
        assert_eq!(php_ini_ext_state(&m, "redisx"), None);
        assert_eq!(php_ini_ext_state(&php_ini_toggle(&m, "redis", so, false).unwrap(), "redis"), Some(false));
    }

    /// Windows only: the msys2 builds of Redis.
    #[cfg(windows)]
    #[test]
    fn redis_gets_a_path_msys_can_read() {
        let cwd = Path::new(r"C:\localwi\bin\redis\Redis-7.4.2-Windows-x64-msys2");
        assert_eq!(redis_path_arg(&cwd.join("redis.conf"), cwd), "redis.conf");
        assert_eq!(redis_path_arg(&cwd.join("conf").join("redis.conf"), cwd), "conf/redis.conf");
        assert_eq!(redis_path_arg(Path::new(r"D:\etc\redis.conf"), cwd), "D:/etc/redis.conf");
    }

    #[test]
    fn database_data_folders() {
        let tmp = std::env::temp_dir().join(format!("localwi-datadir-test-{}", std::process::id()));
        let mut s = Settings::from_ini(tmp.clone(), &Default::default());
        s.data_dir = tmp.join("data");
        assert_eq!(mysql_data_target(&s, "mariadb-11.8.9-winx64"), Some(tmp.join("data").join("mariadb-11.8")));
        assert_eq!(mysql_data_target(&s, "mysql-8.4.3-winx64"), Some(tmp.join("data").join("mysql-8")));
        assert_eq!(mysql_data_dir(&s, "mysql-8.4.3-winx64"), None);
        fs::create_dir_all(tmp.join("data").join("mysql-8")).unwrap();
        assert_eq!(mysql_data_dir(&s, "mysql-8.4.3-winx64"), Some(tmp.join("data").join("mysql-8")));
        let _ = fs::remove_dir_all(&tmp);
    }

    /// The folder of an install or a removal in progress isn't a version.
    #[test]
    fn versions_skip_work_folders() {
        let tmp = std::env::temp_dir().join(format!("localwi-versions-test-{}", std::process::id()));
        let s = Settings::from_ini(tmp.clone(), &Default::default());
        for f in ["php-8.3.1", "php-8.4.2", ".localwi-remove-php-8.5.0", ".localwi-unpack-php-8.5.1"] {
            fs::create_dir_all(tmp.join("bin").join("php").join(f)).unwrap();
        }
        assert_eq!(versions(&s, ServiceKind::Php), ["php-8.3.1", "php-8.4.2"]);
        assert_eq!(current_version(&s, ServiceKind::Php).as_deref(), Some("php-8.4.2"));
        let _ = fs::remove_dir_all(&tmp);
    }
}

#[cfg(test)]
mod kill_lookup_tests {
    use super::*;

    #[test]
    fn error_line_skips_warnings_and_hints() {
        let git = "warning: in the working copy of 'a.php', LF will be replaced by CRLF\nThe following paths are ignored by one of your .gitignore files:\nwp-content/upgrade\nhint: Use -f";
        assert_eq!(error_line(git), "The following paths are ignored by one of your .gitignore files:");
        assert_eq!(error_line("hint: x\nwarning: only this\n"), "warning: only this");
        assert_eq!(error_line(""), "it failed");
    }

    #[test]
    fn listening_port_is_seen_without_connecting() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(port_open(port));
        assert!(port_owners(port).contains(&std::process::id()));
        drop(l);
        // macOS reads lsof at most once a second.
        if !cfg!(windows) {
            std::thread::sleep(Duration::from_millis(1100));
        }
        assert!(!port_open(port));
    }
    /// Read-only: finds who listens on port 80 and the nginx processes.
    #[test]
    fn finds_processes() {
        let owners = port_owners(80);
        let names: Vec<String> = owners.iter().map(|p| process_name(*p)).collect();
        let nginx = pids_by_image("nginx.exe");
        println!("port 80: {owners:?} {names:?}; nginx.exe: {nginx:?}");
        if !owners.is_empty() {
            assert!(names.iter().any(|n| !n.is_empty()));
        }
    }
}

/// Localwi's password for the current MySQL/MariaDB or PostgreSQL data folder, if any.
pub fn db_password_for(settings: &Settings, kind: ServiceKind) -> Option<String> {
    let dir = match kind {
        ServiceKind::MySql => mysql_data_dir(settings, &current_version(settings, kind)?)?,
        ServiceKind::PostgreSql => settings.data_dir.join("postgresql"),
        _ => return None,
    };
    crate::settings::db_password(&dir)
}

/// How a `run_piped` program ended.
pub enum Ended {
    /// Exit status: success or not.
    Exited(bool),
    /// Killed at the time limit.
    TimedOut,
    /// Killed (with its children) because `cancelled` said so.
    Cancelled,
    /// Waiting for it failed.
    Lost(String),
}

/// What a `run_piped` program printed and how it ended.
pub struct Piped {
    pub ended: Ended,
    pub stdout: String,
    pub stderr: String,
}

/// Run with a time limit, polling `cancelled`. Pipes are read on threads so large output can't
/// stall it. Err when it couldn't start.
pub fn run_piped(mut c: Command, limit: Duration, cancelled: &dyn Fn() -> bool) -> Result<Piped, String> {
    use std::process::Stdio;
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    hide_window(&mut c);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_t = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = std::io::Read::read_to_string(p, &mut s);
        }
        s
    });
    let err_t = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = std::io::Read::read_to_string(p, &mut s);
        }
        s
    });
    let start = std::time::Instant::now();
    let ended = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Ended::Exited(s.success()),
            Ok(None) if cancelled() => {
                kill_tree(&mut child);
                break Ended::Cancelled;
            }
            Ok(None) if start.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                break Ended::TimedOut;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(e) => break Ended::Lost(e.to_string()),
        }
    };
    Ok(Piped { ended, stdout: out_t.join().unwrap_or_default(), stderr: err_t.join().unwrap_or_default() })
}

/// Run with a time limit: Ok(stdout) on exit 0, else Err(first stderr line).
pub fn capture(c: Command, limit: Duration) -> Result<String, String> {
    let p = run_piped(c, limit, &|| false)?;
    match p.ended {
        Ended::Exited(true) => Ok(p.stdout),
        Ended::Exited(false) => Err(error_line(&p.stderr)),
        Ended::TimedOut | Ended::Cancelled => Err("It didn't finish in time.".into()),
        Ended::Lost(e) => Err(e),
    }
}

pub fn error_line(stderr: &str) -> String {
    let lines = || stderr.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("hint:"));
    lines().find(|l| !l.starts_with("warning:")).or_else(|| lines().next()).unwrap_or("it failed").to_string()
}

/// Relative PATH entries (such as ".") are skipped.
pub fn find_on_path(file: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).filter(|d| d.is_absolute()).map(|d| d.join(file)).find(|p| p.is_file())
}

/// Add to HKCU\Environment Path, keeping other entries as written (%USERPROFILE%\...), and
/// notify running programs. Ok(false) when already there.
#[cfg(windows)]
pub fn add_to_user_path(dir: &Path) -> Result<bool, String> {
    change_user_path(dir, "$parts + $d")
}

/// Like `add_to_user_path`, but first, so the PATH shims win.
#[cfg(windows)]
pub fn add_to_user_path_first(dir: &Path) -> Result<bool, String> {
    change_user_path(dir, "@($d) + $parts")
}

/// Ok(true) when it was there.
#[cfg(windows)]
pub fn remove_from_user_path(dir: &Path) -> Result<bool, String> {
    let d = dir.display().to_string().replace('\'', "''");
    let script = format!(
        r#"$k = 'HKCU:\Environment'; $d = '{d}'
$cur = (Get-Item $k).GetValue('Path', '', 'DoNotExpandEnvironmentNames')
$parts = @($cur -split ';' | Where-Object {{ $_ -ne '' }})
$keep = @($parts | Where-Object {{ $_.TrimEnd('\') -ine $d.TrimEnd('\') }})
if ($keep.Count -eq $parts.Count) {{ 'absent'; exit 0 }}
New-ItemProperty -Path $k -Name Path -PropertyType ExpandString -Value ($keep -join ';') -Force | Out-Null
'removed'"#
    );
    let changed = run_ps(&script)? == "removed";
    if changed {
        broadcast_environment();
    }
    Ok(changed)
}

/// `join` is the PowerShell list.
#[cfg(windows)]
fn change_user_path(dir: &Path, join: &str) -> Result<bool, String> {
    let d = dir.display().to_string().replace('\'', "''");
    let script = format!(
        r#"$k = 'HKCU:\Environment'; $d = '{d}'
$cur = (Get-Item $k).GetValue('Path', '', 'DoNotExpandEnvironmentNames')
$parts = @($cur -split ';' | Where-Object {{ $_ -ne '' }})
if ($parts | Where-Object {{ $_.TrimEnd('\') -ieq $d.TrimEnd('\') }}) {{ 'present'; exit 0 }}
New-ItemProperty -Path $k -Name Path -PropertyType ExpandString -Value (({join}) -join ';') -Force | Out-Null
'added'"#
    );
    let added = run_ps(&script)? == "added";
    if added {
        broadcast_environment();
    }
    Ok(added)
}

#[cfg(windows)]
fn run_ps(script: &str) -> Result<String, String> {
    let mut c = system_cmd("powershell");
    c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encode_ps(script)]);
    capture(c, Duration::from_secs(30)).map(|o| o.trim().to_string())
}

/// macOS: Localwi's PATH block in ~/.zprofile and ~/.bash_profile.
#[cfg(not(windows))]
pub fn add_to_user_path(dir: &Path) -> Result<bool, String> {
    platform::profile_add(dir, false)
}
#[cfg(not(windows))]
pub fn add_to_user_path_first(dir: &Path) -> Result<bool, String> {
    platform::profile_add(dir, true)
}
#[cfg(not(windows))]
pub fn remove_from_user_path(dir: &Path) -> Result<bool, String> {
    platform::profile_remove(dir)
}

/// Broadcast "Environment" so Explorer and new terminals reread PATH.
#[cfg(windows)]
fn broadcast_environment() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};
    let what: Vec<u16> = "Environment\0".encode_utf16().collect();
    let mut result: usize = 0;
    // SAFETY: the NUL-terminated string outlives the call.
    unsafe {
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, what.as_ptr() as isize, SMTO_ABORTIFHUNG, 3000, &mut result);
    }
}

/// For powershell -EncodedCommand: UTF-16LE, base64.
#[cfg(windows)]
fn encode_ps(script: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 4);
    for ch in bytes.chunks(3) {
        let n = (u32::from(ch[0]) << 16) | (u32::from(*ch.get(1).unwrap_or(&0)) << 8) | u32::from(*ch.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= ch.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(all(test, windows))]
mod path_tests {
    #[test]
    fn powershell_encoding() {
        // [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes('dir'))
        assert_eq!(super::encode_ps("dir"), "ZABpAHIA");
        assert_eq!(super::encode_ps("ab"), "YQBiAA==");
    }
}
