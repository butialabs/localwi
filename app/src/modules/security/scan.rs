//! Installed packages from composer.lock (+ composer.json) and package-lock.json (+ package.json).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Eco {
    Composer,
    Npm,
}

impl Eco {
    pub const ALL: [Eco; 2] = [Eco::Composer, Eco::Npm];

    pub fn label(self) -> &'static str {
        match self {
            Eco::Composer => "Composer",
            Eco::Npm => "NPM",
        }
    }
    /// OSV's ecosystem name.
    pub fn osv(self) -> &'static str {
        match self {
            Eco::Composer => "Packagist",
            Eco::Npm => "npm",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Eco::Composer => "composer",
            Eco::Npm => "npm",
        }
    }
    pub fn manifest(self) -> &'static str {
        match self {
            Eco::Composer => "composer.json",
            Eco::Npm => "package.json",
        }
    }
    pub fn lock(self) -> &'static str {
        match self {
            Eco::Composer => "composer.lock",
            Eco::Npm => "package-lock.json",
        }
    }
    /// The tool that makes the lock file.
    pub fn install_hint(self) -> &'static str {
        match self {
            Eco::Composer => "composer install",
            Eco::Npm => "npm install",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pkg {
    pub name: String,
    /// As locked, without a leading "v".
    pub version: String,
    /// require-dev / devDependencies.
    pub dev: bool,
    /// In the project's manifest, not only required by another package.
    pub direct: bool,
    /// Manifest constraint of direct ones ("^7.4", "~1.2").
    pub constraint: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EcoScan {
    pub packages: Vec<Pkg>,
    /// Why it couldn't be read (no lock file, broken JSON).
    pub error: Option<String>,
}

/// Ecosystems with a manifest or lock file in the folder.
pub fn detect(root: &Path) -> Vec<Eco> {
    Eco::ALL.into_iter().filter(|e| root.join(e.manifest()).is_file() || root.join(e.lock()).is_file()).collect()
}

pub fn scan(root: &Path, eco: Eco) -> EcoScan {
    let lock = root.join(eco.lock());
    let Ok(text) = fs::read_to_string(&lock) else {
        return EcoScan { packages: Vec::new(), error: Some(format!("No {}: run {} first.", eco.lock(), eco.install_hint())) };
    };
    let Ok(lock) = serde_json::from_str::<Value>(&text) else {
        return EcoScan { packages: Vec::new(), error: Some(format!("{} couldn't be read.", eco.lock())) };
    };
    let manifest = fs::read_to_string(root.join(eco.manifest())).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
    let packages = match eco {
        Eco::Composer => composer_packages(&lock, &manifest),
        Eco::Npm => npm_packages(&lock, &manifest),
    };
    EcoScan { packages, error: None }
}

/// "v7.4.0" -> "7.4.0".
pub fn clean_version(v: &str) -> String {
    let v = v.trim();
    match v.strip_prefix(['v', 'V']) {
        Some(rest) if rest.starts_with(|c: char| c.is_ascii_digit()) => rest.to_string(),
        _ => v.to_string(),
    }
}

/// name -> (constraint, dev)
fn wanted(manifest: &Value, sections: &[(&str, bool)]) -> BTreeMap<String, (String, bool)> {
    let mut out = BTreeMap::new();
    for (sec, dev) in sections {
        if let Some(m) = manifest.get(*sec).and_then(Value::as_object) {
            for (k, v) in m {
                out.entry(k.to_lowercase()).or_insert((v.as_str().unwrap_or("").to_string(), *dev));
            }
        }
    }
    out
}

fn composer_packages(lock: &Value, manifest: &Value) -> Vec<Pkg> {
    let want = wanted(manifest, &[("require", false), ("require-dev", true)]);
    let mut out = Vec::new();
    for (sec, dev) in [("packages", false), ("packages-dev", true)] {
        for p in lock.get(sec).and_then(Value::as_array).into_iter().flatten() {
            let (Some(name), Some(version)) = (p.get("name").and_then(Value::as_str), p.get("version").and_then(Value::as_str)) else { continue };
            let w = want.get(&name.to_lowercase());
            out.push(Pkg { name: name.to_string(), version: clean_version(version), dev, direct: w.is_some(), constraint: w.map(|(c, _)| c.clone()) });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn npm_packages(lock: &Value, manifest: &Value) -> Vec<Pkg> {
    let want = wanted(manifest, &[("dependencies", false), ("optionalDependencies", false), ("devDependencies", true)]);
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    let mut add = |name: &str, version: &str, dev: bool, top: bool| {
        if name.is_empty() || version.is_empty() || !seen.insert((name.to_string(), version.to_string())) {
            return;
        }
        // Direct: in package.json and at the top of node_modules.
        let w = want.get(&name.to_lowercase()).filter(|_| top);
        out.push(Pkg { name: name.to_string(), version: clean_version(version), dev, direct: w.is_some(), constraint: w.map(|(c, _)| c.clone()) });
    };
    if let Some(pkgs) = lock.get("packages").and_then(Value::as_object) {
        // lockfileVersion 2 and 3: "node_modules/a", "node_modules/a/node_modules/b".
        for (path, p) in pkgs {
            let Some(i) = path.rfind("node_modules/") else { continue };
            if p.get("link").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let name = p.get("name").and_then(Value::as_str).unwrap_or(&path[i + "node_modules/".len()..]);
            let version = p.get("version").and_then(Value::as_str).unwrap_or("");
            let dev = p.get("dev").and_then(Value::as_bool).unwrap_or(false);
            add(name, version, dev, i == 0);
        }
    } else if let Some(deps) = lock.get("dependencies").and_then(Value::as_object) {
        // lockfileVersion 1: a tree.
        fn walk(deps: &serde_json::Map<String, Value>, top: bool, add: &mut dyn FnMut(&str, &str, bool, bool)) {
            for (name, d) in deps {
                let version = d.get("version").and_then(Value::as_str).unwrap_or("");
                // "file:" and git versions aren't registry versions.
                if version.starts_with(|c: char| c.is_ascii_digit()) {
                    add(name, version, d.get("dev").and_then(Value::as_bool).unwrap_or(false), top);
                }
                if let Some(sub) = d.get("dependencies").and_then(Value::as_object) {
                    walk(sub, false, add);
                }
            }
        }
        walk(deps, true, &mut add);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.version.cmp(&b.version)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("localwi-scan-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn composer_lock() {
        let d = dir("composer");
        fs::write(d.join("composer.json"), r#"{"require":{"php":"^8.2","guzzlehttp/guzzle":"^7.4"},"require-dev":{"phpunit/phpunit":"^10"}}"#).unwrap();
        fs::write(
            d.join("composer.lock"),
            r#"{"packages":[{"name":"guzzlehttp/guzzle","version":"7.4.0"},{"name":"psr/log","version":"v3.0.0"}],
                "packages-dev":[{"name":"phpunit/phpunit","version":"10.5.1"}]}"#,
        )
        .unwrap();
        assert_eq!(detect(&d), [Eco::Composer]);
        let s = scan(&d, Eco::Composer);
        assert_eq!(s.error, None);
        let g = s.packages.iter().find(|p| p.name == "guzzlehttp/guzzle").unwrap();
        assert!(g.direct && !g.dev && g.constraint.as_deref() == Some("^7.4"));
        let l = s.packages.iter().find(|p| p.name == "psr/log").unwrap();
        assert!(!l.direct && l.version == "3.0.0");
        assert!(s.packages.iter().find(|p| p.name == "phpunit/phpunit").unwrap().dev);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn npm_lock_v3_and_v1() {
        let d = dir("npm");
        fs::write(d.join("package.json"), r#"{"dependencies":{"lodash":"^4.17.0"},"devDependencies":{"vite":"^5"}}"#).unwrap();
        fs::write(
            d.join("package-lock.json"),
            r#"{"lockfileVersion":3,"packages":{"":{"name":"app"},
                "node_modules/lodash":{"version":"4.17.15"},
                "node_modules/vite":{"version":"5.0.0","dev":true},
                "node_modules/vite/node_modules/lodash":{"version":"4.17.10","dev":true},
                "node_modules/@scope/x":{"version":"1.0.0"},
                "node_modules/local":{"resolved":"../local","link":true}}}"#,
        )
        .unwrap();
        let s = scan(&d, Eco::Npm);
        let lod: Vec<&Pkg> = s.packages.iter().filter(|p| p.name == "lodash").collect();
        assert_eq!(lod.len(), 2);
        assert!(lod.iter().any(|p| p.version == "4.17.15" && p.direct));
        assert!(lod.iter().any(|p| p.version == "4.17.10" && !p.direct && p.dev));
        assert!(s.packages.iter().any(|p| p.name == "@scope/x"));
        assert!(!s.packages.iter().any(|p| p.name == "local"));

        fs::write(
            d.join("package-lock.json"),
            r#"{"lockfileVersion":1,"dependencies":{"lodash":{"version":"4.17.15","dependencies":{"x":{"version":"1.0.0"}}}}}"#,
        )
        .unwrap();
        let s = scan(&d, Eco::Npm);
        assert_eq!(s.packages.len(), 2);
        assert!(s.packages.iter().any(|p| p.name == "lodash" && p.direct));

        fs::remove_file(d.join("package-lock.json")).unwrap();
        assert!(scan(&d, Eco::Npm).error.unwrap().contains("npm install"));
        let _ = fs::remove_dir_all(&d);
    }
}
