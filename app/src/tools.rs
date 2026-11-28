//! Single helper programs (not services), each the latest release of its official GitHub
//! repository, verified against GitHub's SHA-256 and kept in <install>\bin\<tool>. Installed
//! only on request.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    /// Shares a project on a public address.
    Cloudflared,
    /// Git for Windows' minimal build, for machines without Git.
    MinGit,
    /// For the WordPress module.
    WpCli,
    /// For PHP package updates in the Security Audit module (and project terminals).
    Composer,
}

pub const ALL_TOOLS: [Tool; 4] = [Tool::Cloudflared, Tool::MinGit, Tool::WpCli, Tool::Composer];

impl Tool {
    /// MinGit is Windows only (macOS has git from the Command Line Tools or Homebrew).
    pub fn available(self) -> bool {
        cfg!(windows) || self != Tool::MinGit
    }
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Cloudflared => "cloudflared",
            Tool::MinGit => "Git (MinGit)",
            Tool::WpCli => "WP-CLI",
            Tool::Composer => "Composer",
        }
    }
    pub fn about(self) -> &'static str {
        match self {
            Tool::Cloudflared => crate::i18n::trs("Cloudflare Tunnel client. Shares a project on a public https address."),
            Tool::MinGit => crate::i18n::trs("A minimal Git for Windows, for the Git card and cloning when Git isn't installed."),
            Tool::WpCli => crate::i18n::trs("WordPress command line, for the WordPress module. Runs with Localwi's PHP."),
            Tool::Composer => crate::i18n::trs("PHP's package manager, for the Security Audit module. Runs with Localwi's PHP."),
        }
    }
    /// Under bin\.
    pub fn key(self) -> &'static str {
        match self {
            Tool::Cloudflared => "cloudflared",
            Tool::MinGit => "git",
            Tool::WpCli => "wp-cli",
            Tool::Composer => "composer",
        }
    }
    fn repo(self) -> &'static str {
        match self {
            Tool::Cloudflared => "cloudflare/cloudflared",
            Tool::MinGit => "git-for-windows/git",
            Tool::WpCli => "wp-cli/wp-cli",
            Tool::Composer => "composer/composer",
        }
    }
    fn wants(self, name: &str, arch: &str) -> bool {
        let n = name.to_ascii_lowercase();
        match self {
            // No Windows on Arm build: the x64 one runs there.
            Tool::Cloudflared if cfg!(target_os = "macos") => n == format!("cloudflared-darwin-{}.tgz", if arch == "arm64" { "arm64" } else { "amd64" }),
            Tool::Cloudflared => n == "cloudflared-windows-amd64.exe",
            Tool::MinGit => {
                let end = if arch == "arm64" { "-arm64.zip" } else { "-64-bit.zip" };
                n.starts_with("mingit-") && !n.contains("busybox") && n.ends_with(end)
            }
            Tool::WpCli => n.starts_with("wp-cli-") && n.ends_with(".phar"),
            Tool::Composer => n == "composer.phar",
        }
    }
    /// The file Localwi runs, inside its folder.
    fn main_file(self) -> &'static str {
        match self {
            Tool::Cloudflared => crate::platform::exe!("cloudflared"),
            Tool::MinGit => r"cmd\git.exe",
            Tool::WpCli => "wp-cli.phar",
            Tool::Composer => "composer.phar",
        }
    }
}

pub fn dir(root: &Path, t: Tool) -> PathBuf {
    root.join("bin").join(t.key())
}

pub fn path(root: &Path, t: Tool) -> Option<PathBuf> {
    let p = dir(root, t).join(t.main_file());
    p.is_file().then_some(p)
}

/// The release tag, when Localwi installed it.
pub fn version(root: &Path, t: Tool) -> Option<String> {
    fs::read_to_string(dir(root, t).join(".localwi-version")).ok().map(|s| s.trim().to_string())
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Working(String),
    Done(String),
    Failed(String),
}

pub type Jobs = Arc<Mutex<HashMap<Tool, State>>>;

#[derive(Default, Clone)]
pub struct ReleaseChecks {
    pub checking: bool,
    pub latest: HashMap<Tool, Result<String, String>>,
}

pub fn check_installed(root: &Path, checks: &Arc<Mutex<ReleaseChecks>>, ctx: &eframe::egui::Context) {
    let Ok(mut state) = checks.lock() else { return };
    if state.checking {
        return;
    }
    state.checking = true;
    state.latest.clear();
    drop(state);
    let (root, checks, ctx) = (root.to_owned(), checks.clone(), ctx.clone());
    std::thread::spawn(move || {
        for t in ALL_TOOLS.into_iter().filter(|t| t.available() && path(&root, *t).is_some()) {
            let result = crate::catalog::fetch_text(&format!("https://api.github.com/repos/{}/releases/latest", t.repo()))
                .and_then(|json| pick(t, &json, crate::updater::arch()).map(|(tag, ..)| tag));
            if let Ok(mut state) = checks.lock() {
                state.latest.insert(t, result);
            }
            ctx.request_repaint();
        }
        if let Ok(mut state) = checks.lock() {
            state.checking = false;
        }
        ctx.request_repaint();
    });
}

/// From a GitHub "latest release" answer: (tag, name, url, sha256).
pub fn pick(t: Tool, release_json: &str, arch: &str) -> Result<(String, String, String, String), String> {
    let v: serde_json::Value = serde_json::from_str(release_json).map_err(|_| crate::i18n::tr("GitHub's answer couldn't be read."))?;
    let tag = v.get("tag_name").and_then(|x| x.as_str()).ok_or_else(|| crate::i18n::tr("No release found."))?.to_string();
    let assets = v.get("assets").and_then(|a| a.as_array()).ok_or_else(|| crate::i18n::tr("The release has no files."))?;
    let a = assets
        .iter()
        .find(|a| a.get("name").and_then(|n| n.as_str()).is_some_and(|n| t.wants(n, arch)))
        .ok_or_else(|| crate::trf!("The release {tag} has no file for this computer.", tag))?;
    let s = |k: &str| a.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let url = s("browser_download_url");
    let prefix = format!("https://github.com/{}/releases/download/", t.repo());
    if !url.starts_with(&prefix) {
        return Err(crate::trf!("{url} isn't a download from github.com/{repo}.", url, repo = t.repo()));
    }
    let sha = s("digest").strip_prefix("sha256:").map(str::to_lowercase).unwrap_or_default();
    if sha.len() != 64 {
        return Err(crate::i18n::tr("GitHub lists no SHA-256 for the file, so it wasn't installed."));
    }
    Ok((tag, s("name"), url, sha))
}

/// In the background.
pub fn install(t: Tool, root: PathBuf, jobs: Jobs, ctx: eframe::egui::Context) {
    let set = {
        let jobs = jobs.clone();
        let ctx = ctx.clone();
        move |s: State| {
            if let Ok(mut j) = jobs.lock() {
                j.insert(t, s);
            }
            ctx.request_repaint();
        }
    };
    std::thread::spawn(move || {
        let r = install_now(t, &root, &set);
        set(match r {
            Ok(m) => State::Done(m),
            Err(e) => State::Failed(format!("{}: {e}", t.name())),
        });
    });
}

/// On this thread; `set` gets the progress.
pub fn install_now(t: Tool, root: &Path, set: &dyn Fn(State)) -> Result<String, String> {
    set(State::Working(crate::i18n::tr("Looking for the latest release...")));
    let root = root.to_path_buf();
    let json = crate::catalog::fetch_text(&format!("https://api.github.com/repos/{}/releases/latest", t.repo()))?;
    let (tag, name, url, sha) = pick(t, &json, crate::updater::arch())?;
    if version(&root, t).as_deref() == Some(tag.as_str()) && path(&root, t).is_some() {
        return Ok(crate::trf!("{name} {version} is already installed.", name = t.name(), version = tag));
    }
    set(State::Working(crate::trf!("Downloading {name}...", name)));
    let tmp = std::env::temp_dir().join(format!("localwi-tool-{}-{name}", std::process::id()));
    crate::catalog::download(&url, &tmp)?;
    let got = crate::updater::file_sha256(&tmp)?;
    if got != sha {
        let _ = fs::remove_file(&tmp);
        return Err(crate::trf!("{name} doesn't match the SHA-256 GitHub lists for it, so it wasn't installed.", name));
    }
    let dest = dir(&root, t);
    let staging = root.join("bin").join(format!(".localwi-tool-{}", t.key()));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".zip") || lower.ends_with(".tgz") || lower.ends_with(".tar.gz") {
        set(State::Working("Unpacking...".into()));
        let mut tar = crate::services::system_cmd("tar");
        tar.arg("-xf").arg(&tmp).arg("-C").arg(&staging);
        crate::services::capture(tar, std::time::Duration::from_secs(300)).map_err(|e| crate::trf!("Couldn't unpack: {e}", e))?;
    } else {
        fs::copy(&tmp, staging.join(t.main_file())).map_err(|e| e.to_string())?;
    }
    let _ = fs::remove_file(&tmp);
    fs::write(staging.join(".localwi-version"), &tag).map_err(|e| e.to_string())?;
    if t == Tool::Composer {
        // `composer` in project terminals uses the php on PATH there (the project's own).
        if cfg!(windows) {
            fs::write(staging.join("composer.bat"), "@echo off\r\nphp \"%~dp0composer.phar\" %*\r\n").map_err(|e| e.to_string())?;
        } else {
            let f = staging.join("composer");
            fs::write(&f, "#!/bin/sh\nexec php \"$(dirname \"$0\")/composer.phar\" \"$@\"\n").map_err(|e| e.to_string())?;
            crate::platform::make_executable(&f).map_err(|e| e.to_string())?;
        }
    }
    // macOS: executable bit (copies lose it) and signature.
    #[cfg(unix)]
    if t == Tool::Cloudflared {
        let _ = crate::platform::make_executable(&staging.join(t.main_file()));
        crate::platform::make_runnable(&staging);
    }
    if !staging.join(t.main_file()).is_file() {
        let _ = fs::remove_dir_all(&staging);
        return Err(crate::trf!("{name} doesn't hold {file}.", name, file = t.main_file()));
    }
    // Swap folders (an update replaces the old one; a running copy blocks it).
    if dest.exists() {
        let old = root.join("bin").join(format!(".localwi-old-{}", t.key()));
        let _ = fs::remove_dir_all(&old);
        fs::rename(&dest, &old).map_err(|e| crate::trf!("Couldn't replace {file} (is it running?): {e}", file = dest.display(), e))?;
        let _ = fs::remove_dir_all(&old);
    }
    fs::rename(&staging, &dest).map_err(|e| crate::trf!("Couldn't move it into place: {e}", e))?;
    Ok(crate::trf!("{name} {version} installed in {folder}.", name = t.name(), version = tag, folder = dest.display()))
}

/// Deletes its folder under bin\; fails with nothing deleted while the tool runs.
pub fn remove(t: Tool, root: &Path) -> Result<String, String> {
    let dest = dir(root, t);
    if !dest.exists() {
        return Err(crate::trf!("{name} isn't installed.", name = t.name()));
    }
    let old = root.join("bin").join(format!(".localwi-old-{}", t.key()));
    let _ = fs::remove_dir_all(&old);
    fs::rename(&dest, &old).map_err(|e| crate::trf!("Couldn't remove {file} (is it running?): {e}", file = dest.display(), e))?;
    let _ = fs::remove_dir_all(&old);
    Ok(crate::trf!("{name} was removed.", name = t.name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = r#"{"tag_name":"v2.56.1.windows.1","assets":[
        {"name":"MinGit-2.56.1-busybox-64-bit.zip","digest":"sha256:aa","browser_download_url":"https://github.com/git-for-windows/git/releases/download/v/b.zip"},
        {"name":"MinGit-2.56.1-64-bit.zip","digest":"sha256:4a92850b6e917da4fd010669b614b55dccf5b0ec333a534cc4be4700dfefdafd","browser_download_url":"https://github.com/git-for-windows/git/releases/download/v/MinGit-2.56.1-64-bit.zip"},
        {"name":"MinGit-2.56.1-arm64.zip","browser_download_url":"https://github.com/git-for-windows/git/releases/download/v/MinGit-2.56.1-arm64.zip"}
    ]}"#;

    #[test]
    fn cloudflared_for_this_system() {
        let release = r#"{"tag_name":"2026.1.0","assets":[
            {"name":"cloudflared-windows-amd64.exe","digest":"sha256:1111111111111111111111111111111111111111111111111111111111111111","browser_download_url":"https://github.com/cloudflare/cloudflared/releases/download/2026.1.0/cloudflared-windows-amd64.exe"},
            {"name":"cloudflared-darwin-arm64.tgz","digest":"sha256:2222222222222222222222222222222222222222222222222222222222222222","browser_download_url":"https://github.com/cloudflare/cloudflared/releases/download/2026.1.0/cloudflared-darwin-arm64.tgz"}
        ]}"#;
        let (_, name, _, _) = pick(Tool::Cloudflared, release, "arm64").unwrap();
        assert_eq!(name, if cfg!(target_os = "macos") { "cloudflared-darwin-arm64.tgz" } else { "cloudflared-windows-amd64.exe" });
    }

    #[test]
    fn picks_the_right_file_with_its_hash() {
        let (tag, name, _, sha) = pick(Tool::MinGit, RELEASE, "x64").unwrap();
        assert_eq!(tag, "v2.56.1.windows.1");
        assert_eq!(name, "MinGit-2.56.1-64-bit.zip");
        assert_eq!(sha.len(), 64);
        // arm64's file has no digest: refused.
        assert!(pick(Tool::MinGit, RELEASE, "arm64").unwrap_err().contains("SHA-256"));
        // Wrong repository in the URL: refused.
        let other = RELEASE.replace("git-for-windows/git/releases/download/v/MinGit-2.56.1-64-bit.zip", "evil/x/releases/download/v/MinGit-2.56.1-64-bit.zip");
        assert!(pick(Tool::MinGit, &other, "x64").is_err());
        assert!(pick(Tool::WpCli, RELEASE, "x64").is_err());
    }
}
