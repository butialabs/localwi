//! Public sources, cached in usr\modules\wordpress\upstream.json:
//! - wordpress.org: latest core; each plugin's and theme's latest version, closure, Requires
//!   PHP and Tested up to;
//! - GitHub: ClassicPress's latest release;
//! - endoflife.date: PHP release cycles;
//! - wpvulnerability.net: known vulnerabilities in core, plugins and themes (free, no key;
//!   gathers CVE, WPScan and Wordfence reports).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use super::status::{self, Cycle};

/// Versions and closures: 6 hours. Vulnerabilities: 12 hours.
const TTL_VERSIONS: i64 = 6 * 3600;
const TTL_VULNS: i64 = 12 * 3600;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub latest: Option<String>,
    pub closed: bool,
    pub requires_php: Option<String>,
    pub tested: Option<String>,
    pub at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Vuln {
    pub title: String,
    pub min: Option<String>,
    pub min_op: Option<String>,
    pub max: Option<String>,
    pub max_op: Option<String>,
    /// No fixed version yet.
    pub unfixed: bool,
    /// critical / high / medium / low / "".
    pub severity: String,
    pub link: Option<String>,
}

impl Vuln {
    /// `version` is in the affected range.
    pub fn affects(&self, version: &str) -> bool {
        let test = |op: &Option<String>, bound: &Option<String>| -> bool {
            let (Some(op), Some(b)) = (op.as_deref(), bound.as_deref()) else { return true };
            let c = status::compare(version, b);
            match op {
                "lt" => c.is_lt(),
                "le" => c.is_le(),
                "gt" => c.is_gt(),
                "ge" => c.is_ge(),
                "eq" => c.is_eq(),
                _ => true,
            }
        };
        if self.max.is_none() && self.min.is_none() {
            return self.unfixed;
        }
        test(&self.min_op, &self.min) && test(&self.max_op, &self.max)
    }

    /// Critical 100 ... low 30.
    pub fn weight(&self) -> u32 {
        match self.severity.as_str() {
            "critical" => 100,
            "high" => 85,
            "medium" => 55,
            "low" => 30,
            _ => 55,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Cache {
    pub core_latest: Option<(String, i64)>,
    #[serde(default)]
    pub cp_latest: Option<(String, i64)>,
    pub php: Option<(Vec<Cycle>, i64)>,
    /// "plugin:akismet", "theme:twentytwentyfive"
    pub items: HashMap<String, Item>,
    /// "plugin:akismet", "theme:x", "core:6.8.1"
    pub vulns: HashMap<String, (Vec<Vuln>, i64)>,
}

use crate::modules::now;

impl Cache {
    pub fn load() -> Cache {
        crate::modules::load_json(crate::modules::ModuleKind::WordPress, "upstream.json")
    }
    pub fn save(&self) {
        crate::modules::save_json(crate::modules::ModuleKind::WordPress, "upstream.json", self);
    }
}

/// Only plain slugs go into a URL.
pub fn safe_slug(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

fn json(url: &str) -> Result<(u16, serde_json::Value), String> {
    let (code, body) = crate::catalog::fetch_status(url)?;
    let v = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
    Ok((code, v))
}

fn s(v: &serde_json::Value, k: &str) -> Option<String> {
    match v.get(k)? {
        serde_json::Value::String(x) if !x.trim().is_empty() => Some(x.trim().to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn parse_wporg(code: u16, v: &serde_json::Value) -> Item {
    let closed = v.get("closed").and_then(|x| x.as_bool()).unwrap_or(false) || s(v, "error").as_deref() == Some("closed");
    if closed {
        return Item { latest: s(v, "version"), closed: true, at: now(), ..Default::default() };
    }
    // Not on wordpress.org (premium or custom): nothing to compare with.
    if code == 404 || v.get("error").is_some() {
        return Item { at: now(), ..Default::default() };
    }
    Item { latest: s(v, "version"), requires_php: s(v, "requires_php"), tested: s(v, "tested"), at: now(), ..Default::default() }
}

/// wpvulnerability.net's "vulnerability" list.
pub fn parse_vulns(v: &serde_json::Value) -> Vec<Vuln> {
    let Some(list) = v.get("data").and_then(|d| d.get("vulnerability")).and_then(|l| l.as_array()) else { return Vec::new() };
    list.iter()
        .map(|x| {
            let op = x.get("operator").cloned().unwrap_or_default();
            let cvss = x.get("impact").and_then(|i| i.get("cvss3").or_else(|| i.get("cvss")));
            // Prefer a report with a written title (Wordfence, WPScan) over a bare CVE id.
            let sources = x.get("source").and_then(|s| s.as_array()).cloned().unwrap_or_default();
            let source = sources
                .iter()
                .find(|s| s.get("name").and_then(|n| n.as_str()).is_some_and(|n| !n.starts_with("CVE-")))
                .or(sources.first())
                .cloned()
                .unwrap_or_default();
            Vuln {
                // Core entries are named by version only; the report's title says more.
                title: {
                    let t = s(x, "name").filter(|n| !status::is_valid(n)).or_else(|| s(&source, "name")).or_else(|| s(x, "name")).unwrap_or_default();
                    // A bare CVE id says nothing: add the start of its description.
                    let t = match s(&source, "description").filter(|_| t.starts_with("CVE-")) {
                        Some(d) => {
                            let d = d.trim_start_matches("[en]").trim();
                            let short: String = d.chars().take(110).collect();
                            format!("{t}: {short}{}", if d.chars().count() > 110 { "\u{2026}" } else { "" })
                        }
                        None => t,
                    };
                    decode_entities(&t)
                },
                min: s(&op, "min_version"),
                min_op: s(&op, "min_operator"),
                max: s(&op, "max_version"),
                max_op: s(&op, "max_operator"),
                unfixed: s(&op, "unfixed").as_deref() == Some("1"),
                severity: cvss
                    .and_then(|c| s(c, "severity"))
                    .map(|v| match v.as_str() {
                        "c" => "critical".to_string(),
                        "h" => "high".to_string(),
                        "m" => "medium".to_string(),
                        "l" => "low".to_string(),
                        o => o.to_lowercase(),
                    })
                    .unwrap_or_default(),
                link: s(&source, "link"),
            }
        })
        .collect()
}

/// &amp; &lt; &gt; &quot; &#8211; &#x2013;
pub fn decode_entities(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail.find(';').filter(|e| *e <= 10);
        let decoded = end.and_then(|e| {
            let ent = &tail[1..e];
            match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#039" => Some('\''),
                _ => ent
                    .strip_prefix("#x")
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32),
            }
            .map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &tail[e + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Need {
    Core,
    ClassicPress,
    Php,
    Item(String),  // "plugin:slug"
    Vulns(String), // "plugin:slug", "core:6.8.1"
}

fn fetch(need: &Need) -> Result<FetchResult, String> {
    match need {
        Need::Core => {
            let (_, v) = json("https://api.wordpress.org/core/version-check/1.7/")?;
            let latest = v.get("offers").and_then(|o| o.get(0)).and_then(|o| s(o, "version")).ok_or("version-check without offers")?;
            Ok(FetchResult::Core(latest))
        }
        Need::ClassicPress => {
            let (code, v) = json("https://api.github.com/repos/ClassicPress/ClassicPress-release/releases/latest")?;
            let tag = s(&v, "tag_name").ok_or_else(|| format!("GitHub answered {code} without ClassicPress's release"))?;
            Ok(FetchResult::ClassicPress(tag.trim_start_matches(['v', 'V']).to_string()))
        }
        Need::Php => {
            let (_, v) = json("https://endoflife.date/api/php.json")?;
            let list = v.as_array().ok_or("unexpected endoflife.date answer")?;
            let cycles = list
                .iter()
                .map(|c| Cycle {
                    cycle: s(c, "cycle").unwrap_or_default(),
                    latest: s(c, "latest").unwrap_or_default(),
                    eol: match c.get("eol") {
                        Some(serde_json::Value::String(d)) => Some(d.clone()),
                        Some(serde_json::Value::Bool(true)) => Some("1970-01-01".into()),
                        _ => None,
                    },
                })
                .collect();
            Ok(FetchResult::Php(cycles))
        }
        Need::Item(key) => {
            let (kind, slug) = key.split_once(':').ok_or("bad key")?;
            let url = match kind {
                "plugin" => format!(
                    "https://api.wordpress.org/plugins/info/1.2/?action=plugin_information&request[slug]={slug}\
                     &request[fields][sections]=0&request[fields][versions]=0&request[fields][reviews]=0\
                     &request[fields][banners]=0&request[fields][screenshots]=0&request[fields][contributors]=0"
                ),
                _ => format!("https://api.wordpress.org/themes/info/1.2/?action=theme_information&request[slug]={slug}&request[fields][sections]=0"),
            };
            let (code, v) = json(&url)?;
            if code >= 500 {
                return Err(format!("wordpress.org answered {code}"));
            }
            Ok(FetchResult::Item(parse_wporg(code, &v)))
        }
        Need::Vulns(key) => {
            let (kind, slug) = key.split_once(':').ok_or("bad key")?;
            let (code, v) = json(&format!("https://www.wpvulnerability.net/{kind}/{slug}"))?;
            if code >= 400 {
                return Err(format!("wpvulnerability.net answered {code}"));
            }
            Ok(FetchResult::Vulns(parse_vulns(&v)))
        }
    }
}

enum FetchResult {
    Core(String),
    ClassicPress(String),
    Php(Vec<Cycle>),
    Item(Item),
    Vulns(Vec<Vuln>),
}

impl Cache {
    /// Missing or stale entries of `wanted`.
    pub fn stale(&self, wanted: &[Need]) -> Vec<Need> {
        let t = now();
        wanted
            .iter()
            .filter(|n| match n {
                Need::Core => self.core_latest.as_ref().is_none_or(|(_, at)| t - at > TTL_VERSIONS),
                Need::ClassicPress => self.cp_latest.as_ref().is_none_or(|(_, at)| t - at > TTL_VERSIONS),
                Need::Php => self.php.as_ref().is_none_or(|(_, at)| t - at > 24 * 3600),
                Need::Item(k) => self.items.get(k).is_none_or(|i| t - i.at > TTL_VERSIONS),
                Need::Vulns(k) => self.vulns.get(k).is_none_or(|(_, at)| t - at > TTL_VULNS),
            })
            .cloned()
            .collect()
    }
}

/// 6 at a time; returns the errors.
pub fn refresh(cache: &Arc<Mutex<Cache>>, needs: Vec<Need>, cancel: &crate::modules::AuditCancel, progress: &(dyn Fn(usize, usize) + Sync)) -> Vec<String> {
    let total = needs.len();
    let queue = Arc::new(Mutex::new(needs));
    let done = Arc::new(Mutex::new(0usize));
    let errors = Arc::new(Mutex::new(Vec::new()));
    std::thread::scope(|sc| {
        for _ in 0..6 {
            let (queue, done, errors, cache) = (queue.clone(), done.clone(), errors.clone(), cache.clone());
            sc.spawn(move || {
                while let Some(n) = queue.lock().ok().and_then(|mut q| q.pop()) {
                    if cancel.requested() {
                        break;
                    }
                    match fetch(&n) {
                        Ok(r) => {
                            if let Ok(mut c) = cache.lock() {
                                let t = now();
                                match (r, &n) {
                                    (FetchResult::Core(v), _) => c.core_latest = Some((v, t)),
                                    (FetchResult::ClassicPress(v), _) => c.cp_latest = Some((v, t)),
                                    (FetchResult::Php(cy), _) => c.php = Some((cy, t)),
                                    (FetchResult::Item(i), Need::Item(k)) => {
                                        c.items.insert(k.clone(), i);
                                    }
                                    (FetchResult::Vulns(v), Need::Vulns(k)) => {
                                        c.vulns.insert(k.clone(), (v, t));
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Err(e) => {
                            if let Ok(mut er) = errors.lock() {
                                er.push(e);
                            }
                        }
                    }
                    let d = done.lock().map(|mut d| {
                        *d += 1;
                        *d
                    });
                    progress(d.unwrap_or(0), total);
                }
            });
        }
    });
    let mut e = errors.lock().map(|e| e.clone()).unwrap_or_default();
    e.sort();
    e.dedup();
    e
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vulnerability_ranges() {
        let v = Vuln { max: Some("5.3.2".into()), max_op: Some("lt".into()), ..Default::default() };
        assert!(v.affects("5.3.1"));
        assert!(!v.affects("5.3.2"));
        let v = Vuln { min: Some("2.0".into()), min_op: Some("ge".into()), max: Some("2.4".into()), max_op: Some("le".into()), ..Default::default() };
        assert!(v.affects("2.4"));
        assert!(!v.affects("1.9"));
        assert!(!v.affects("2.5"));
        assert!(Vuln { unfixed: true, ..Default::default() }.affects("9.9"));
        assert!(!Vuln::default().affects("1.0"));
    }

    #[test]
    fn parses_sources() {
        let v: serde_json::Value = serde_json::from_str(r#"{"data":{"vulnerability":[{"name":"CF7 < 5.3.2","operator":{"min_version":null,"min_operator":null,"max_version":"5.3.2","max_operator":"lt","unfixed":"0"},"source":[{"link":"https://www.cve.org/x"}],"impact":{"cvss3":{"score":"10.0","severity":"critical"}}}]}}"#).unwrap();
        let l = parse_vulns(&v);
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].severity.as_str(), l[0].weight()), ("critical", 100));
        assert!(l[0].affects("5.1"));
        let closed: serde_json::Value = serde_json::from_str(r#"{"error":"closed","name":"x","closed":true}"#).unwrap();
        assert!(parse_wporg(404, &closed).closed);
        let gone: serde_json::Value = serde_json::from_str(r#"{"error":"Plugin not found."}"#).unwrap();
        assert_eq!(parse_wporg(404, &gone).latest, None);
        let ok: serde_json::Value = serde_json::from_str(r#"{"version":"5.4","requires_php":"7.4","tested":"6.8.1"}"#).unwrap();
        let i = parse_wporg(200, &ok);
        assert_eq!((i.latest.as_deref(), i.requires_php.as_deref()), (Some("5.4"), Some("7.4")));
        assert!(safe_slug("contact-form-7") && !safe_slug("a/b") && !safe_slug("x&y"));
        assert_eq!(decode_entities("A &#8211; B &amp; C &#x2013; &lt;5 &bogus; &"), "A \u{2013} B & C \u{2013} <5 &bogus; &");
    }
}
