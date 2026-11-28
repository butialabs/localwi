//! Latest releases (Packagist, npm registry) and known vulnerabilities of installed versions
//! (OSV.dev, which includes GitHub advisories), cached in usr\modules\security\upstream.json.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::scan::Eco;
use crate::modules::wordpress::status;

/// Hours before a latest version is fetched again.
const LATEST_HOURS: i64 = 6;
/// Hours before a version's advisories are fetched again.
const VULN_HOURS: i64 = 12;
/// Days an advisory's details are kept.
const DETAIL_DAYS: i64 = 7;
/// Packages per OSV query (its limit is 1000).
const BATCH: usize = 500;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Advisory {
    pub id: String,
    /// CVE numbers and the like.
    pub aliases: Vec<String>,
    pub summary: String,
    /// "CRITICAL", "HIGH", "MODERATE", "LOW", or "" when unrated.
    pub severity: String,
    /// Fixed versions by "<eco>:<name>".
    pub fixed: HashMap<String, Vec<String>>,
}

impl Advisory {
    pub fn link(&self) -> String {
        format!("https://osv.dev/vulnerability/{}", self.id)
    }

    /// The first fixing release after `installed`.
    pub fn fixed_for(&self, eco: Eco, name: &str, installed: &str) -> Option<String> {
        let mut v: Vec<&String> = self.fixed.get(&pkg_key(eco, name))?.iter().filter(|f| status::compare(f, installed).is_gt()).collect();
        v.sort_by(|a, b| status::compare(a, b));
        v.first().map(|s| s.to_string())
    }

    /// Critical 4 ... unrated 0.
    pub fn rank(&self) -> u8 {
        match self.severity.as_str() {
            "CRITICAL" => 4,
            "HIGH" => 3,
            "MODERATE" | "MEDIUM" => 2,
            "LOW" => 1,
            _ => 0,
        }
    }

    pub fn severity_label(&self) -> &'static str {
        match self.rank() {
            4 => "Critical",
            3 => "High",
            2 => "Moderate",
            1 => "Low",
            _ => "Not rated",
        }
    }
}

pub fn pkg_key(eco: Eco, name: &str) -> String {
    format!("{}:{}", eco.key(), name.to_lowercase())
}

pub fn ver_key(eco: Eco, name: &str, version: &str) -> String {
    format!("{}@{version}", pkg_key(eco, name))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Cache {
    /// "<eco>:<name>" -> (latest stable release, fetched at).
    pub latest: HashMap<String, (Option<String>, i64)>,
    /// "<eco>:<name>@<version>" -> (advisory ids, fetched at).
    pub vulns: HashMap<String, (Vec<String>, i64)>,
    /// id -> (details, fetched at).
    pub advisories: HashMap<String, (Advisory, i64)>,
}

use crate::modules::now;

impl Cache {
    pub fn load() -> Cache {
        crate::modules::load_json(crate::modules::ModuleKind::Security, "upstream.json")
    }

    pub fn save(&self) {
        crate::modules::save_json(crate::modules::ModuleKind::Security, "upstream.json", self);
    }

    pub fn latest_of(&self, eco: Eco, name: &str) -> Option<&str> {
        self.latest.get(&pkg_key(eco, name)).and_then(|(v, _)| v.as_deref())
    }

    pub fn advisories_of(&self, eco: Eco, name: &str, version: &str) -> Vec<&Advisory> {
        self.vulns
            .get(&ver_key(eco, name, version))
            .map(|(ids, _)| ids.iter().filter_map(|id| self.advisories.get(id).map(|(a, _)| a)).collect())
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Needs {
    /// Direct packages: their latest release.
    pub latest: BTreeSet<(Eco, String)>,
    /// Every installed version: its advisories.
    pub versions: BTreeSet<(Eco, String, String)>,
}

/// Safe to put in a registry URL.
pub fn safe_name(eco: Eco, name: &str) -> bool {
    let ok_chars = name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '@'));
    let slashes = name.matches('/').count();
    ok_chars
        && !name.contains("..")
        && match eco {
            Eco::Composer => slashes == 1 && !name.starts_with('/') && !name.contains('@'),
            Eco::Npm => (slashes == 0 && !name.starts_with('@')) || (slashes == 1 && name.starts_with('@')),
        }
}

/// What needs fetching again.
type Stale = (Vec<(Eco, String)>, Vec<(Eco, String, String)>);

/// Refresh the cache for `needs`; `progress(done, total)`. Returns the errors.
pub fn refresh(cache: &Arc<Mutex<Cache>>, needs: &Needs, cancel: &crate::modules::AuditCancel, progress: &(dyn Fn(usize, usize) + Sync)) -> Vec<String> {
    if cancel.requested() {
        return Vec::new();
    }
    let t = now();
    let (stale_latest, stale_vers): Stale = {
        let c = cache.lock().map(|c| c.clone()).unwrap_or_default();
        (
            needs
                .latest
                .iter()
                .filter(|(e, n)| safe_name(*e, n))
                .filter(|(e, n)| c.latest.get(&pkg_key(*e, n)).is_none_or(|(_, at)| t - at > LATEST_HOURS * 3600))
                .cloned()
                .collect(),
            needs.versions.iter().filter(|(e, n, v)| c.vulns.get(&ver_key(*e, n, v)).is_none_or(|(_, at)| t - at > VULN_HOURS * 3600)).cloned().collect(),
        )
    };
    let mut errors = Vec::new();

    // Advisories per installed version: OSV's batch query.
    let batches: Vec<&[(Eco, String, String)]> = stale_vers.chunks(BATCH).collect();
    let total = stale_latest.len() + batches.len();
    let done = Arc::new(Mutex::new(0usize));
    let tick = || {
        if let Ok(mut d) = done.lock() {
            *d += 1;
            progress(*d, total.max(1));
        }
    };
    for chunk in batches {
        if cancel.requested() {
            return errors;
        }
        match osv_batch(chunk) {
            Ok(found) => {
                if let Ok(mut c) = cache.lock() {
                    for ((e, n, v), ids) in chunk.iter().zip(found) {
                        c.vulns.insert(ver_key(*e, n, v), (ids, t));
                    }
                }
            }
            Err(e) => errors.push(e),
        }
        tick();
    }

    // Each advisory's details (cached a week), and each latest release.
    let wanted_ids: Vec<String> = {
        let c = cache.lock().map(|c| c.clone()).unwrap_or_default();
        let mut ids: BTreeSet<String> = BTreeSet::new();
        for (e, n, v) in &needs.versions {
            if let Some((l, _)) = c.vulns.get(&ver_key(*e, n, v)) {
                ids.extend(l.iter().cloned());
            }
        }
        ids.into_iter().filter(|id| c.advisories.get(id).is_none_or(|(_, at)| t - at > DETAIL_DAYS * 86400)).collect()
    };
    enum Job {
        Latest(Eco, String),
        Detail(String),
    }
    let jobs: Vec<Job> = stale_latest.into_iter().map(|(e, n)| Job::Latest(e, n)).chain(wanted_ids.into_iter().map(Job::Detail)).collect();
    let total2 = jobs.len();
    let queue = Arc::new(Mutex::new(jobs));
    let errs = Arc::new(Mutex::new(Vec::<String>::new()));
    let done2 = Arc::new(Mutex::new(0usize));
    std::thread::scope(|sc| {
        for _ in 0..6 {
            let (queue, errs, done2) = (queue.clone(), errs.clone(), done2.clone());
            sc.spawn(move || {
                while let Some(job) = queue.lock().ok().and_then(|mut q| q.pop()) {
                    if cancel.requested() {
                        break;
                    }
                    match job {
                        Job::Latest(e, n) => match latest(e, &n) {
                            Ok(v) => {
                                if let Ok(mut c) = cache.lock() {
                                    c.latest.insert(pkg_key(e, &n), (v, t));
                                }
                            }
                            Err(err) => {
                                if let Ok(mut x) = errs.lock() {
                                    x.push(err);
                                }
                            }
                        },
                        Job::Detail(id) => match advisory(&id) {
                            Ok(a) => {
                                if let Ok(mut c) = cache.lock() {
                                    c.advisories.insert(id, (a, t));
                                }
                            }
                            Err(err) => {
                                if let Ok(mut x) = errs.lock() {
                                    x.push(err);
                                }
                            }
                        },
                    }
                    if let Ok(mut d) = done2.lock() {
                        *d += 1;
                        progress(*d, total2.max(1));
                    }
                }
            });
        }
    });
    errors.extend(errs.lock().map(|e| e.clone()).unwrap_or_default());
    errors
}

/// Advisory ids per package version, in order.
fn osv_batch(chunk: &[(Eco, String, String)]) -> Result<Vec<Vec<String>>, String> {
    let queries: Vec<Value> = chunk.iter().map(|(e, n, v)| serde_json::json!({ "package": { "ecosystem": e.osv(), "name": n }, "version": v })).collect();
    let body = serde_json::json!({ "queries": queries }).to_string();
    let (code, text) = crate::catalog::post_json("https://api.osv.dev/v1/querybatch", &body)?;
    if code != 200 {
        return Err(format!("OSV.dev answered {code}"));
    }
    let v: Value = serde_json::from_str(&text).map_err(|_| "OSV.dev's answer couldn't be read.".to_string())?;
    let results = v.get("results").and_then(Value::as_array).ok_or("OSV.dev's answer has no results.")?;
    Ok(parse_batch(results, chunk.len()))
}

fn parse_batch(results: &[Value], n: usize) -> Vec<Vec<String>> {
    (0..n)
        .map(|i| {
            results
                .get(i)
                .and_then(|r| r.get("vulns"))
                .and_then(Value::as_array)
                .map(|l| l.iter().filter_map(|x| x.get("id").and_then(Value::as_str).map(str::to_string)).collect())
                .unwrap_or_default()
        })
        .collect()
}

fn advisory(id: &str) -> Result<Advisory, String> {
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') {
        return Err(format!("Odd advisory id {id}"));
    }
    let (code, text) = crate::catalog::fetch_status(&format!("https://api.osv.dev/v1/vulns/{id}"))?;
    if code != 200 {
        return Err(format!("OSV.dev answered {code} for {id}"));
    }
    let v: Value = serde_json::from_str(&text).map_err(|_| format!("OSV.dev's answer for {id} couldn't be read."))?;
    Ok(parse_advisory(&v))
}

pub fn parse_advisory(v: &Value) -> Advisory {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut fixed: HashMap<String, Vec<String>> = HashMap::new();
    for a in v.get("affected").and_then(Value::as_array).into_iter().flatten() {
        let (Some(eco), Some(name)) = (a.pointer("/package/ecosystem").and_then(Value::as_str), a.pointer("/package/name").and_then(Value::as_str)) else {
            continue;
        };
        let eco = match eco {
            "Packagist" => Eco::Composer,
            "npm" => Eco::Npm,
            _ => continue,
        };
        let list = fixed.entry(pkg_key(eco, name)).or_default();
        for r in a.get("ranges").and_then(Value::as_array).into_iter().flatten() {
            for e in r.get("events").and_then(Value::as_array).into_iter().flatten() {
                if let Some(f) = e.get("fixed").and_then(Value::as_str) {
                    list.push(super::scan::clean_version(f));
                }
            }
        }
    }
    let mut summary = s("summary");
    if summary.is_empty() {
        summary = s("details").lines().next().unwrap_or("").chars().take(200).collect();
    }
    Advisory {
        id: s("id"),
        aliases: v.get("aliases").and_then(Value::as_array).map(|l| l.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
        summary,
        severity: v.pointer("/database_specific/severity").and_then(Value::as_str).unwrap_or("").to_uppercase(),
        fixed,
    }
}

/// Latest stable release (None: not in the registry).
fn latest(eco: Eco, name: &str) -> Result<Option<String>, String> {
    match eco {
        Eco::Composer => {
            let (code, text) = crate::catalog::fetch_status(&format!("https://repo.packagist.org/p2/{}.json", name.to_lowercase()))?;
            if code == 404 {
                return Ok(None);
            }
            if code != 200 {
                return Err(format!("Packagist answered {code} for {name}"));
            }
            let v: Value = serde_json::from_str(&text).map_err(|_| format!("Packagist's answer for {name} couldn't be read."))?;
            Ok(packagist_latest(&v, name))
        }
        Eco::Npm => {
            let url = format!("https://registry.npmjs.org/{}", name.replacen('/', "%2f", 1));
            let (code, text) = crate::catalog::fetch_status_accept(&url, "application/vnd.npm.install-v1+json")?;
            if code == 404 {
                return Ok(None);
            }
            if code != 200 {
                return Err(format!("The npm registry answered {code} for {name}"));
            }
            let v: Value = serde_json::from_str(&text).map_err(|_| format!("The npm registry's answer for {name} couldn't be read."))?;
            Ok(v.pointer("/dist-tags/latest").and_then(Value::as_str).map(super::scan::clean_version))
        }
    }
}

/// Newest stable version in Packagist's p2 answer.
pub fn packagist_latest(v: &Value, name: &str) -> Option<String> {
    let list = v.get("packages")?.get(name.to_lowercase())?.as_array()?;
    list.iter()
        .filter_map(|p| p.get("version").and_then(Value::as_str))
        .map(super::scan::clean_version)
        .filter(|ver| stable(ver))
        .max_by(|a, b| status::compare(a, b))
}

/// "7.4.0" yes; "7.5.0-beta1", "dev-main", "2.x-dev" no.
pub fn stable(v: &str) -> bool {
    v.starts_with(|c: char| c.is_ascii_digit()) && v.chars().all(|c| c.is_ascii_digit() || c == '.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osv_answers() {
        let adv = serde_json::json!({
            "id": "GHSA-29mw-wpgm-hmr9", "summary": "ReDoS in lodash", "aliases": ["CVE-2020-28500"],
            "database_specific": {"severity": "MODERATE"},
            "affected": [{"package": {"ecosystem": "npm", "name": "lodash"},
                "ranges": [{"type": "SEMVER", "events": [{"introduced": "4.0.0"}, {"fixed": "4.17.21"}]}]}]
        });
        let a = parse_advisory(&adv);
        assert_eq!(a.rank(), 2);
        assert_eq!(a.fixed_for(Eco::Npm, "lodash", "4.17.15").as_deref(), Some("4.17.21"));
        assert_eq!(a.fixed_for(Eco::Npm, "lodash", "4.17.21"), None);
        assert_eq!(a.fixed_for(Eco::Composer, "lodash", "1.0"), None);

        let batch = serde_json::json!([{"vulns": [{"id": "A"}, {"id": "B"}]}, {}]);
        assert_eq!(parse_batch(batch.as_array().unwrap(), 2), vec![vec!["A".to_string(), "B".to_string()], vec![]]);
    }

    #[test]
    fn packagist_newest_stable() {
        let v = serde_json::json!({"packages": {"guzzlehttp/guzzle": [
            {"version": "8.0.0-beta1"}, {"version": "7.10.0"}, {"version": "v7.9.2"}, {"version": "dev-master"}
        ]}});
        assert_eq!(packagist_latest(&v, "guzzlehttp/guzzle").as_deref(), Some("7.10.0"));
    }

    #[test]
    fn names_that_can_be_asked() {
        assert!(safe_name(Eco::Composer, "guzzlehttp/guzzle"));
        assert!(!safe_name(Eco::Composer, "../x"));
        assert!(safe_name(Eco::Npm, "@types/node"));
        assert!(safe_name(Eco::Npm, "lodash"));
        assert!(!safe_name(Eco::Npm, "a/b"));
        assert!(!safe_name(Eco::Npm, "x?y"));
    }

    /// Live: OSV, Packagist and npm (LOCALWI_NET_TESTS=1).
    #[test]
    #[ignore]
    fn live_sources() {
        let cache = Arc::new(Mutex::new(Cache::default()));
        let mut needs = Needs::default();
        needs.latest.insert((Eco::Composer, "guzzlehttp/guzzle".into()));
        needs.latest.insert((Eco::Npm, "lodash".into()));
        needs.versions.insert((Eco::Npm, "lodash".into(), "4.17.15".into()));
        needs.versions.insert((Eco::Composer, "guzzlehttp/guzzle".into(), "7.4.0".into()));
        let errors = refresh(&cache, &needs, &Default::default(), &|_, _| {});
        assert!(errors.is_empty(), "{errors:?}");
        let c = cache.lock().unwrap();
        assert!(c.latest_of(Eco::Composer, "guzzlehttp/guzzle").is_some());
        assert!(c.latest_of(Eco::Npm, "lodash").is_some());
        let lod = c.advisories_of(Eco::Npm, "lodash", "4.17.15");
        assert!(!lod.is_empty());
        assert!(lod.iter().any(|a| a.fixed_for(Eco::Npm, "lodash", "4.17.15").is_some()));
        assert!(!c.advisories_of(Eco::Composer, "guzzlehttp/guzzle", "7.4.0").is_empty());
    }
}
