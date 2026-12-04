//! WP-CLI on the php.exe next to the php-cgi.exe serving the sites, so the audit sees the sites' PHP.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::services::{self, ServiceKind};
use crate::settings::Settings;

#[derive(Clone, Debug)]
pub struct Wp {
    pub php: PathBuf,
    pub phar: PathBuf,
    cache: PathBuf,
    site_url: Option<String>,
    pub(super) cancel: Option<crate::modules::AuditCancel>,
}

/// Whatever the exit code.
pub struct Out {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Wp {
    /// Err says what's missing (PHP or WP-CLI).
    pub fn new(settings: &Settings) -> Result<Wp, String> {
        let cgi = services::exe_path(settings, ServiceKind::Php).ok_or("Install PHP first (Languages > PHP).")?;
        let php = cgi.with_file_name(if cfg!(windows) { "php.exe" } else { "php" });
        if !php.is_file() {
            return Err(format!("{} not found next to the PHP that serves the sites.", php.display()));
        }
        let phar = crate::tools::path(&settings.root, crate::tools::Tool::WpCli).ok_or("Install WP-CLI first (Preferences > Tools).")?;
        let cache = super::super::data_dir(super::super::ModuleKind::WordPress).join("wp-cli-cache");
        Ok(Wp { php, phar, cache, site_url: None, cancel: None })
    }

    pub fn for_site(&self, target: &super::Target) -> Self {
        Self { site_url: target.site_url.clone(), ..self.clone() }
    }

    pub fn run(&self, root: &Path, args: &[&str], limit: Duration) -> Out {
        if self.cancel.as_ref().is_some_and(|c| c.requested()) {
            return Out { ok: false, stdout: String::new(), stderr: "Audit canceled.".into() };
        }
        let mut c = Command::new(&self.php);
        c.arg(&self.phar);
        if let Some(url) = &self.site_url {
            c.arg(format!("--url={url}"));
        }
        c.arg(format!("--path={}", root.display()))
            .arg("--no-color")
            .args(args)
            .current_dir(root)
            .env("WP_CLI_CACHE_DIR", &self.cache)
            .env("WP_CLI_DISABLE_AUTO_CHECK_UPDATE", "1")
            .env("WP_CLI_CONFIG_PATH", self.cache.join("config.yml"))
            .env("PAGER", "cat");
        if let Some(d) = self.php.parent() {
            c.env("PHPRC", services::php_ini_dir(d));
            c.envs(services::php_openssl_env(d));
        }
        capture_all(c, limit, self.cancel.as_ref())
    }

    /// Trimmed stdout of a successful run; None when it failed or printed nothing.
    pub fn value(&self, root: &Path, args: &[&str]) -> Option<String> {
        let o = self.run(root, args, Duration::from_secs(120));
        let v = strip_diagnostics(&o.stdout).trim().to_string();
        (o.ok && !v.is_empty()).then_some(v)
    }

    pub fn json(&self, root: &Path, args: &[&str]) -> Option<serde_json::Value> {
        self.json_or_error(root, args).ok()
    }

    /// Or WP-CLI's error ("Error establishing a database connection.").
    pub fn json_or_error(&self, root: &Path, args: &[&str]) -> Result<serde_json::Value, String> {
        let mut a = args.to_vec();
        a.push("--format=json");
        let o = self.run(root, &a, Duration::from_secs(180));
        if o.ok {
            if let Some(v) = parse_json(&o.stdout) {
                return Ok(v);
            }
        }
        Err(error_line(&o))
    }
}

/// bin\wp-cli\wp.bat: WP-CLI with Localwi's PHP and MySQL tools on PATH (for `wp db ...`).
/// Rewritten when it changes. Returns the folder to put on PATH.
pub fn write_shim(settings: &Settings) -> Result<PathBuf, String> {
    let w = Wp::new(settings)?;
    let dir = w.phar.parent().ok_or("WP-CLI's folder wasn't found.")?.to_path_buf();
    if !cfg!(windows) {
        return write_sh_shim(settings, &w, &dir);
    }
    // A % in a path would start a variable in a .bat.
    let bat = |p: &Path| p.display().to_string().replace('%', "%%");
    let mut text = String::from("@echo off\r\nrem Written by Localwi: WP-CLI with Localwi's PHP.\r\nsetlocal\r\n");
    if let Some(mysql) = services::exe_path(settings, ServiceKind::MySql).and_then(|e| e.parent().map(Path::to_path_buf)) {
        text += &format!("set \"PATH={};%PATH%\"\r\n", bat(&mysql));
    }
    if let Some(d) = w.php.parent() {
        text += &format!("set \"PHPRC={}\"\r\n", bat(d));
        text += &crate::shims::openssl_sets(d);
    }
    let phar = w.phar.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| "wp-cli.phar".into());
    text += &format!("\"{}\" \"%~dp0{phar}\" %*\r\n", bat(&w.php));
    let file = dir.join("wp.bat");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&file, text).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
    }
    Ok(dir)
}

/// macOS: bin/wp-cli/wp, the sh version of wp.bat.
fn write_sh_shim(settings: &Settings, w: &Wp, dir: &Path) -> Result<PathBuf, String> {
    use crate::platform::sh_quote;
    let mut text = String::from("#!/bin/sh\n# Written by Localwi: WP-CLI with Localwi's PHP.\n");
    text += &crate::platform::db_client_exports();
    if let Some(mysql) = services::exe_path(settings, ServiceKind::MySql).and_then(|e| e.parent().map(Path::to_path_buf)) {
        text += &format!("PATH={}:\"$PATH\"; export PATH\n", sh_quote(&mysql.display().to_string()));
    }
    if let Some(d) = w.php.parent() {
        text += &format!("PHPRC={}; export PHPRC\n", sh_quote(&services::php_ini_dir(d).display().to_string()));
    }
    text += &format!("exec {} {} \"$@\"\n", sh_quote(&w.php.display().to_string()), sh_quote(&w.phar.display().to_string()));
    let file = dir.join("wp");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&file, &text).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
        crate::platform::make_executable(&file).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
    }
    Ok(dir.to_path_buf())
}

/// The line saying why a run failed.
pub fn error_line(o: &Out) -> String {
    let all = format!("{}\n{}", o.stderr, o.stdout);
    all.lines()
        .map(str::trim)
        .find(|l| l.starts_with("Error:"))
        .or_else(|| all.lines().map(str::trim).rfind(|l| !l.is_empty()))
        .map(|l| l.trim_start_matches("Error:").trim().to_string())
        .unwrap_or_else(|| "WP-CLI ended without saying why.".into())
}

/// Skips PHP notices and deprecations printed before the output (usually a plugin's).
pub fn strip_diagnostics(out: &str) -> String {
    out.lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("PHP ") || t.starts_with("Deprecated:") || t.starts_with("Notice:") || t.starts_with("Warning:"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// From the first line that starts JSON.
pub fn parse_json(out: &str) -> Option<serde_json::Value> {
    let start = out.lines().position(|l| l.trim_start().starts_with('[') || l.trim_start().starts_with('{'))?;
    let text: Vec<&str> = out.lines().skip(start).collect();
    serde_json::from_str(&text.join("\n")).ok()
}

impl Out {
    /// Both outputs, trimmed.
    pub fn text(&self) -> String {
        format!(
            "{}
{}",
            self.stdout.trim(),
            self.stderr.trim()
        )
        .trim()
        .to_string()
    }
}

/// Keeps both outputs and the exit status (verify-checksums reports through them).
pub fn capture_all(c: Command, limit: Duration, cancel: Option<&crate::modules::AuditCancel>) -> Out {
    match services::run_piped(c, limit, &|| cancel.is_some_and(|c| c.requested())) {
        Ok(p) => Out { ok: matches!(p.ended, services::Ended::Exited(true)), stdout: p.stdout, stderr: p.stderr },
        Err(e) => Out { ok: false, stdout: String::new(), stderr: e },
    }
}

// Test helpers go after the first #[cfg(test)]: i18n's key scan stops there.
#[cfg(test)]
impl Wp {
    /// For given files.
    pub fn with(php: PathBuf, phar: PathBuf, cache: PathBuf) -> Wp {
        Wp { php, phar, cache, site_url: None, cancel: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_after_php_noise() {
        let out = "PHP Deprecated:  Something in x.php on line 3\nDeprecated: y\n[{\"name\":\"akismet\",\"version\":\"5.3\"}]\n";
        let v = parse_json(out).unwrap();
        assert_eq!(v[0]["name"], "akismet");
        assert_eq!(strip_diagnostics("Notice: x\n6.8.1\n"), "6.8.1");
    }
}
