//! Git for module updates: commit mode, plus pull before, one commit per item, push after.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GitMode {
    #[default]
    None,
    Commit,
    CommitPush,
}

impl GitMode {
    pub const ALL: [GitMode; 3] = [GitMode::None, GitMode::Commit, GitMode::CommitPush];

    pub fn label(self) -> &'static str {
        match self {
            GitMode::None => crate::i18n::trs("Don't commit"),
            GitMode::Commit => crate::i18n::trs("One commit per item"),
            GitMode::CommitPush => crate::i18n::trs("One commit per item, then push"),
        }
    }

    /// For narrow places (History's table).
    pub fn short(self) -> &'static str {
        match self {
            GitMode::None => crate::i18n::trs("No commits"),
            GitMode::Commit => crate::i18n::trs("Commits"),
            GitMode::CommitPush => crate::i18n::trs("Commits, pushed"),
        }
    }

    pub fn commits(self) -> bool {
        self != GitMode::None
    }
}

pub struct Repo<'a> {
    git: &'a Path,
    root: &'a Path,
    /// Committer when git has no user set.
    identity: Vec<&'static str>,
}

impl<'a> Repo<'a> {
    /// In a repository, on a branch.
    pub fn open(git: &'a Path, root: &'a Path) -> Result<Repo<'a>, String> {
        let mut r = Repo { git, root, identity: Vec::new() };
        r.run(&["rev-parse", "--is-inside-work-tree"])
            .map_err(|_| "The project's folder isn't in a git repository: choose \"Don't commit\", or run git init.".to_string())?;
        let branch = r.run(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
        if branch.trim().is_empty() || branch.trim() == "HEAD" {
            return Err("The repository is in detached HEAD. Check out a branch before updating.".into());
        }
        if r.run(&["config", "user.name"]).map(|n| n.trim().is_empty()).unwrap_or(true) {
            r.identity = vec!["-c", "user.name=Localwi", "-c", "user.email=localwi@localhost"];
        }
        Ok(r)
    }

    pub fn run(&self, args: &[&str]) -> Result<String, String> {
        let mut all = self.identity.clone();
        all.extend_from_slice(args);
        crate::git::act(self.git, self.root, &all, Duration::from_secs(300))
    }

    /// Fast-forward only; nothing when the branch tracks no remote.
    pub fn pull(&self) -> Result<String, String> {
        if self.run(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).is_err() {
            return Ok(String::new());
        }
        self.run(&["pull", "--ff-only"]).map_err(|e| format!("git pull failed, so nothing was updated: {e}"))
    }

    pub fn push(&self) -> Result<String, String> {
        self.run(&["push"])
    }

    /// Before an item: nothing staged and its files clean. `whole` (WordPress core): returns the
    /// already changed files instead, to leave them out of its commit.
    pub fn prepare(&self, scope: &[String], whole: bool) -> Result<Vec<String>, String> {
        if self.run(&["diff", "--cached", "--quiet"]).is_err() {
            return Err("Files are staged (git add) that aren't part of the update. Commit them or run git reset first.".into());
        }
        if whole {
            return Ok(self.dirty(&[".".to_string()]));
        }
        match self.dirty(scope).first() {
            Some(f) => Err(format!("{} has uncommitted changes ({f}). Commit or discard them first.", scope[0])),
            None => Ok(Vec::new()),
        }
    }

    /// In .gitignore (a pathspec naming it would make `git add` fail).
    pub fn ignored(&self, path: &str) -> bool {
        self.run(&["check-ignore", "-q", "--", path]).is_ok()
    }

    /// Relative to the repository's top.
    pub fn dirty(&self, spec: &[String]) -> Vec<String> {
        let mut args = vec!["status", "--porcelain", "-z", "--untracked-files=all", "--"];
        args.extend(spec.iter().map(String::as_str));
        let out = self.run(&args).unwrap_or_default();
        parse_porcelain_z(&out)
    }

    /// Commit `scope` minus `exclude` (both pathspecs). None when nothing tracked changed.
    pub fn commit(&self, message: &str, scope: &[String], exclude: &[String]) -> Result<Option<String>, String> {
        for spec in scope {
            let mut args = vec!["add", "-A", "--", spec.as_str()];
            args.extend(exclude.iter().map(String::as_str));
            if let Err(e) = self.run(&args) {
                // A pathspec matching nothing, or an ignored folder, isn't an error here.
                if !e.contains("did not match any files") && !e.contains("ignored by one of your .gitignore") {
                    let _ = self.run(&["reset", "-q"]);
                    return Err(format!("git add failed: {e}"));
                }
            }
        }
        if self.run(&["diff", "--cached", "--quiet"]).is_ok() {
            return Ok(None);
        }
        if let Err(e) = self.run(&["commit", "--no-verify", "-m", message]) {
            let _ = self.run(&["reset", "-q"]);
            return Err(format!("git commit failed: {e}"));
        }
        Ok(self.run(&["rev-parse", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
    }

    /// Newest first, in one go; aborted on a conflict.
    pub fn revert(&self, shas: &[&str]) -> Result<(), String> {
        let mut args = vec!["revert", "--no-edit"];
        args.extend(shas);
        match self.run(&args) {
            Ok(_) => Ok(()),
            Err(e) => {
                let _ = self.run(&["revert", "--abort"]);
                Err(e)
            }
        }
    }
}

/// Paths in `git status --porcelain -z` (a rename's old path too).
pub fn parse_porcelain_z(out: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut it = out.split('\0');
    while let Some(e) = it.next() {
        if e.len() < 4 {
            continue;
        }
        paths.push(e[3..].to_string());
        if e.starts_with('R') || e.starts_with('C') {
            if let Some(orig) = it.next() {
                paths.push(orig.to_string());
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Bare remote, then a commit, a refused dirty item, a push and a revert.
    #[test]
    fn commit_push_revert() {
        let Some(git) = crate::git::git_bin(Path::new("")) else {
            eprintln!("git not found: skipped");
            return;
        };
        let base = std::env::temp_dir().join(format!("localwi-gitops-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (remote, root) = (base.join("remote.git"), base.join("work"));
        fs::create_dir_all(&remote).unwrap();
        fs::create_dir_all(&root).unwrap();
        let g = |dir: &Path, args: &[&str]| crate::git::act(&git, dir, args, Duration::from_secs(60)).unwrap();
        g(&remote, &["init", "--bare", "-q"]);
        g(&root, &["init", "-q", "-b", "main"]);
        g(&root, &["remote", "add", "origin", &remote.display().to_string()]);
        fs::write(root.join("composer.lock"), "1").unwrap();
        fs::write(root.join("other.txt"), "x").unwrap();
        g(&root, &["add", "-A"]);
        g(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);
        g(&root, &["push", "-q", "-u", "origin", "main"]);

        let r = Repo::open(&git, &root).unwrap();
        r.pull().unwrap();
        let scope = vec!["composer.lock".to_string()];
        assert_eq!(r.prepare(&scope, false).unwrap(), Vec::<String>::new());
        fs::write(root.join("composer.lock"), "2").unwrap();
        fs::write(root.join("other.txt"), "changed, not part of it").unwrap();
        let sha = r.commit("Update a/b to 2", &scope, &[]).unwrap().expect("a commit");
        assert_eq!(r.dirty(&["other.txt".to_string()]), ["other.txt"], "only the item's files are committed");
        // Nothing changed: no commit.
        assert_eq!(r.commit("again", &scope, &[]).unwrap(), None);
        r.push().unwrap();
        let remote_head = g(&remote, &["rev-parse", "main"]);
        assert_eq!(remote_head.trim(), sha);

        // A dirty item is refused.
        fs::write(root.join("composer.lock"), "3").unwrap();
        assert!(r.prepare(&scope, false).is_err());
        g(&root, &["checkout", "--", "composer.lock"]);

        r.revert(&[sha.as_str()]).unwrap();
        assert_eq!(fs::read_to_string(root.join("composer.lock")).unwrap().trim(), "1");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn commit_past_crlf_warning_and_ignored_exclude() {
        let Some(git) = crate::git::git_bin(Path::new("")) else {
            eprintln!("git not found: skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("localwi-gitops-crlf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("wp-content/upgrade")).unwrap();
        let g = |args: &[&str]| crate::git::act(&git, &root, args, Duration::from_secs(60)).unwrap();
        g(&["init", "-q", "-b", "main"]);
        g(&["config", "core.autocrlf", "true"]);
        g(&["config", "core.safecrlf", "warn"]);
        fs::write(root.join(".gitignore"), "wp-content/upgrade/\n").unwrap();
        fs::write(root.join("wp-activate.php"), "a\n").unwrap();
        g(&["add", "-A"]);
        g(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "first"]);

        fs::write(root.join("wp-activate.php"), "b\n").unwrap();
        fs::write(root.join("wp-content/upgrade/tmp.zip"), "x").unwrap();
        let r = Repo::open(&git, &root).unwrap();
        assert!(r.ignored("wp-content/upgrade"));
        // The old exclude, kept as the fallback: the ignored error is recognised behind the warning.
        let sha = r.commit("update wp 7.2", &[".".to_string()], &[":(exclude)wp-content/upgrade".to_string()]).unwrap();
        assert!(sha.is_some(), "committed");
        assert!(r.dirty(&["wp-activate.php".to_string()]).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn porcelain_paths() {
        let out = " M composer.lock\0R  new.txt\0old.txt\0?? x y.json\0";
        assert_eq!(super::parse_porcelain_z(out), ["composer.lock", "new.txt", "old.txt", "x y.json"]);
    }
}
