//! Preferences > General > Backup: a zip (made with the system's tar) holding usr\sites.json,
//! usr\localwi.ini and, if present, usr\Procfile and bin\cronical\cronical.dat.
//! Not included: the CA and certificates (bound to this account), installed services, database
//! data and logs. Paths inside Localwi's folder are relative, so the zip works elsewhere; a
//! missing outside project folder is reported, not fatal.

use std::fs;
use std::path::{Path, PathBuf};

use crate::settings::{self, Ini};
use crate::sites::Site;

/// Procfile and cronical.dat only when they exist.
const SITES: &str = "sites.json";
const INI: &str = "localwi.ini";
const PROCFILE: &str = "Procfile";
const CRONICAL: &str = "cronical.dat";

/// Only known files are read.
#[derive(Default)]
pub struct Staged {
    pub sites: Option<String>,
    pub ini: Option<String>,
    pub procfile: Option<String>,
    pub cronical: Option<String>,
}

/// When an imported project has the same name or address as an existing one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Conflicts {
    /// Keep the existing project.
    Skip,
    /// The imported one replaces what it clashes with.
    Replace,
}

/// Shown in the import window before, and in the toast after.
#[derive(Default)]
pub struct Plan {
    pub sites: Vec<Site>,
    /// None: keep this computer's.
    pub ini: Option<Ini>,
    pub procfile: Option<String>,
    pub cronical: Option<String>,
    pub added: Vec<String>,
    pub replaced: Vec<String>,
    /// Skipped conflicts.
    pub skipped: Vec<String>,
    /// Unusable entries (no valid name or address).
    pub invalid: Vec<String>,
    /// Imported folders missing here (the projects still come in).
    pub missing_folders: Vec<String>,
}

impl Plan {
    /// "3 new, 1 replaced (2 skipped)".
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.added.is_empty() {
            parts.push(crate::trf!("{n} new", n = self.added.len()));
        }
        if !self.replaced.is_empty() {
            parts.push(crate::trf!("{n} replaced", n = self.replaced.len()));
        }
        if !self.skipped.is_empty() {
            parts.push(crate::trf!("{n} kept (import skipped)", n = self.skipped.len()));
        }
        if !self.invalid.is_empty() {
            parts.push(crate::trf!("{n} not usable", n = self.invalid.len()));
        }
        if parts.is_empty() {
            crate::i18n::tr("nothing to import")
        } else {
            parts.join(", ")
        }
    }
}

// ---------------------------------------------------------------- export

/// Overwrites `path`. Returns what went in.
pub fn export(path: &Path) -> Result<String, String> {
    let usr = settings::app_data_dir();
    let root = settings::home_dir();
    let staging = std::env::temp_dir().join(format!("localwi-export-{}", std::process::id()));
    let r = stage(&usr, &root, &staging).and_then(|names| zip(&staging, &names, path));
    let _ = fs::remove_dir_all(&staging);
    r
}

/// Returns the names copied.
fn stage(usr: &Path, root: &Path, staging: &Path) -> Result<Vec<String>, String> {
    fs::create_dir_all(staging).map_err(|e| e.to_string())?;
    let mut names = Vec::new();
    let mut copy = |src: PathBuf, name: &str, or_default: Option<&str>| -> Result<(), String> {
        match (src.is_file(), or_default) {
            (true, _) => fs::copy(&src, staging.join(name)).map(|_| ()).map_err(|e| e.to_string())?,
            (false, Some(d)) => fs::write(staging.join(name), d).map_err(|e| e.to_string())?,
            (false, None) => return Ok(()),
        }
        names.push(name.to_string());
        Ok(())
    };
    copy(usr.join(SITES), SITES, Some("[]"))?;
    copy(usr.join(INI), INI, Some(""))?;
    copy(crate::procfile::localwi_procfile(root), PROCFILE, None)?;
    copy(crate::cron::cronical_file(root), CRONICAL, None)?;
    Ok(names)
}

/// `tar -a -cf path -C staging names...` (bsdtar on Windows 10+ and macOS).
fn zip(staging: &Path, names: &[String], path: &Path) -> Result<String, String> {
    let mut tar = crate::services::system_cmd("tar");
    tar.arg("-a").arg("-cf").arg(path).arg("-C").arg(staging).args(names);
    crate::services::hide_window(&mut tar);
    let out = tar.output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(crate::trf!("Couldn't write the zip: {e}", e = String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(crate::trf!("Exported {n} file(s) to {file}.", n = names.len(), file = path.display()))
}

// ---------------------------------------------------------------- import

/// Only the four known names are read.
pub fn unpack(path: &Path) -> Result<Staged, String> {
    let staging = std::env::temp_dir().join(format!("localwi-import-{}", std::process::id()));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let mut tar = crate::services::system_cmd("tar");
    tar.arg("-xf").arg(path).arg("-C").arg(&staging);
    crate::services::hide_window(&mut tar);
    let out = tar.output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let _ = fs::remove_dir_all(&staging);
        return Err(crate::trf!("Couldn't read the zip: {e}", e = String::from_utf8_lossy(&out.stderr).trim()));
    }
    let staged = read_staged(&staging);
    let _ = fs::remove_dir_all(&staging);
    let staged = staged.ok_or_else(|| crate::i18n::tr("That zip has no Localwi configuration in it (no sites.json)."))?;
    Ok(staged)
}

/// Needs at least sites.json.
fn read_staged(dir: &Path) -> Option<Staged> {
    let read = |name: &str| fs::read_to_string(dir.join(name)).ok();
    let s = Staged { sites: read(SITES), ini: read(INI), procfile: read(PROCFILE), cronical: read(CRONICAL) };
    s.sites.as_ref()?;
    Some(s)
}

/// `with_prefs`: take the zip's preferences; `with_files`: its Procfile and cronical.dat.
pub fn plan(staged: &Staged, existing: &[Site], conflicts: Conflicts, with_prefs: bool, with_files: bool) -> Result<Plan, String> {
    let text = staged.sites.as_deref().ok_or_else(|| crate::i18n::tr("The zip's sites.json is missing."))?;
    let imported: Vec<Site> = serde_json::from_str(text).map_err(|e| crate::trf!("The zip's sites.json can't be read: {e}", e))?;
    let mut plan = Plan::default();
    let mut sites: Vec<Site> = existing.to_vec();
    for mut s in imported {
        if !s.root.trim().is_empty() {
            s.root = settings::from_home(&s.root).display().to_string();
        }
        if s.name.trim().is_empty() || !crate::services::name_is_valid(&s.name) || (s.has_address() && !crate::services::name_is_valid(s.host.trim())) {
            plan.invalid.push(if s.name.trim().is_empty() { crate::i18n::tr("(no name)") } else { s.name.clone() });
            continue;
        }
        let clash = |o: &Site| o.name.eq_ignore_ascii_case(&s.name) || (s.has_address() && o.host.eq_ignore_ascii_case(s.host.trim()));
        if sites.iter().any(clash) {
            match conflicts {
                Conflicts::Skip => {
                    plan.skipped.push(s.name.clone());
                    continue;
                }
                Conflicts::Replace => {
                    let names: Vec<String> = sites.iter().filter(|o| clash(o)).map(|o| o.name.clone()).collect();
                    plan.replaced.extend(names);
                    sites.retain(|o| !clash(o));
                }
            }
        }
        if s.kind != crate::sites::SiteKind::Proxy && !s.root.trim().is_empty() && !Path::new(&s.root).is_dir() {
            plan.missing_folders.push(format!("{} ({})", s.name, s.root));
        }
        plan.added.push(s.name.clone());
        sites.push(s);
    }
    plan.sites = sites;
    if with_prefs {
        plan.ini = staged.ini.as_deref().map(settings::parse_ini);
    }
    if with_files {
        plan.procfile = staged.procfile.clone();
        plan.cronical = staged.cronical.clone();
    }
    Ok(plan)
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::SiteKind;

    fn site(name: &str, host: &str, root: &str) -> Site {
        let settings = Settings::from_ini(PathBuf::from(r"C:\l"), &Default::default());
        let mut s = Site::new_default(&settings);
        s.name = name.into();
        s.host = host.into();
        s.kind = SiteKind::Static;
        s.root = root.into();
        s
    }

    fn staged(sites: &[Site]) -> Staged {
        Staged {
            sites: Some(serde_json::to_string(sites).unwrap()),
            ini: Some("[preferences]\nLanguage=pt-BR\n".into()),
            procfile: Some("worker: php artisan queue:work\n".into()),
            cronical: Some("* * * * * php artisan schedule:run\n".into()),
        }
    }

    use crate::settings::Settings;

    #[test]
    fn new_projects_come_in_and_conflicts_are_skipped_or_replaced() {
        let existing = vec![site("blog", "blog.test", r"C:\www\blog"), site("shop", "shop.test", r"C:\www\shop")];
        let imported = vec![
            site("docs", "docs.test", r"C:\www\docs"),
            site("Blog", "blog2.test", r"C:\www\blog2"), // same name, other address
            site("api", "shop.test", r"C:\www\api"),     // same address, other name
        ];
        // Skip: the two clashing ones stay; the new one comes in.
        let p = plan(&staged(&imported), &existing, Conflicts::Skip, true, true).unwrap();
        assert_eq!(p.added, ["docs"]);
        assert_eq!(p.skipped, ["Blog", "api"]);
        assert_eq!(p.sites.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["blog", "shop", "docs"]);
        assert!(p.ini.is_some() && p.procfile.is_some() && p.cronical.is_some());
        // Replace: imported ones take the place of what they clash with.
        let p = plan(&staged(&imported), &existing, Conflicts::Replace, false, false).unwrap();
        assert_eq!(p.added, ["docs", "Blog", "api"]);
        assert_eq!(p.replaced, ["blog", "shop"]);
        assert_eq!(p.sites.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["docs", "Blog", "api"]);
        assert!(p.ini.is_none() && p.procfile.is_none() && p.cronical.is_none());
    }

    #[test]
    fn invalid_and_missing_folders_are_reported() {
        let dir = std::env::temp_dir().join(format!("localwi-backup-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let ok = site("here", "here.test", &dir.display().to_string());
        let gone = site("gone", "gone.test", &dir.join("nope").display().to_string());
        let mut bad = site("ok", "ok.test", "");
        bad.name = "not a name!".into();
        let mut bad_host = site("bad2", "not a host!", "");
        bad_host.kind = SiteKind::Php;
        let p = plan(&staged(&[ok, gone, bad, bad_host]), &[], Conflicts::Skip, false, false).unwrap();
        assert_eq!(p.added, ["here", "gone"]);
        assert_eq!(p.invalid, ["not a name!", "bad2"]);
        assert_eq!(p.missing_folders.len(), 1);
        assert!(p.missing_folders[0].starts_with("gone ("), "{}", p.missing_folders[0]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn staged_needs_a_sites_json() {
        let dir = std::env::temp_dir().join(format!("localwi-staged-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert!(read_staged(&dir).is_none());
        fs::write(dir.join(SITES), "[]").unwrap();
        let s = read_staged(&dir).unwrap();
        assert_eq!(s.sites.as_deref(), Some("[]"));
        assert!(s.ini.is_none());
        let _ = fs::remove_dir_all(&dir);
        // A broken sites.json is an error, not a panic.
        let bad = Staged { sites: Some("nope".into()), ..Default::default() };
        assert!(plan(&bad, &[], Conflicts::Skip, false, false).is_err());
    }

    /// Real zip out and back in with the system's tar (alone: it sets LOCALWI_HOME).
    #[test]
    #[ignore = "sets LOCALWI_HOME; run alone: cargo test backup_roundtrip -- --ignored"]
    fn backup_roundtrip() {
        let home = std::env::temp_dir().join(format!("localwi-home-{}", std::process::id()));
        let zip = std::env::temp_dir().join(format!("localwi-backup-{}.zip", std::process::id()));
        fs::create_dir_all(home.join("usr")).unwrap();
        fs::create_dir_all(home.join("bin").join("cronical")).unwrap();
        fs::write(home.join("usr").join(SITES), r#"[{"name":"a"}]"#).unwrap();
        fs::write(home.join("usr").join(INI), "[preferences]\n").unwrap();
        fs::write(home.join("usr").join(PROCFILE), "x: y\n").unwrap();
        fs::write(home.join("bin").join("cronical").join(CRONICAL), "* * * * * x\n").unwrap();
        std::env::set_var("LOCALWI_HOME", &home);
        let made = export(&zip);
        std::env::remove_var("LOCALWI_HOME");
        made.unwrap();
        let s = unpack(&zip).unwrap();
        assert_eq!(s.sites.as_deref(), Some(r#"[{"name":"a"}]"#));
        assert_eq!(s.ini.as_deref(), Some("[preferences]\n"));
        assert_eq!(s.procfile.as_deref(), Some("x: y\n"));
        assert_eq!(s.cronical.as_deref(), Some("* * * * * x\n"));
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_file(&zip);
    }
}
