//! Version comparison and status rules.

use std::cmp::Ordering;

/// "6.8.1", "2.0-beta1".
pub fn is_valid(v: &str) -> bool {
    v.trim().chars().next().is_some_and(|c| c.is_ascii_digit())
}

fn split(v: &str) -> (Vec<u64>, Option<String>) {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let (main, pre) = match v.find(|c: char| c == '-' || c.is_ascii_alphabetic()) {
        Some(i) => (&v[..i], Some(v[i..].trim_start_matches('-').to_ascii_lowercase())),
        None => (v, None),
    };
    let nums = main.split('.').filter(|p| !p.is_empty()).map(|p| p.parse::<u64>().unwrap_or(0)).collect();
    (nums, pre.filter(|p| !p.is_empty()))
}

/// Numeric segments (missing ones count as 0); a pre-release ("6.8-RC1") sorts before the release.
pub fn compare(a: &str, b: &str) -> Ordering {
    let (na, pa) = split(a);
    let (nb, pb) = split(b);
    let n = na.len().max(nb.len());
    for i in 0..n {
        let x = na.get(i).copied().unwrap_or(0);
        let y = nb.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            Ordering::Equal => {}
            o => return o,
        }
    }
    match (pa, pb) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => x.cmp(&y),
    }
}

/// branch("6.8.1", 2) = "6.8".
pub fn branch(v: &str, segments: usize) -> String {
    let (nums, _) = split(v);
    (0..segments).map(|i| nums.get(i).copied().unwrap_or(0).to_string()).collect::<Vec<_>>().join(".")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    UpToDate,
    OutdatedMinor,
    OutdatedMajor,
    Closed,
    Eol,
    Unknown,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::UpToDate => crate::i18n::trs("up to date"),
            Status::OutdatedMinor => crate::i18n::trs("update available"),
            Status::OutdatedMajor => crate::i18n::trs("major update available"),
            Status::Closed => crate::i18n::trs("closed on wordpress.org"),
            Status::Eol => crate::i18n::trs("end of life"),
            Status::Unknown => crate::i18n::trs("not on wordpress.org"),
        }
    }
}

/// Installed vs latest; the update WordPress reports wins (it covers premium plugins).
/// `major_segments`: core 2 (6.4 -> 6.5 is major), plugins and themes 1.
pub fn evaluate(installed: Option<&str>, latest_public: Option<&str>, reported: Option<&str>, closed: bool, major_segments: usize) -> (Status, Option<String>) {
    let latest = reported.filter(|v| is_valid(v)).or(latest_public.filter(|v| is_valid(v))).map(str::to_string);
    if closed {
        return (Status::Closed, latest);
    }
    let Some(inst) = installed.filter(|v| is_valid(v)) else { return (Status::Unknown, latest) };
    let Some(l) = latest.clone() else { return (Status::Unknown, None) };
    if compare(inst, &l) != Ordering::Less {
        return (Status::UpToDate, latest);
    }
    let major = branch(inst, major_segments) != branch(&l, major_segments);
    (if major { Status::OutdatedMajor } else { Status::OutdatedMinor }, latest)
}

/// From endoflife.date.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cycle {
    pub cycle: String,
    pub latest: String,
    /// End of support (YYYY-MM-DD); None = not set.
    pub eol: Option<String>,
}

/// End of life first; within a supported cycle, the latest patch.
pub fn evaluate_php(installed: &str, cycles: &[Cycle], today: &str) -> (Status, Option<String>) {
    if !is_valid(installed) {
        return (Status::Unknown, None);
    }
    let b = branch(installed, 2);
    let Some(c) = cycles.iter().find(|c| c.cycle == b) else { return (Status::Unknown, None) };
    if c.eol.as_deref().is_some_and(|e| e < today) {
        return (Status::Eol, Some(c.latest.clone()));
    }
    if compare(installed, &c.latest) == Ordering::Less {
        return (Status::OutdatedMinor, Some(c.latest.clone()));
    }
    (Status::UpToDate, Some(c.latest.clone()))
}

/// Sort weight for "needs attention".
pub fn severity(kind: &str, status: Status, active: bool) -> u32 {
    let mut s = match status {
        Status::Closed => 90,
        Status::Eol => 70,
        Status::OutdatedMajor => 40,
        Status::OutdatedMinor => 20,
        Status::UpToDate | Status::Unknown => 0,
    };
    if kind == "core" && s > 0 {
        s += 60; // a core minor release is usually a security fix
    }
    if kind == "php" && status == Status::OutdatedMinor {
        s = 10;
    }
    if !active {
        s /= 2;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares() {
        assert_eq!(compare("6.8.1", "6.8"), Ordering::Greater);
        assert_eq!(compare("6.8", "6.8.0"), Ordering::Equal);
        assert_eq!(compare("6.10", "6.9.4"), Ordering::Greater);
        assert_eq!(compare("6.8-RC1", "6.8"), Ordering::Less);
        assert_eq!(compare("v2.1", "2.0.9"), Ordering::Greater);
        assert_eq!(branch("6.8.1", 2), "6.8");
        assert_eq!(branch("7", 2), "7.0");
    }

    #[test]
    fn evaluates_statuses() {
        assert_eq!(evaluate(Some("6.7.2"), Some("6.8.1"), None, false, 2).0, Status::OutdatedMajor);
        assert_eq!(evaluate(Some("6.8.0"), Some("6.8.1"), None, false, 2).0, Status::OutdatedMinor);
        assert_eq!(evaluate(Some("5.1"), Some("5.4"), None, false, 1).0, Status::OutdatedMinor);
        assert_eq!(evaluate(Some("5.1"), Some("6.0"), None, false, 1).0, Status::OutdatedMajor);
        assert_eq!(evaluate(Some("2.0"), None, Some("2.1"), false, 1), (Status::OutdatedMinor, Some("2.1".into())));
        assert_eq!(evaluate(Some("2.0"), Some("2.0"), None, true, 1).0, Status::Closed);
        assert_eq!(evaluate(None, Some("2.0"), None, false, 1).0, Status::Unknown);
        assert_eq!(evaluate(Some("3.0"), Some("2.9"), None, false, 1).0, Status::UpToDate);
        assert_eq!(severity("core", Status::OutdatedMinor, true), 80);
        assert_eq!(severity("plugin", Status::OutdatedMajor, false), 20);
    }

    #[test]
    fn php_cycles() {
        let cycles = vec![
            Cycle { cycle: "8.4".into(), latest: "8.4.14".into(), eol: Some("2028-12-31".into()) },
            Cycle { cycle: "8.0".into(), latest: "8.0.30".into(), eol: Some("2023-11-26".into()) },
        ];
        assert_eq!(evaluate_php("8.4.14", &cycles, "2026-11-17").0, Status::UpToDate);
        assert_eq!(evaluate_php("8.4.2", &cycles, "2026-11-17").0, Status::OutdatedMinor);
        assert_eq!(evaluate_php("8.0.30", &cycles, "2026-11-17").0, Status::Eol);
        assert_eq!(evaluate_php("7.4.0", &cycles, "2026-11-17").0, Status::Unknown);
    }
}
