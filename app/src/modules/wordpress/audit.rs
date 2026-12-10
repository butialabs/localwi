//! One WordPress site: versions (WP-CLI, else files), integrity (wordpress.org checksums) and
//! whether it answers through the webservice.

use std::fs;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::wpcli::Wp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompKind {
    Plugin,
    MuPlugin,
    Theme,
}

impl CompKind {
    pub fn label(self) -> &'static str {
        match self {
            CompKind::Plugin => crate::i18n::trs("Plugin"),
            CompKind::MuPlugin => crate::i18n::trs("Must-use plugin"),
            CompKind::Theme => crate::i18n::trs("Theme"),
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            CompKind::Plugin | CompKind::MuPlugin => "plugin",
            CompKind::Theme => "theme",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Component {
    pub kind: CompKind,
    pub slug: String,
    pub name: String,
    pub version: Option<String>,
    /// active, inactive, parent...; empty when read from files.
    pub status: String,
    /// The update the site reports (covers premium plugins).
    pub update: Option<String>,
    /// The "Update URI" header: "false" or another server for forks and private plugins.
    #[serde(default)]
    pub update_uri: Option<String>,
}

impl Component {
    pub fn active(&self) -> bool {
        self.status.is_empty() || self.status.starts_with("active") || self.status == "parent" || self.kind == CompKind::MuPlugin
    }

    pub fn not_from_wporg(&self) -> bool {
        self.update_uri.as_deref().is_some_and(|u| {
            let u = u.trim().to_ascii_lowercase();
            let host = u.trim_start_matches("https://").trim_start_matches("http://");
            !(host.starts_with("w.org/") || host.starts_with("wordpress.org/"))
        })
    }
}

pub fn update_uri_at(root: &Path, kind: CompKind, slug: &str) -> Option<String> {
    if !super::update::path_safe(slug) {
        return None;
    }
    let content = root.join("wp-content");
    match kind {
        CompKind::Theme => header(&fs::read_to_string(content.join("themes").join(slug).join("style.css")).ok()?, "Update URI"),
        CompKind::Plugin => {
            let dir = content.join("plugins").join(slug);
            let files: Vec<std::path::PathBuf> = if dir.is_dir() {
                fs::read_dir(&dir).map(|r| r.flatten().map(|f| f.path()).filter(|f| f.extension().is_some_and(|x| x == "php")).collect()).unwrap_or_default()
            } else {
                vec![content.join("plugins").join(format!("{slug}.php"))]
            };
            files.iter().filter_map(|f| fs::read_to_string(f).ok()).find(|t| header(t, "Plugin Name").is_some()).and_then(|t| header(&t, "Update URI"))
        }
        CompKind::MuPlugin => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Integrity {
    /// Core files that differ from wordpress.org's, or shouldn't be there.
    pub core: Vec<String>,
    /// Often removed on purpose, like wp-config-sample.php.
    #[serde(default)]
    pub missing: Vec<String>,
    /// (plugin, file: message)
    pub plugins: Vec<(String, String)>,
    /// No checksums on wordpress.org (premium, custom): not checked.
    pub no_reference: Vec<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Health {
    pub ok: bool,
    /// (path, HTTP status or 0, note)
    pub checks: Vec<(String, u16, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SiteAudit {
    /// Local time, "2026-11-17 15:40".
    pub at: String,
    /// version.php has $cp_version.
    #[serde(default)]
    pub classicpress: bool,
    /// "wp-cli", or "files" when WP-CLI couldn't run (no database...).
    pub method: String,
    pub core: Option<String>,
    pub core_update: Option<String>,
    pub php: Option<String>,
    pub url: Option<String>,
    pub components: Vec<Component>,
    pub integrity: Option<Integrity>,
    pub health: Option<Health>,
    pub errors: Vec<String>,
}

/// (host, port, https, base path: "" or "/blog" for a subfolder site).
pub type Target = (String, u16, bool, String);

/// From wp-includes/version.php. ClassicPress: $cp_version ($wp_version is only the WordPress
/// version it's compatible with).
pub fn core_version_at(root: &Path) -> Option<String> {
    let t = fs::read_to_string(root.join("wp-includes").join("version.php")).ok()?;
    php_string_var(&t, "$cp_version").or_else(|| php_string_var(&t, "$wp_version"))
}

pub fn is_classicpress(root: &Path) -> bool {
    fs::read_to_string(root.join("wp-includes").join("version.php")).is_ok_and(|t| php_string_var(&t, "$cp_version").is_some())
}

fn php_string_var(text: &str, var: &str) -> Option<String> {
    let line = text.lines().find(|l| l.trim_start().starts_with(var))?;
    let rest = line.split_once('=')?.1.trim();
    let q = rest.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let inner = &rest[1..];
    Some(inner[..inner.find(q)?].to_string())
}

/// A header field ("Version:") in the first 8 KB of a plugin file or style.css.
fn header(text: &str, field: &str) -> Option<String> {
    let head: String = text.chars().take(8192).collect();
    head.lines().find_map(|l| {
        let l = l.trim_start_matches(|c: char| c == '*' || c == '#' || c == '/' || c.is_whitespace());
        let (k, v) = l.split_once(':')?;
        (k.trim().eq_ignore_ascii_case(field)).then(|| v.trim().to_string()).filter(|v| !v.is_empty())
    })
}

/// From files (no database; no update info).
pub fn scan_files(root: &Path) -> Vec<Component> {
    let mut out = Vec::new();
    let content = root.join("wp-content");
    if let Ok(rd) = fs::read_dir(content.join("plugins")) {
        for e in rd.flatten() {
            let p = e.path();
            let files: Vec<std::path::PathBuf> = if p.is_dir() {
                fs::read_dir(&p).map(|r| r.flatten().map(|f| f.path()).filter(|f| f.extension().is_some_and(|x| x == "php")).collect()).unwrap_or_default()
            } else if p.extension().is_some_and(|x| x == "php") {
                vec![p.clone()]
            } else {
                Vec::new()
            };
            for f in files {
                let Ok(t) = fs::read_to_string(&f) else { continue };
                if let Some(name) = header(&t, "Plugin Name") {
                    let slug = if p.is_dir() { e.file_name() } else { f.file_stem().unwrap_or_default().to_os_string() };
                    out.push(Component {
                        kind: CompKind::Plugin,
                        slug: slug.to_string_lossy().to_string(),
                        name,
                        version: header(&t, "Version"),
                        status: String::new(),
                        update: None,
                        update_uri: header(&t, "Update URI"),
                    });
                    break;
                }
            }
        }
    }
    if let Ok(rd) = fs::read_dir(content.join("themes")) {
        for e in rd.flatten() {
            let Ok(t) = fs::read_to_string(e.path().join("style.css")) else { continue };
            if let Some(name) = header(&t, "Theme Name") {
                out.push(Component {
                    kind: CompKind::Theme,
                    slug: e.file_name().to_string_lossy().to_string(),
                    name,
                    version: header(&t, "Version"),
                    status: String::new(),
                    update: None,
                    update_uri: header(&t, "Update URI"),
                });
            }
        }
    }
    out.sort_by(|a, b| a.slug.cmp(&b.slug));
    out
}

fn opt(v: &serde_json::Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty() && *s != "false").map(str::to_string)
}

/// None when WP-CLI can't load the site.
pub fn inspect_cli(wp: &Wp, root: &Path, a: &mut SiteAudit) -> bool {
    if wp.value(root, &["core", "version", "--skip-plugins", "--skip-themes"]).is_none() {
        return false;
    }
    a.method = "wp-cli".into();
    let fields = "--fields=name,title,status,version,update_version";
    // Plugins loaded first, so premium plugins can report their updates.
    let plugins =
        wp.json_or_error(root, &["plugin", "list", fields]).or_else(|_| wp.json_or_error(root, &["plugin", "list", fields, "--skip-plugins", "--skip-themes"]));
    let why = plugins.as_ref().err().cloned().unwrap_or_default();
    match plugins.as_ref().ok().and_then(|v| v.as_array()) {
        Some(list) => {
            for p in list {
                let status = opt(p, "status").unwrap_or_default();
                if status == "dropin" {
                    continue;
                }
                let kind = if status == "must-use" { CompKind::MuPlugin } else { CompKind::Plugin };
                let slug = opt(p, "name").unwrap_or_default();
                a.components.push(Component {
                    update_uri: update_uri_at(root, kind, &slug),
                    kind,
                    slug,
                    name: opt(p, "title").unwrap_or_default(),
                    version: opt(p, "version"),
                    status: if status == "active-network" { "active".into() } else { status },
                    update: opt(p, "update_version"),
                });
            }
        }
        None => {
            // Without the database nothing else WP-CLI reads works either: files, and stop.
            a.errors.push(format!("WP-CLI couldn't list the plugins ({why}); they and the themes were read from their files, without update information."));
            a.components.extend(scan_files(root));
            a.method = "files".into();
            a.php = wp.json(root, &["cli", "info"]).and_then(|v| opt(&v, "php_version"));
            return true;
        }
    }
    if let Some(list) = wp.json(root, &["theme", "list", fields, "--skip-plugins", "--skip-themes"]).as_ref().and_then(|v| v.as_array()) {
        for t in list {
            let slug = opt(t, "name").unwrap_or_default();
            a.components.push(Component {
                update_uri: update_uri_at(root, CompKind::Theme, &slug),
                kind: CompKind::Theme,
                slug,
                name: opt(t, "title").unwrap_or_default(),
                version: opt(t, "version"),
                status: opt(t, "status").unwrap_or_default(),
                update: opt(t, "update_version"),
            });
        }
    }
    let offers = if a.classicpress { None } else { wp.json(root, &["core", "check-update", "--fields=version", "--skip-plugins", "--skip-themes"]) };
    if let Some(offers) = offers {
        for o in offers.as_array().into_iter().flatten() {
            if let Some(v) = opt(o, "version") {
                if a.core_update.as_deref().is_none_or(|c| super::status::compare(&v, c).is_gt()) {
                    a.core_update = Some(v);
                }
            }
        }
    }
    a.php = wp.json(root, &["cli", "info"]).and_then(|v| opt(&v, "php_version"));
    a.url = wp.value(root, &["option", "get", "siteurl", "--skip-plugins", "--skip-themes"]);
    true
}

pub fn check_integrity(wp: &Wp, root: &Path, classicpress: bool) -> Integrity {
    let mut i = Integrity::default();
    // The checksums are WordPress's: on ClassicPress every core file would differ.
    let core = if classicpress {
        super::wpcli::Out { ok: true, stdout: String::new(), stderr: String::new() }
    } else {
        wp.run(root, &["core", "verify-checksums", "--skip-plugins", "--skip-themes"], Duration::from_secs(240))
    };
    for l in core.stderr.lines().chain(core.stdout.lines()) {
        let l = l.trim();
        if let Some(rest) = l.strip_prefix("Warning: ") {
            if rest.contains("File doesn't verify against checksum") || rest.contains("File should not exist") {
                i.core.push(rest.to_string());
            } else if let Some(f) = rest.strip_prefix("File doesn't exist: ") {
                i.missing.push(f.trim().to_string());
            } else if rest.contains("Couldn't get checksums") || rest.contains("checksums") && rest.contains("not") {
                i.error = Some(rest.to_string());
            }
        } else if let Some(rest) = l.strip_prefix("Error: ") {
            if !rest.contains("WordPress installation doesn't verify against checksums") {
                i.error = Some(rest.to_string());
            }
        }
    }
    let plugins = wp.run(root, &["plugin", "verify-checksums", "--all", "--format=json", "--skip-plugins", "--skip-themes"], Duration::from_secs(600));
    if let Some(list) = super::wpcli::parse_json(&plugins.stdout).as_ref().and_then(|v| v.as_array()) {
        for f in list {
            i.plugins.push((
                opt(f, "plugin_name").unwrap_or_default(),
                format!("{}: {}", opt(f, "file").unwrap_or_default(), opt(f, "message").unwrap_or_default()),
            ));
        }
    }
    // "Warning: Could not retrieve the checksums for version 1.2 of plugin acme, skipping."
    for l in plugins.stderr.lines() {
        if let Some(rest) = l.split("of plugin ").nth(1) {
            if l.contains("Could not retrieve the checksums") {
                i.no_reference.push(rest.trim_end_matches(", skipping.").trim().to_string());
            }
        }
    }
    i
}

/// Request the home and login pages through the webservice.
pub fn check_health(t: &Target) -> Health {
    let (host, port, https, base) = t;
    let scheme = if *https { "https" } else { "http" };
    let mut h = Health { ok: true, checks: Vec::new() };
    for path in ["/", "/wp-login.php"] {
        let path = format!("{base}{path}");
        let url = format!("{scheme}://{host}:{port}{path}");
        let mut c = crate::services::system_cmd("curl");
        c.args(["-s", "-k", "--max-time", "30", "-A", "Localwi-health", "-w", "\n%{http_code}", "--resolve"]).arg(format!("{host}:{port}:127.0.0.1")).arg(&url);
        let (code, note) = match crate::services::capture(c, Duration::from_secs(40)) {
            Ok(out) => {
                let (body, code) = out.rsplit_once('\n').unwrap_or(("", out.as_str()));
                let code: u16 = code.trim().parse().unwrap_or(0);
                let fatal = body.contains("There has been a critical error") || body.contains("<b>Fatal error</b>") || body.contains("Fatal error: ");
                let db = body.contains("Error establishing a database connection");
                let note = if db {
                    "database connection error".to_string()
                } else if fatal {
                    "PHP fatal error on the page".to_string()
                } else if code >= 500 {
                    format!("server error {code}")
                } else if code == 404 {
                    "page not found".to_string()
                } else if code == 0 {
                    "no answer".to_string()
                } else {
                    String::new()
                };
                (code, note)
            }
            Err(e) => (0, e),
        };
        if !note.is_empty() {
            h.ok = false;
        }
        h.checks.push((path, code, note));
    }
    h
}

/// `integrity`: also compare files with wordpress.org (slower).
pub fn audit_site(wp: Option<&Wp>, root: &Path, target: Option<&Target>, integrity: bool, step: &dyn Fn(&str)) -> SiteAudit {
    audit_interruptible(wp, root, target, integrity, step, &Default::default())
}

pub fn audit_interruptible(
    wp: Option<&Wp>,
    root: &Path,
    target: Option<&Target>,
    integrity: bool,
    step: &dyn Fn(&str),
    cancel: &crate::modules::AuditCancel,
) -> SiteAudit {
    let mut a = SiteAudit { at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(), ..Default::default() };
    a.core = core_version_at(root);
    a.classicpress = is_classicpress(root);
    if a.core.is_none() {
        a.errors.push("wp-includes/version.php not found: is this a WordPress folder?".into());
        return a;
    }
    step("Reading versions");
    let via_cli = wp.is_some_and(|w| inspect_cli(w, root, &mut a));
    if cancel.requested() {
        return a;
    }
    if !via_cli {
        a.method = "files".into();
        a.components = scan_files(root);
        a.errors.push(match wp {
            Some(_) => {
                "WP-CLI couldn't load the site (is its database running?). Versions were read from the files, without update or active/inactive information."
                    .into()
            }
            None => "WP-CLI isn't available; versions were read from the files.".into(),
        });
    }
    if integrity && !cancel.requested() {
        if let Some(w) = wp {
            step("Checking file integrity");
            a.integrity = Some(check_integrity(w, root, a.classicpress));
        }
    }
    if let Some(t) = target.filter(|_| !cancel.requested()) {
        step("Checking the site answers");
        a.health = Some(check_health(t));
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions_from_files() {
        let d = std::env::temp_dir().join(format!("localwi-wpfiles-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("wp-includes")).unwrap();
        fs::create_dir_all(d.join("wp-content/plugins/akismet")).unwrap();
        fs::create_dir_all(d.join("wp-content/themes/twentytwentyfive")).unwrap();
        fs::write(d.join("wp-includes/version.php"), "<?php\n$wp_version = '6.8.1';\n$wp_db_version = 1;\n").unwrap();
        fs::write(d.join("wp-content/plugins/akismet/akismet.php"), "<?php\n/*\nPlugin Name: Akismet Anti-spam\nVersion: 5.3.7\n*/").unwrap();
        fs::write(d.join("wp-content/plugins/hello.php"), "<?php\n/**\n * Plugin Name: Hello Dolly\n * Version: 1.7.2\n */").unwrap();
        fs::write(d.join("wp-content/themes/twentytwentyfive/style.css"), "/*\nTheme Name: Twenty Twenty-Five\nVersion: 1.2\n*/").unwrap();
        assert_eq!(core_version_at(&d).as_deref(), Some("6.8.1"));
        assert!(!is_classicpress(&d));
        fs::write(d.join("wp-includes/version.php"), "<?php\n$wp_version = '6.2';\n$cp_version = '2.4.1';\n").unwrap();
        assert_eq!(core_version_at(&d).as_deref(), Some("2.4.1"));
        assert!(is_classicpress(&d));
        fs::write(d.join("wp-includes/version.php"), "<?php\n$wp_version = '6.8.1';\n").unwrap();
        let c = scan_files(&d);
        assert_eq!(c.len(), 3);
        assert_eq!((c[0].slug.as_str(), c[0].version.as_deref()), ("akismet", Some("5.3.7")));
        assert_eq!((c[1].slug.as_str(), c[1].name.as_str()), ("hello", "Hello Dolly"));
        assert_eq!((c[2].kind, c[2].version.as_deref()), (CompKind::Theme, Some("1.2")));
        let _ = fs::remove_dir_all(&d);
    }
}
