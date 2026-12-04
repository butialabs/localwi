//! PATH manager: `php`, `nginx`, `mysql`... in any terminal run the version chosen on each
//! service's page. Localwi writes shims (.bat files; sh scripts on macOS) into <root>/bin/shims
//! and puts that folder first on the user's PATH. Changing versions only rewrites shims; PATH
//! (registry, or ~/.zprofile and ~/.bash_profile on macOS) changes only when the first shim is
//! added or the last removed.

use std::fs;
use std::path::{Path, PathBuf};

use crate::services::{self, ServiceKind, ALL_SERVICES};
use crate::settings::Settings;

/// Follow the service's active version.
pub const ACTIVE: &str = "active";

pub fn dir(settings: &Settings) -> PathBuf {
    settings.root.join("bin").join("shims")
}

/// Each only when its program exists in the version.
pub fn commands(kind: ServiceKind) -> &'static [&'static str] {
    match kind {
        ServiceKind::Php => &["php"],
        ServiceKind::Nginx => &["nginx"],
        ServiceKind::MySql => {
            &["mysql", "mysqldump", "mysqladmin", "mysqlcheck", "mysqlimport", "mariadb", "mariadb-dump", "mariadb-admin", "mariadb-check", "mariadb-import"]
        }
        ServiceKind::PostgreSql => &["psql", "pg_dump", "pg_dumpall", "pg_restore", "createdb", "dropdb"],
        ServiceKind::MongoDb => &["mongod", "mongosh", "mongo", "mongodump", "mongorestore"],
        ServiceKind::Redis => &["redis-cli"],
        ServiceKind::Memcached | ServiceKind::Mailpit | ServiceKind::RustFs => &[],
    }
}

/// The version folder a service's commands come from, when on PATH.
pub fn chosen_folder(settings: &Settings, kind: ServiceKind) -> Option<String> {
    let v = settings.services[&kind].path_version.trim();
    if v.is_empty() {
        None
    } else if v == ACTIVE {
        services::current_version(settings, kind)
    } else {
        services::versions(settings, kind).into_iter().find(|x| x == v)
    }
}

/// Second line of a macOS shim, marking it as Localwi's.
const SH_MARK: &str = "# Localwi shim: written by Localwi's PATH manager.";

/// php.bat on Windows, php on macOS.
fn shim_file(cmd: &str) -> String {
    if cfg!(windows) {
        format!("{cmd}.bat")
    } else {
        cmd.to_string()
    }
}

/// (command, file text)
pub fn shims_for(settings: &Settings, kind: ServiceKind) -> Vec<(String, String)> {
    if !cfg!(windows) {
        return sh_shims_for(settings, kind);
    }
    let Some(folder) = chosen_folder(settings, kind) else { return Vec::new() };
    let vdir = settings.root.join("bin").join(kind.def().key).join(&folder);
    let mut out = Vec::new();
    for cmd in commands(kind) {
        let Some(exe) = services::find_exe(&vdir, &crate::platform::exe_name(cmd), 3) else { continue };
        let mut bat = String::from("@echo off\r\nsetlocal\r\n");
        let mut args = String::new();
        match kind {
            ServiceKind::Php => {
                if let Some(d) = exe.parent() {
                    bat += &format!("set \"PHPRC={}\"\r\n", d.display());
                    bat += &openssl_sets(d);
                }
            }
            ServiceKind::Nginx => {
                // Localwi's prefix and config, so `nginx -t` and `nginx -s reload` work. The prefix ends in
                // "/" because a "\" before the closing quote would escape it.
                for a in services::nginx_args() {
                    let a = match a.strip_suffix('\\') {
                        Some(p) => format!("{p}/"),
                        None => a,
                    };
                    args += &format!(" \"{a}\"");
                }
            }
            _ => {}
        }
        bat += &format!("\"{}\"{args} %*\r\n", exe.display());
        out.push((cmd.to_string(), bat));
        // php-debug: the same php with Xdebug loaded and triggered (artisan, phpunit, composer).
        if kind == ServiceKind::Php {
            if let Some(ext) = services::xdebug_path(settings, &folder) {
                let d: String = services::xdebug_args(settings, &ext).iter().map(|a| format!(" \"{a}\"")).collect();
                let mut dbg = String::from("@echo off\r\nsetlocal\r\nset \"XDEBUG_TRIGGER=1\"\r\n");
                if let Some(dir) = exe.parent() {
                    dbg += &format!("set \"PHPRC={}\"\r\n", dir.display());
                    dbg += &openssl_sets(dir);
                }
                dbg += &format!("\"{}\"{d} %*\r\n", exe.display());
                out.push(("php-debug".to_string(), dbg));
            }
        }
    }
    out
}

pub fn openssl_sets(php_dir: &Path) -> String {
    services::php_openssl_env(php_dir).iter().map(|(k, v)| format!("set \"{k}={}\"\r\n", v.display().to_string().replace('%', "%%"))).collect()
}

/// macOS: sh scripts running the version's program with the same settings.
fn sh_shims_for(settings: &Settings, kind: ServiceKind) -> Vec<(String, String)> {
    use crate::platform::sh_quote;
    let Some(folder) = chosen_folder(settings, kind) else { return Vec::new() };
    let vdir = settings.root.join("bin").join(kind.def().key).join(&folder);
    let mut out = Vec::new();
    for cmd in commands(kind) {
        let Some(exe) = services::find_exe(&vdir, cmd, 3) else { continue };
        let mut text = format!("#!/bin/sh\n{SH_MARK}\n");
        if matches!(kind, ServiceKind::MySql | ServiceKind::PostgreSql) {
            text += &crate::platform::db_client_exports();
        }
        let mut args = String::new();
        match kind {
            ServiceKind::Php => {
                if let Some(d) = exe.parent() {
                    text += &format!("PHPRC={}; export PHPRC\n", sh_quote(&services::php_ini_dir(d).display().to_string()));
                }
            }
            ServiceKind::Nginx => {
                for a in services::nginx_args() {
                    args += &format!(" {}", sh_quote(&a));
                }
            }
            _ => {}
        }
        // php-debug: the same php with Xdebug loaded and triggered (artisan, phpunit, composer).
        let debug = (kind == ServiceKind::Php).then(|| services::xdebug_path(settings, &folder)).flatten().map(|ext| {
            let d: String = services::xdebug_args(settings, &ext).iter().map(|a| format!(" {}", sh_quote(a))).collect();
            format!("{text}XDEBUG_TRIGGER=1; export XDEBUG_TRIGGER\nexec {}{d} \"$@\"\n", sh_quote(&exe.display().to_string()))
        });
        text += &format!("exec {}{args} \"$@\"\n", sh_quote(&exe.display().to_string()));
        out.push((cmd.to_string(), text));
        if let Some(dbg) = debug {
            out.push(("php-debug".to_string(), dbg));
        }
    }
    out
}

fn is_our_shim(p: &Path) -> bool {
    if cfg!(windows) {
        p.extension().is_some_and(|x| x == "bat")
    } else {
        p.extension().is_none() && fs::read_to_string(p).is_ok_and(|t| t.lines().nth(1) == Some(SH_MARK))
    }
}

pub fn wanted(settings: &Settings) -> Vec<(String, String)> {
    ALL_SERVICES.iter().flat_map(|k| shims_for(settings, *k)).collect()
}

/// Returns whether any shim is on (so the folder belongs on PATH).
pub fn sync(settings: &Settings) -> Result<bool, String> {
    sync_in(&dir(settings), &wanted(settings))
}

fn sync_in(d: &Path, want: &[(String, String)]) -> Result<bool, String> {
    if let Ok(rd) = fs::read_dir(d) {
        for e in rd.flatten() {
            let p = e.path();
            let name = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            if is_our_shim(&p) && !want.iter().any(|(c, _)| *c == name) {
                let _ = fs::remove_file(&p);
            }
        }
    }
    if want.is_empty() {
        return Ok(false);
    }
    fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    for (cmd, text) in want {
        let f = d.join(shim_file(cmd));
        if fs::read_to_string(&f).ok().as_deref() != Some(text.as_str()) {
            fs::write(&f, text).map_err(|e| format!("{}: {e}", f.display()))?;
            crate::platform::make_executable(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shims_follow_the_choice() {
        let root = std::env::temp_dir().join(format!("localwi-shims-{}", std::process::id()));
        for (svc, folder, exes) in [
            ("php", "php-8.2.1", vec!["php-cgi", "php"]),
            ("php", "php-8.4.1", vec!["php-cgi", "php"]),
            ("mysql", "mariadb-11.8.2-winx64", vec!["bin/mariadbd", "bin/mysql", "bin/mariadb"]),
        ] {
            for e in exes {
                let p = root.join("bin").join(svc).join(folder).join(crate::platform::exe_name(e));
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, "").unwrap();
            }
        }
        let mut settings = Settings::from_ini(root.clone(), &Default::default());
        assert!(wanted(&settings).is_empty(), "off by default");

        settings.services.get_mut(&ServiceKind::Php).unwrap().path_version = ACTIVE.into();
        let w = wanted(&settings);
        assert_eq!(w.len(), 1);
        assert!(w[0].1.contains("php-8.4.1") && w[0].1.contains("PHPRC"), "{}", w[0].1);

        settings.services.get_mut(&ServiceKind::Php).unwrap().path_version = "php-8.2.1".into();
        settings.services.get_mut(&ServiceKind::MySql).unwrap().path_version = ACTIVE.into();
        let w = wanted(&settings);
        let names: Vec<&str> = w.iter().map(|(c, _)| c.as_str()).collect();
        assert_eq!(names, ["php", "mysql", "mariadb"]);
        if cfg!(windows) {
            assert!(w[0].1.contains("php-8.2.1\\php.exe\" %*"), "{}", w[0].1);
        } else {
            assert!(w[0].1.starts_with("#!/bin/sh\n") && w[0].1.contains("php-8.2.1/php' \"$@\""), "{}", w[0].1);
        }

        let d = dir(&settings);
        assert!(sync(&settings).unwrap());
        assert!(d.join(shim_file("mariadb")).is_file());
        // Saved and read back.
        let again = Settings::from_ini(root.clone(), &crate::settings::parse_ini(&settings.to_ini_text()));
        assert_eq!(again.services[&ServiceKind::Php].path_version, "php-8.2.1");

        // A removed version and a service turned off lose their shims.
        settings.services.get_mut(&ServiceKind::Php).unwrap().path_version = "php-7.0.0".into();
        settings.services.get_mut(&ServiceKind::MySql).unwrap().path_version.clear();
        assert!(!sync(&settings).unwrap());
        assert!(!d.join(shim_file("php")).exists() && !d.join(shim_file("mysql")).exists());
        let _ = fs::remove_dir_all(&root);
    }
}
