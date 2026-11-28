//! Git in project folders: branch, changes, ahead/behind and recent commits, read in the
//! background; Fetch, Pull (fast-forward only) and Clone on request. Localwi never commits or
//! pushes. Background reads disable fsmonitor and hooks, so opening Localwi never runs a
//! program from a repository's .git/config.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
    pub author: String,
    /// "3 hours ago"
    pub when: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GitInfo {
    /// Empty when HEAD is detached.
    pub branch: String,
    /// Short HEAD commit, for a detached HEAD.
    pub head: String,
    /// "origin/main"; empty without one.
    pub upstream: String,
    pub ahead: u32,
    pub behind: u32,
    /// (two-letter status like " M", "A ", "??", path)
    pub changes: Vec<(String, String)>,
    pub commits: Vec<Commit>,
    pub remote: String,
    /// Why it couldn't be read (e.g. "dubious ownership").
    pub error: Option<String>,
}

impl GitInfo {
    /// For the project list: "main", "main*" (changes), "main ↑1 ↓2".
    pub fn chip(&self) -> String {
        let mut s = if self.branch.is_empty() { self.head.clone() } else { self.branch.clone() };
        if !self.changes.is_empty() {
            s.push('*');
        }
        if self.ahead > 0 {
            s += &format!(" \u{2191}{}", self.ahead);
        }
        if self.behind > 0 {
            s += &format!(" \u{2193}{}", self.behind);
        }
        s
    }
}

/// Localwi's own (bin\git), Git for Windows' usual folder, then PATH.
#[cfg(windows)]
pub fn git_bin(home: &Path) -> Option<PathBuf> {
    let mut list = vec![home.join(r"bin\git\cmd\git.exe")];
    for var in ["ProgramFiles", "ProgramW6432"] {
        if let Ok(pf) = std::env::var(var) {
            list.push(PathBuf::from(pf).join(r"Git\cmd\git.exe"));
        }
    }
    list.into_iter().find(|p| p.is_file()).or_else(|| crate::services::find_on_path("git.exe"))
}

/// macOS: Homebrew's or Nix's git, else Apple's. /usr/bin/git is a stub that opens an install
/// dialog until the Command Line Tools exist, so it counts only then.
#[cfg(not(windows))]
pub fn git_bin(_home: &Path) -> Option<PathBuf> {
    let own = ["/opt/homebrew/bin/git", "/usr/local/bin/git", "/run/current-system/sw/bin/git"].into_iter().map(PathBuf::from).find(|p| p.is_file());
    own.or_else(|| crate::services::find_on_path("git").filter(|p| p != Path::new("/usr/bin/git"))).or_else(|| {
        let tools = Command::new("/usr/bin/xcode-select").arg("-p").output().is_ok_and(|o| o.status.success());
        let apple = PathBuf::from("/usr/bin/git");
        (tools && apple.is_file()).then_some(apple)
    })
}

/// No hooks: "NUL" on Windows, /dev/null elsewhere (on macOS "NUL" would be a folder in the repository).
const NO_HOOKS: &str = if cfg!(windows) { "core.hooksPath=NUL" } else { "core.hooksPath=/dev/null" };

/// Has .git.
pub fn is_repo(root: &Path) -> bool {
    root.join(".git").exists()
}

/// Inside a repository (its own or a parent's).
pub fn in_repo(root: &Path) -> bool {
    root.ancestors().any(|d| d.join(".git").exists())
}

fn base_cmd(git: &Path, root: &Path) -> Command {
    let mut c = Command::new(git);
    c.current_dir(root)
        // Never wait for a password or a prompt nobody sees.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        // Don't take the index lock a terminal git may need.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C");
    c
}

/// Background read: no fsmonitor, no hooks.
fn read(git: &Path, root: &Path, args: &[&str]) -> Result<String, String> {
    let mut c = base_cmd(git, root);
    c.args(["-c", "core.fsmonitor=false", "-c", NO_HOOKS, "--no-pager"]).args(args);
    crate::services::capture(c, Duration::from_secs(15))
}

/// Asked for by the person (fetch, pull): their git, as in a terminal.
pub fn act(git: &Path, root: &Path, args: &[&str], limit: Duration) -> Result<String, String> {
    let mut c = base_cmd(git, root);
    c.args(args);
    crate::services::capture(c, limit)
}

pub fn status(git: &Path, root: &Path) -> GitInfo {
    let mut info = match read(git, root, &["status", "--porcelain=v2", "--branch", "--untracked-files=normal"]) {
        Ok(t) => parse_status(&t),
        Err(e) => return GitInfo { error: Some(e), ..Default::default() },
    };
    if let Ok(t) = read(git, root, &["log", "-10", "--format=%h%x1f%s%x1f%an%x1f%cr"]) {
        info.commits = parse_log(&t);
    }
    if let Ok(t) = read(git, root, &["remote", "get-url", "origin"]) {
        info.remote = t.trim().to_string();
    }
    info
}

pub fn parse_status(text: &str) -> GitInfo {
    let mut g = GitInfo::default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            if rest != "(detached)" {
                g.branch = rest.to_string();
            }
        } else if let Some(rest) = line.strip_prefix("# branch.oid ") {
            g.head = rest.chars().take(7).collect();
        } else if let Some(rest) = line.strip_prefix("# branch.upstream ") {
            g.upstream = rest.to_string();
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for part in rest.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    g.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    g.behind = n.parse().unwrap_or(0);
                }
            }
        } else if let Some(rest) = line.strip_prefix("? ") {
            g.changes.push(("??".into(), rest.to_string()));
        } else if let Some(rest) = line.strip_prefix("1 ") {
            // 1 XY sub mH mI mW hH hI path
            let f: Vec<&str> = rest.splitn(8, ' ').collect();
            if f.len() == 8 {
                g.changes.push((f[0].replace('.', " "), f[7].to_string()));
            }
        } else if let Some(rest) = line.strip_prefix("2 ") {
            // 2 XY sub mH mI mW hH hI Xscore path<TAB>origPath
            let f: Vec<&str> = rest.splitn(9, ' ').collect();
            if f.len() == 9 {
                let path = f[8].split('\t').next().unwrap_or("").to_string();
                g.changes.push((f[0].replace('.', " "), path));
            }
        } else if let Some(rest) = line.strip_prefix("u ") {
            let f: Vec<&str> = rest.splitn(10, ' ').collect();
            if f.len() == 10 {
                g.changes.push(("UU".into(), f[9].to_string()));
            }
        }
    }
    g
}

pub fn parse_log(text: &str) -> Vec<Commit> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\u{1f}').collect();
            (f.len() == 4).then(|| Commit { sha: f[0].into(), subject: f[1].into(), author: f[2].into(), when: f[3].into() })
        })
        .collect()
}

/// git@github.com:org/repo.git -> https://github.com/org/repo.
pub fn web_url(remote: &str) -> Option<String> {
    let r = remote.trim();
    let r = r.strip_suffix(".git").unwrap_or(r);
    let url = if let Some(rest) = r.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        format!("https://{host}/{path}")
    } else if let Some(rest) = r.strip_prefix("ssh://") {
        let rest = rest.split_once('@').map(|(_, h)| h).unwrap_or(rest);
        let (host, path) = rest.split_once('/')?;
        let host = host.split(':').next().unwrap_or(host);
        format!("https://{host}/{path}")
    } else if r.starts_with("https://") || r.starts_with("http://") {
        // Drop credentials in the URL (https://user:token@host/...).
        let (scheme, rest) = r.split_once("://")?;
        let rest = rest.split_once('@').filter(|(a, _)| !a.contains('/')).map(|(_, h)| h).unwrap_or(rest);
        format!("{scheme}://{rest}")
    } else {
        return None;
    };
    Some(url)
}

/// ".../shop.git" -> "shop".
pub fn repo_name(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    let last = u.rsplit(['/', ':']).next().unwrap_or(u);
    let last = last.strip_suffix(".git").unwrap_or(last);
    last.chars().filter(|c| c.is_ascii_alphanumeric() || "-._".contains(*c)).collect()
}

pub fn fetch(git: &Path, root: &Path) -> Result<String, String> {
    act(git, root, &["fetch", "--prune"], Duration::from_secs(120)).map(|_| crate::i18n::tr("Fetched."))
}

pub fn pull(git: &Path, root: &Path) -> Result<String, String> {
    act(git, root, &["pull", "--ff-only"], Duration::from_secs(180)).map(|out| {
        let l = out.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("Done.").to_string();
        if l.contains("Already up to date") {
            crate::i18n::tr("Already up to date.")
        } else {
            l
        }
    })
}

/// `dest` must not exist.
pub fn clone(git: &Path, url: &str, dest: &Path) -> Result<(), String> {
    if dest.exists() {
        return Err(crate::trf!("{folder} already exists.", folder = dest.display()));
    }
    let u = url.trim();
    if u.starts_with('-') || u.is_empty() {
        return Err(crate::i18n::tr("That isn't a repository address."));
    }
    let parent = dest.parent().ok_or_else(|| crate::i18n::tr("Bad folder"))?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut c = base_cmd(git, parent);
    c.args(["clone", "--", u]).arg(dest);
    crate::services::capture(c, Duration::from_secs(600)).map(|_| ())
}

/// The project type a cloned folder looks like.
pub fn detect_kind(root: &Path) -> crate::sites::SiteKind {
    use crate::sites::SiteKind;
    if root.join("wp-includes").join("version.php").is_file() || root.join("wp-config-sample.php").is_file() {
        SiteKind::WordPress
    } else if root.join("artisan").is_file() {
        SiteKind::Laravel
    } else if crate::docker::COMPOSE_NAMES.iter().any(|n| root.join(n).is_file()) {
        SiteKind::Docker
    } else if root.join("package.json").is_file() && !root.join("composer.json").is_file() {
        SiteKind::NodeProxy
    } else if root.join("composer.json").is_file() || root.join("index.php").is_file() {
        SiteKind::Php
    } else {
        SiteKind::Static
    }
}

// ---------------------------------------------------------------- background reader

/// By project name.
#[derive(Clone, Default)]
pub struct Watcher {
    pub info: Arc<Mutex<HashMap<String, GitInfo>>>,
    /// (project name, folder)
    targets: Arc<Mutex<Vec<(String, PathBuf)>>>,
    kick: Arc<AtomicBool>,
}

impl Watcher {
    /// Every minute, and at once after `refresh`.
    pub fn start(home: PathBuf, ctx: eframe::egui::Context) -> Watcher {
        let w = Watcher::default();
        let me = w.clone();
        std::thread::spawn(move || loop {
            let targets = me.targets.lock().map(|t| t.clone()).unwrap_or_default();
            let mut found = HashMap::new();
            if let Some(git) = git_bin(&home) {
                for (name, root) in targets.iter().filter(|(_, r)| is_repo(r)) {
                    found.insert(name.clone(), status(&git, root));
                }
            }
            if let Ok(mut i) = me.info.lock() {
                if *i != found {
                    *i = found;
                    ctx.request_repaint();
                }
            }
            let since = Instant::now();
            while since.elapsed() < Duration::from_secs(60) && !me.kick.swap(false, Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(300));
            }
        });
        w
    }

    /// Set the projects to watch and read them now.
    pub fn set_targets(&self, list: Vec<(String, PathBuf)>) {
        if let Ok(mut t) = self.targets.lock() {
            *t = list;
        }
        self.refresh();
    }

    pub fn refresh(&self) {
        self.kick.store(true, Ordering::SeqCst);
    }

    pub fn get(&self, name: &str) -> Option<GitInfo> {
        self.info.lock().ok().and_then(|i| i.get(name).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_v2() {
        let t = "# branch.oid 1234567890abcdef\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -1\n\
                 1 .M N... 100644 100644 100644 aaa bbb src/app.php\n\
                 1 A. N... 000000 100644 100644 000 ccc new file.txt\n\
                 2 R. N... 100644 100644 100644 aaa aaa R100 b.txt\ta.txt\n\
                 ? notes.md\n";
        let g = parse_status(t);
        assert_eq!(g.branch, "main");
        assert_eq!(g.upstream, "origin/main");
        assert_eq!((g.ahead, g.behind), (2, 1));
        assert_eq!(
            g.changes,
            vec![(" M".into(), "src/app.php".into()), ("A ".into(), "new file.txt".into()), ("R ".into(), "b.txt".into()), ("??".into(), "notes.md".into())]
        );
        assert_eq!(g.chip(), "main* \u{2191}2 \u{2193}1");
        let d = parse_status("# branch.oid abcdef1234\n# branch.head (detached)\n");
        assert_eq!(d.chip(), "abcdef1");
    }

    #[test]
    fn log_lines() {
        let l = parse_log("abc1234\u{1f}Fix it\u{1f}Ana\u{1f}2 hours ago\nbad line\n");
        assert_eq!(l, vec![Commit { sha: "abc1234".into(), subject: "Fix it".into(), author: "Ana".into(), when: "2 hours ago".into() }]);
    }

    #[test]
    fn remotes_to_web() {
        assert_eq!(web_url("git@github.com:org/repo.git").as_deref(), Some("https://github.com/org/repo"));
        assert_eq!(web_url("ssh://git@gitlab.com:22/org/repo.git").as_deref(), Some("https://gitlab.com/org/repo"));
        assert_eq!(web_url("https://user:tok@github.com/org/repo.git").as_deref(), Some("https://github.com/org/repo"));
        assert_eq!(web_url("https://github.com/org/repo").as_deref(), Some("https://github.com/org/repo"));
        assert_eq!(web_url("C:/repos/x"), None);
    }

    /// Uses the real git: cargo test -- --ignored real_git
    #[test]
    #[ignore]
    fn real_git_clone_status_pull() {
        let git = git_bin(Path::new(".")).expect("git");
        let base = std::env::temp_dir().join(format!("localwi-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let run = |dir: &Path, args: &[&str]| {
            let mut c = Command::new(&git);
            c.current_dir(dir).args(["-c", "user.name=T", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"]).args(args);
            crate::services::capture(c, Duration::from_secs(30)).unwrap();
        };
        run(&src, &["init"]);
        std::fs::write(src.join("artisan"), "x").unwrap();
        run(&src, &["add", "."]);
        run(&src, &["commit", "-m", "first"]);
        let dest = base.join("www").join("shop");
        clone(&git, &src.display().to_string(), &dest).unwrap();
        assert!(clone(&git, "x", &dest).is_err(), "existing folder");
        assert_eq!(detect_kind(&dest), crate::sites::SiteKind::Laravel);
        let st = status(&git, &dest);
        assert_eq!(st.error, None);
        assert_eq!(st.branch, "main");
        assert_eq!(st.upstream, "origin/main");
        assert_eq!(st.commits.len(), 1);
        // A new upstream commit: fetch shows it behind, pull fast-forwards.
        std::fs::write(src.join("b.txt"), "b").unwrap();
        run(&src, &["add", "."]);
        run(&src, &["commit", "-m", "second"]);
        fetch(&git, &dest).unwrap();
        assert_eq!(status(&git, &dest).behind, 1);
        pull(&git, &dest).unwrap();
        let st = status(&git, &dest);
        assert_eq!((st.behind, st.commits.len()), (0, 2));
        std::fs::write(dest.join("c.txt"), "c").unwrap();
        assert_eq!(status(&git, &dest).chip(), "main*");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn clone_folder_name() {
        assert_eq!(repo_name("https://github.com/org/shop.git"), "shop");
        assert_eq!(repo_name("git@github.com:org/my-blog.git/"), "my-blog");
    }
}
