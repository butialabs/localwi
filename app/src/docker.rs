//! Docker projects: Nginx gives a container's published port a project address. Localwi only
//! reads `docker ps` and, in Compose mode, runs `docker compose up` / `stop`. It never installs
//! or configures Docker.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Stored with the project.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DockerCfg {
    /// Start and stop the folder's compose project with the project.
    #[serde(default)]
    pub compose: bool,
    /// Relative to the project folder; empty = the usual names.
    #[serde(default)]
    pub compose_file: String,
    /// Display only; the port is what's proxied.
    #[serde(default)]
    pub container: String,
    /// Send `Host: localhost` instead of the project's address.
    #[serde(default)]
    pub host_localhost: bool,
}

/// From `docker ps`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Container {
    pub name: String,
    pub image: String,
    pub status: String,
    pub project: String,
    /// (host port, container port), TCP only.
    pub ports: Vec<(u16, u16)>,
}

/// In Docker's search order.
pub const COMPOSE_NAMES: [&str; 4] = ["compose.yaml", "compose.yml", "docker-compose.yaml", "docker-compose.yml"];

/// The named one, else the first usual name in the folder.
pub fn compose_file(root: &Path, cfg: &DockerCfg) -> Option<PathBuf> {
    let named = cfg.compose_file.trim();
    if !named.is_empty() {
        let p = root.join(named);
        return p.is_file().then_some(p);
    }
    COMPOSE_NAMES.iter().map(|n| root.join(n)).find(|p| p.is_file())
}

/// Docker Desktop's folder first, then PATH (never the current folder).
pub fn docker_cli() -> Option<PathBuf> {
    for var in ["ProgramFiles", "ProgramW6432"] {
        if let Ok(pf) = std::env::var(var) {
            let p = PathBuf::from(pf).join(r"Docker\Docker\resources\bin\docker.exe");
            if p.is_file() {
                return Some(p);
            }
        }
    }
    #[cfg(not(windows))]
    {
        // macOS: apps opened from Finder don't have these on PATH.
        let home = crate::platform::home();
        let mac = [
            PathBuf::from("/usr/local/bin/docker"),
            PathBuf::from("/opt/homebrew/bin/docker"),
            PathBuf::from("/Applications/Docker.app/Contents/Resources/bin/docker"),
            home.join(".docker").join("bin").join("docker"),
            home.join(".orbstack").join("bin").join("docker"),
        ];
        if let Some(p) = mac.into_iter().find(|p| p.is_file()) {
            return Some(p);
        }
    }
    crate::services::find_on_path(if cfg!(windows) { "docker.exe" } else { "docker" })
}

/// With a time limit; Ok(stdout) on exit 0.
fn run(args: &[&str], cwd: Option<&Path>, limit: Duration) -> Result<String, String> {
    let exe = docker_cli().ok_or(concat!("Docker isn't installed (", crate::platform::exe!("docker"), " not found)."))?;
    let mut c = Command::new(exe);
    c.args(args);
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    crate::services::capture(c, limit).map_err(|e| {
        if e.contains("in time") {
            crate::i18n::tr("Docker didn't answer in time. Is Docker Desktop running?")
        } else {
            e
        }
    })
}

/// Err when Docker is missing or its engine isn't running.
pub fn containers() -> Result<Vec<Container>, String> {
    run(&["info", "--format", "{{.ServerVersion}}"], None, Duration::from_secs(8)).map_err(|e| {
        if e.contains("installed") {
            e
        } else {
            crate::i18n::tr("Docker Desktop isn't running.")
        }
    })?;
    let out = run(&["ps", "--format", "{{json .}}"], None, Duration::from_secs(8))?;
    Ok(parse_ps(&out))
}

/// `docker ps --format "{{json .}}"`, one object per line.
pub fn parse_ps(text: &str) -> Vec<Container> {
    let mut list: Vec<Container> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
        .map(|v| {
            let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
            let project = s("Labels").split(',').find_map(|kv| kv.strip_prefix("com.docker.compose.project=")).unwrap_or("").to_string();
            Container { name: s("Names"), image: s("Image"), status: s("Status"), project, ports: parse_ports(&s("Ports")) }
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list
}

/// "0.0.0.0:8081->80/tcp, [::]:8081->80/tcp, 5432/tcp" -> [(8081, 80)].
pub fn parse_ports(text: &str) -> Vec<(u16, u16)> {
    let mut out: Vec<(u16, u16)> = Vec::new();
    for part in text.split(',').map(str::trim) {
        let Some((host, inner)) = part.split_once("->") else { continue };
        let Some(inner) = inner.strip_suffix("/tcp") else { continue };
        // Ranges ("8000-8001->8000-8001/tcp") are skipped: one port is proxied.
        let Some(hp) = host.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()) else { continue };
        let Ok(cp) = inner.parse::<u16>() else { continue };
        if !out.contains(&(hp, cp)) {
            out.push((hp, cp));
        }
    }
    out
}

/// Foreground compose, logging to the project's log. Stop runs `compose stop`, since killing
/// this leaves the containers up.
pub fn compose_up_command(root: &Path, cfg: &DockerCfg) -> Option<String> {
    let exe = docker_cli()?;
    let file = compose_file(root, cfg)?;
    Some(format!("\"{}\" compose -f \"{}\" up --remove-orphans", exe.display(), file.display()))
}

/// Runs detached: Docker can be slow and must finish even when Localwi is closing.
pub fn compose_stop(root: &Path, cfg: &DockerCfg) {
    let (Some(exe), Some(file)) = (docker_cli(), compose_file(root, cfg)) else { return };
    let mut c = Command::new(exe);
    c.args(["compose", "-f"]).arg(file).arg("stop").current_dir(root);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::services::hide_window(&mut c);
    let _ = c.spawn();
}

/// The project form's background `docker ps`.
pub type Shared = std::sync::Arc<std::sync::Mutex<Option<Result<Vec<Container>, String>>>>;

/// The result lands in `shared` (None while reading).
pub fn refresh(shared: &Shared, ctx: &eframe::egui::Context) {
    if let Ok(mut s) = shared.lock() {
        *s = None;
    }
    let shared = shared.clone();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let r = containers();
        if let Ok(mut s) = shared.lock() {
            *s = Some(r);
        }
        ctx.request_repaint();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_published_tcp_only() {
        assert_eq!(parse_ports("0.0.0.0:8081->80/tcp, [::]:8081->80/tcp, 5432/tcp"), vec![(8081, 80)]);
        assert_eq!(parse_ports("127.0.0.1:3306->3306/tcp, 0.0.0.0:53->53/udp"), vec![(3306, 3306)]);
        assert!(parse_ports("").is_empty());
        assert!(parse_ports("0.0.0.0:8000-8001->8000-8001/tcp").is_empty());
    }

    #[test]
    fn ps_json_lines() {
        let text = r#"{"Image":"nginx","Labels":"a=b,com.docker.compose.project=shop","Names":"shop-web-1","Ports":"0.0.0.0:8081->80/tcp","Status":"Up 2 minutes"}
{"Image":"redis","Labels":"","Names":"cache","Ports":"6379/tcp","Status":"Up 1 hour"}
not json"#;
        let l = parse_ps(text);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].name, "cache");
        assert!(l[0].ports.is_empty());
        assert_eq!(l[1].project, "shop");
        assert_eq!(l[1].ports, vec![(8081, 80)]);
    }
}
