//! usr\localwi.ini. Localwi is portable: everything lives in its folder, and paths inside it are
//! stored relative, so the folder can be moved.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::services::{ServiceKind, ALL_SERVICES};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum McpAccess {
    Off,
    #[default]
    Read,
    Control,
    Projects,
}

impl McpAccess {
    pub const ALL: [McpAccess; 4] = [McpAccess::Off, McpAccess::Read, McpAccess::Control, McpAccess::Projects];

    pub fn key(self) -> &'static str {
        match self {
            McpAccess::Off => "off",
            McpAccess::Read => "read",
            McpAccess::Control => "control",
            McpAccess::Projects => "projects",
        }
    }

    pub fn from_key(k: &str) -> Option<McpAccess> {
        McpAccess::ALL.into_iter().find(|a| a.key().eq_ignore_ascii_case(k.trim()))
    }
}

#[derive(Clone, Debug)]
pub struct ServiceSettings {
    pub enabled: bool,
    pub port: u16,
    pub ssl_port: u16,
    pub ssl_enabled: bool,
    pub version: String,
    /// Commands on the user's PATH (shims.rs): empty = off, "active", or a version folder.
    pub path_version: String,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub root: PathBuf,
    pub document_root: PathBuf,
    pub data_dir: PathBuf,
    pub hostname_format: String,
    pub run_at_startup: bool,
    pub run_minimized: bool,
    pub sidebar_collapsed: bool,
    pub auto_start: bool,
    /// Run bin\cronical\cronical.dat while Localwi is open.
    pub localwi_cron: bool,
    /// New MySQL/MariaDB and PostgreSQL data folders get a generated password, so other Windows
    /// accounts can't log in as root/postgres.
    pub protect_databases: bool,
    /// Memcached binary protocol only (web pages can't send it commands).
    pub memcached_binary_only: bool,
    pub update_check: bool,
    /// SSL projects without their own certificate get one from the local CA.
    pub auto_ssl: bool,
    /// Requests with an Xdebug trigger go to a second php-cgi with Xdebug loaded.
    pub xdebug: bool,
    /// Where the IDE listens for Xdebug (xdebug.client_port).
    pub xdebug_client_port: u16,
    /// What AI tools may do when allowed (Read, Control or Projects).
    pub mcp_access: McpAccess,
    pub mcp_enabled: bool,
    /// "en"; others come from translation files (see i18n.rs).
    pub language: String,
    /// "auto", "light" or "dark" (see ui.rs).
    pub theme: String,
    /// Service keys hidden from the side menu and Start all.
    pub hidden_services: Vec<String>,
    pub services: BTreeMap<ServiceKind, ServiceSettings>,
    /// FastCGI port per extra PHP version folder, assigned once ([php] Port.<folder>=).
    pub php_ports: BTreeMap<String, u16>,
}

pub type Ini = BTreeMap<String, BTreeMap<String, String>>;

pub fn parse_ini(text: &str) -> Ini {
    let mut out: Ini = BTreeMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
            continue;
        }
        if l.starts_with('[') && l.ends_with(']') {
            section = l[1..l.len() - 1].trim().to_lowercase();
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            out.entry(section.clone()).or_default().insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    out
}

fn get<'a>(ini: &'a Ini, sec: &str, key: &str) -> Option<&'a String> {
    ini.get(sec).and_then(|s| s.get(key))
}

/// The ini stores true as -1 and false as 0.
fn get_bool(ini: &Ini, sec: &str, key: &str, default: bool) -> bool {
    match get(ini, sec, key).map(|s| s.to_lowercase()) {
        Some(v) if v == "-1" || v == "1" || v == "true" => true,
        Some(v) if v == "0" || v == "false" => false,
        _ => default,
    }
}

fn get_port(ini: &Ini, sec: &str, key: &str, default: u16) -> u16 {
    get(ini, sec, key).and_then(|v| v.parse::<u32>().ok()).filter(|p| crate::services::port_is_valid(*p)).map(|p| p as u16).unwrap_or(default)
}

/// localwi.exe's folder: services in bin\, settings, projects and certificates in usr\.
/// macOS, inside Localwi.app: ~/Library/Application Support/Localwi, since the bundle can't be
/// written (signature, possibly a read-only copy). LOCALWI_HOME overrides (tests, self-test).
pub fn home_dir() -> PathBuf {
    if let Some(h) = std::env::var_os("LOCALWI_HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(h);
    }
    #[cfg(unix)]
    if crate::platform::app_bundle().is_some() {
        return crate::platform::home().join("Library").join("Application Support").join("Localwi");
    }
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}

/// usr\ in the home folder.
pub fn app_data_dir() -> PathBuf {
    home_dir().join("usr")
}

pub fn settings_file() -> PathBuf {
    app_data_dir().join("localwi.ini")
}

/// Relative to home when inside it, else as is.
pub fn to_home(p: &Path) -> String {
    relative_to(&home_dir(), p)
}

fn relative_to(home: &Path, p: &Path) -> String {
    match p.strip_prefix(home) {
        Ok(r) if r.as_os_str().is_empty() => ".".into(),
        Ok(r) => r.display().to_string(),
        Err(_) => p.display().to_string(),
    }
}

/// Relative paths are inside home.
pub fn from_home(s: &str) -> PathBuf {
    resolve_in(&home_dir(), s)
}

fn resolve_in(home: &Path, s: &str) -> PathBuf {
    let s = s.trim();
    let p = PathBuf::from(s);
    if p.is_absolute() {
        p
    } else if s.is_empty() || s == "." {
        home.to_path_buf()
    } else {
        home.join(p)
    }
}

impl Settings {
    pub fn mcp_level(&self) -> McpAccess {
        if self.mcp_enabled {
            self.mcp_access
        } else {
            McpAccess::Off
        }
    }

    pub fn load() -> Settings {
        let ini = fs::read_to_string(settings_file()).ok().map(|t| parse_ini(&t)).unwrap_or_default();
        let root = get(&ini, "preferences", "Root").map(|r| from_home(r)).unwrap_or_else(home_dir);
        Settings::from_ini(root, &ini)
    }

    pub fn from_ini(root: PathBuf, ini: &Ini) -> Settings {
        let document_root = get(ini, "preferences", "DocumentRoot").map(|p| from_home(p)).unwrap_or_else(|| root.join("www"));
        let data_dir = get(ini, "preferences", "DataDir").map(|p| from_home(p)).unwrap_or_else(|| root.join("data"));
        let mut services = BTreeMap::new();
        for kind in ALL_SERVICES {
            let def = kind.def();
            let sec = def.key;
            let default_on = matches!(kind, ServiceKind::Nginx | ServiceKind::Php | ServiceKind::MySql);
            services.insert(
                kind,
                ServiceSettings {
                    enabled: get_bool(ini, sec, "Use", default_on),
                    port: get_port(ini, sec, "Port", def.port),
                    ssl_port: get_port(ini, sec, "SSLPort", def.ssl_port),
                    ssl_enabled: get_bool(ini, sec, "SSLEnabled", false),
                    version: get(ini, sec, "Version").cloned().unwrap_or_default(),
                    path_version: get(ini, sec, "PathVersion").cloned().unwrap_or_default(),
                },
            );
        }
        Settings {
            root,
            document_root,
            data_dir,
            hostname_format: get(ini, "preferences", "HostnameFormat").cloned().unwrap_or_else(|| "{name}.test".into()),
            run_at_startup: get_bool(ini, "preferences", "RunAtStartup", false),
            run_minimized: get_bool(ini, "preferences", "MinimizeWhenRun", false),
            sidebar_collapsed: get_bool(ini, "preferences", "SidebarCollapsed", false),
            auto_start: get_bool(ini, "preferences", "AutoStart", false),
            localwi_cron: get_bool(ini, "preferences", "LocalwiCron", false),
            protect_databases: get_bool(ini, "preferences", "ProtectDatabases", false),
            memcached_binary_only: get_bool(ini, "preferences", "MemcachedBinaryOnly", false),
            update_check: get_bool(ini, "preferences", "UpdateCheck", true),
            auto_ssl: get_bool(ini, "preferences", "AutoSSL", true),
            xdebug: get_bool(ini, "preferences", "Xdebug", false),
            xdebug_client_port: get_port(ini, "preferences", "XdebugClientPort", 9003),
            mcp_access: get(ini, "preferences", "McpAccess").and_then(|v| McpAccess::from_key(v)).filter(|a| *a != McpAccess::Off).unwrap_or_default(),
            mcp_enabled: get_bool(ini, "preferences", "McpEnabled", true)
                && get(ini, "preferences", "McpAccess").and_then(|v| McpAccess::from_key(v)) != Some(McpAccess::Off),
            // Not chosen yet: the system's language if available, else English.
            language: get(ini, "preferences", "Language").filter(|v| !v.is_empty()).cloned().unwrap_or_else(crate::i18n::default_language),
            theme: match get(ini, "preferences", "Theme").map(|v| v.to_lowercase()).as_deref() {
                Some("light") => "light".into(),
                Some("dark") => "dark".into(),
                _ => "auto".into(),
            },
            hidden_services: get(ini, "preferences", "HiddenServices")
                .map(|v| v.split(',').map(|k| k.trim().to_lowercase()).filter(|k| !k.is_empty()).collect())
                .unwrap_or_default(),
            php_ports: ini
                .get("php")
                .map(|sec| {
                    sec.iter()
                        .filter_map(|(k, v)| {
                            let folder = k.strip_prefix("Port.")?;
                            let p = v.parse::<u32>().ok().filter(|p| crate::services::port_is_valid(*p))?;
                            Some((folder.to_string(), p as u16))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            services,
        }
    }

    pub fn to_ini_text(&self) -> String {
        let b = |v: bool| if v { "-1" } else { "0" };
        let mut s = String::new();
        s += "[preferences]\r\n";
        s += &format!("Root={}\r\n", to_home(&self.root));
        s += &format!("DocumentRoot={}\r\n", to_home(&self.document_root));
        s += &format!("DataDir={}\r\n", to_home(&self.data_dir));
        s += &format!("HostnameFormat={}\r\n", self.hostname_format);
        s += &format!("RunAtStartup={}\r\n", b(self.run_at_startup));
        s += &format!("MinimizeWhenRun={}\r\n", b(self.run_minimized));
        s += &format!("SidebarCollapsed={}\r\n", b(self.sidebar_collapsed));
        s += &format!("AutoStart={}\r\n", b(self.auto_start));
        s += &format!("LocalwiCron={}\r\n", b(self.localwi_cron));
        s += &format!("ProtectDatabases={}\r\n", b(self.protect_databases));
        s += &format!("MemcachedBinaryOnly={}\r\n", b(self.memcached_binary_only));
        s += &format!("UpdateCheck={}\r\n", b(self.update_check));
        s += &format!("AutoSSL={}\r\n", b(self.auto_ssl));
        s += &format!("Xdebug={}\r\n", b(self.xdebug));
        s += &format!("XdebugClientPort={}\r\n", self.xdebug_client_port);
        s += &format!("McpEnabled={}\r\n", b(self.mcp_enabled));
        s += &format!("McpAccess={}\r\n", self.mcp_access.key());
        s += &format!("Language={}\r\n", self.language);
        s += &format!("Theme={}\r\n", self.theme);
        s += &format!("HiddenServices={}\r\n", self.hidden_services.join(","));
        for (kind, sv) in &self.services {
            let def = kind.def();
            s += &format!("\r\n[{}]\r\n", def.key);
            s += &format!("Use={}\r\n", b(sv.enabled));
            s += &format!("Port={}\r\n", sv.port);
            if def.has_ssl {
                s += &format!("SSLPort={}\r\n", sv.ssl_port);
                s += &format!("SSLEnabled={}\r\n", b(sv.ssl_enabled));
            }
            if !sv.version.is_empty() {
                s += &format!("Version={}\r\n", sv.version);
            }
            if !sv.path_version.is_empty() {
                s += &format!("PathVersion={}\r\n", sv.path_version);
            }
            if *kind == ServiceKind::Php {
                for (folder, port) in &self.php_ports {
                    s += &format!("Port.{folder}={port}\r\n");
                }
            }
        }
        s
    }

    /// Preferences > Services > Show in menu.
    pub fn is_hidden(&self, kind: ServiceKind) -> bool {
        self.hidden_services.iter().any(|k| k == kind.def().key)
    }

    pub fn set_hidden(&mut self, kind: ServiceKind, hidden: bool) {
        let key = kind.def().key.to_string();
        self.hidden_services.retain(|k| *k != key);
        if hidden {
            self.hidden_services.push(key);
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let f = settings_file();
        if let Some(p) = f.parent() {
            fs::create_dir_all(p)?;
        }
        fs::write(f, self.to_ini_text())
    }
}

/// Hex SHA-256; ties the user's OK to the exact file they saw.
pub fn text_sha256(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// 24 letters and digits, safe in any command line or config file.
pub fn new_password() -> String {
    use rand_core::{OsRng, RngCore};
    const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789";
    let mut out = String::new();
    while out.len() < 24 {
        let b = (OsRng.next_u32() & 0xff) as usize;
        // Rejection sampling, so no character is more likely.
        if b < 256 - 256 % CHARS.len() {
            out.push(CHARS[b % CHARS.len()] as char);
        }
    }
    out
}

/// Passwords Localwi made, one "folder<TAB>password" per line, in this account's app-data folder.
fn db_passwords_file() -> PathBuf {
    app_data_dir().join("db-passwords.txt")
}

/// For the database whose data is in `data`.
pub fn db_password(data: &Path) -> Option<String> {
    fs::read_to_string(db_passwords_file()).ok()?.lines().filter_map(|l| l.split_once('\t')).find(|(k, _)| same_folder(k, data)).map(|(_, v)| v.to_string())
}

/// A stored key (relative to home, or absolute when `data` is outside it) names `data`.
fn same_folder(key: &str, data: &Path) -> bool {
    from_home(key).display().to_string().eq_ignore_ascii_case(&data.display().to_string())
}

pub fn save_db_password(data: &Path, password: &str) -> Result<(), String> {
    let key = to_home(data);
    let mut lines: Vec<String> = fs::read_to_string(db_passwords_file())
        .unwrap_or_default()
        .lines()
        .filter(|l| l.split_once('\t').is_some_and(|(k, _)| !same_folder(k, data)))
        .map(String::from)
        .collect();
    lines.push(format!("{key}\t{password}"));
    let f = db_passwords_file();
    if let Some(d) = f.parent() {
        fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    fs::write(&f, lines.join("\r\n") + "\r\n").map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows paths (drive letters).
    #[cfg(windows)]
    #[test]
    fn paths_inside_home_move_with_it() {
        let home = Path::new(r"E:\localwi");
        // Inside: stored relative, so another drive letter works.
        assert_eq!(relative_to(home, Path::new(r"E:\localwi\www\shop")), r"www\shop");
        assert_eq!(relative_to(home, home), ".");
        assert_eq!(resolve_in(Path::new(r"F:\dev\localwi"), r"www\shop"), Path::new(r"F:\dev\localwi\www\shop"));
        assert_eq!(resolve_in(Path::new(r"F:\localwi"), "."), Path::new(r"F:\localwi"));
        assert_eq!(resolve_in(Path::new(r"F:\localwi"), ""), Path::new(r"F:\localwi"));
        // Outside: kept as is.
        assert_eq!(relative_to(home, Path::new(r"D:\projects\blog")), r"D:\projects\blog");
        assert_eq!(resolve_in(home, r"D:\projects\blog"), Path::new(r"D:\projects\blog"));
        // A folder that only shares a prefix isn't inside.
        assert_eq!(relative_to(home, Path::new(r"E:\localwi2\www")), r"E:\localwi2\www");
    }

    #[test]
    fn theme_round_trip() {
        let mut s = Settings::from_ini(PathBuf::from(r"C:\localwi"), &Ini::new());
        assert_eq!(s.theme, "auto");
        s.theme = "light".into();
        let back = Settings::from_ini(PathBuf::from(r"C:\localwi"), &parse_ini(&s.to_ini_text()));
        assert_eq!(back.theme, "light");
        // Anything else follows the system.
        let odd = Settings::from_ini(PathBuf::from(r"C:\localwi"), &parse_ini("[preferences]\nTheme=sepia\n"));
        assert_eq!(odd.theme, "auto");
    }

    #[test]
    fn hidden_services_round_trip() {
        let mut s = Settings::from_ini(PathBuf::from(r"C:\localwi"), &Ini::new());
        assert!(!s.is_hidden(ServiceKind::Redis));
        s.set_hidden(ServiceKind::Redis, true);
        s.set_hidden(ServiceKind::Memcached, true);
        s.set_hidden(ServiceKind::Redis, true);
        let back = Settings::from_ini(PathBuf::from(r"C:\localwi"), &parse_ini(&s.to_ini_text()));
        assert!(back.is_hidden(ServiceKind::Redis) && back.is_hidden(ServiceKind::Memcached));
        assert_eq!(back.hidden_services.len(), 2);
        assert!(!back.is_hidden(ServiceKind::Nginx));
    }
}
