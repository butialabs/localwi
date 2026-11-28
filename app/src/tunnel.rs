//! Cloudflare Quick Tunnel (no account): cloudflared gets a random https://<words>.trycloudflare.com
//! address and forwards requests to the local Nginx with the project's Host header. Tunnels live
//! while Localwi runs. For WordPress, which links to its saved address, a must-use plugin swaps
//! in the public address for requests carrying Cf-Connecting-Ip; it is removed when the tunnel stops.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub struct Tunnel {
    pub child: Child,
    pub log: PathBuf,
    /// Once cloudflared prints it.
    pub url: Option<String>,
    /// WordPress: the mu-plugin written for it.
    pub mu_plugin: Option<PathBuf>,
    /// http or https, for the mu-plugin.
    pub local_url: String,
}

/// For a project served by Nginx on 127.0.0.1:`port` under `host`.
pub fn start(cloudflared: &Path, host: &str, port: u16, log: &Path) -> Result<Child, String> {
    if let Some(d) = log.parent() {
        let _ = fs::create_dir_all(d);
    }
    let out = fs::File::create(log).map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut c = Command::new(cloudflared);
    c.args(["tunnel", "--no-autoupdate", "--url"])
        .arg(format!("http://127.0.0.1:{port}"))
        .arg("--http-host-header")
        .arg(host)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    crate::services::hide_window(&mut c);
    c.spawn().map_err(|e| crate::trf!("Couldn't start cloudflared: {e}", e))
}

/// The https://….trycloudflare.com address in cloudflared's output.
pub fn find_url(log_text: &str) -> Option<String> {
    let mut rest = log_text;
    while let Some(i) = rest.find("https://") {
        let tail = &rest[i..];
        let end = tail.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '/' | '.' | '-'))).unwrap_or(tail.len());
        let candidate = &tail[..end];
        let host = &candidate["https://".len()..];
        if host.ends_with(".trycloudflare.com") && host != "api.trycloudflare.com" && !host.contains('/') {
            return Some(candidate.to_string());
        }
        rest = &tail["https://".len()..];
    }
    None
}

/// The last error line, to explain an exit.
pub fn last_error(log_text: &str) -> Option<String> {
    log_text.lines().rev().find(|l| l.contains(" ERR ") || l.contains("failed")).map(|l| l.trim().to_string())
}

pub fn mu_plugin_text(local_url: &str, public_url: &str) -> String {
    let q = |s: &str| s.replace('\\', "\\\\").replace('\'', "\\'");
    format!(
        r#"<?php
/**
 * Plugin Name: Localwi tunnel
 * Description: Written by Localwi while this site is shared through a tunnel; removed when it stops.
 */
if (!empty($_SERVER['HTTP_CF_CONNECTING_IP'])) {{
    $localwi_local = '{local}';
    $localwi_public = '{public}';
    $_SERVER['HTTPS'] = 'on';
    $_SERVER['HTTP_HOST'] = parse_url($localwi_public, PHP_URL_HOST);
    foreach (array('option_home', 'option_siteurl') as $localwi_hook) {{
        add_filter($localwi_hook, function () use ($localwi_public) {{ return $localwi_public; }});
    }}
    // Addresses saved in content and settings.
    ob_start(function ($html) use ($localwi_local, $localwi_public) {{
        // Both schemes of the local address (strtr swaps in one pass).
        $hosts = array($localwi_local, strtr($localwi_local, array('https://' => 'http://', 'http://' => 'https://')));
        $html = str_replace($hosts, $localwi_public, $html);
        // JSON-escaped forms (https:\/\/shop.test).
        $esc = function ($s) {{ return str_replace('/', '\/', $s); }};
        return str_replace(array_map($esc, $hosts), $esc($localwi_public), $html);
    }});
}}
"#,
        local = q(local_url.trim_end_matches('/')),
        public = q(public_url.trim_end_matches('/'))
    )
}

pub fn mu_plugin_path(root: &Path) -> PathBuf {
    root.join("wp-content").join("mu-plugins").join("localwi-tunnel.php")
}

/// None when the folder isn't a WordPress site.
pub fn write_mu_plugin(root: &Path, local_url: &str, public_url: &str) -> Option<PathBuf> {
    if !root.join("wp-content").is_dir() {
        return None;
    }
    let p = mu_plugin_path(root);
    fs::create_dir_all(p.parent()?).ok()?;
    fs::write(&p, mu_plugin_text(local_url, public_url)).ok()?;
    Some(p)
}

/// Only when it's still Localwi's own file.
pub fn remove_mu_plugin(p: &Path) {
    if fs::read_to_string(p).is_ok_and(|t| t.contains("Plugin Name: Localwi tunnel")) {
        let _ = fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Installs cloudflared, shares a local test server and opens it from outside.
    /// cargo test real_tunnel -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_tunnel() {
        use std::time::{Duration, Instant};
        let root = std::env::temp_dir().join(format!("localwi-tunnel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let msg = crate::tools::install_now(crate::tools::Tool::Cloudflared, &root, &|_| {}).expect("install");
        println!("{msg}");
        let exe = crate::tools::path(&root, crate::tools::Tool::Cloudflared).unwrap();
        // A tiny server echoing the Host header.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                use std::io::{Read, Write};
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let host = req.lines().find(|l| l.to_ascii_lowercase().starts_with("host:")).unwrap_or("").to_string();
                let cf = req.to_ascii_lowercase().contains("cf-connecting-ip");
                let body = crate::trf!("localwi-ok {host} cf={cf}", host, cf);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let log = root.join("tunnel.log");
        let mut child = start(&exe, "shop.test", port, &log).unwrap();
        let since = Instant::now();
        let url = loop {
            if let Some(u) = find_url(&fs::read_to_string(&log).unwrap_or_default()) {
                break u;
            }
            assert!(since.elapsed() < Duration::from_secs(60), "no address: {}", fs::read_to_string(&log).unwrap_or_default());
            std::thread::sleep(Duration::from_millis(500));
        };
        println!("{url}");
        let mut body = String::new();
        for _ in 0..30 {
            std::thread::sleep(Duration::from_secs(2));
            if let Ok(b) = crate::catalog::fetch_text(&url) {
                body = b;
                break;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        println!("{body}");
        assert!(body.contains("localwi-ok"), "no answer through the tunnel");
        assert!(body.to_ascii_lowercase().contains("host: shop.test"), "{body}");
        assert!(body.contains("cf=true"), "{body}");
        let _ = fs::remove_dir_all(&root);
    }

    /// Runs the mu-plugin in PHP with WordPress stand-ins: LOCALWI_PHP=<php.exe>.
    #[test]
    #[ignore]
    fn real_php_mu_plugin() {
        let php = std::env::var("LOCALWI_PHP").expect("LOCALWI_PHP");
        let dir = std::env::temp_dir().join(format!("localwi-mu-{}", std::process::id()));
        fs::create_dir_all(dir.join("wp-content")).unwrap();
        let plugin = write_mu_plugin(&dir, "https://shop.test", "https://a-b.trycloudflare.com").unwrap();
        let harness = dir.join("run.php");
        let script = r#"<?php
$GLOBALS['f'] = array();
function add_filter($h, $cb) { $GLOBALS['f'][$h] = $cb; }
$_SERVER['HTTP_CF_CONNECTING_IP'] = '1.2.3.4';
require $argv[1];
echo $GLOBALS['f']['option_home']('x'), "|", $_SERVER['HTTPS'], "|", $_SERVER['HTTP_HOST'], "|";
echo '<a href="https://shop.test/p">', '{"u":"http:\/\/shop.test\/x"}';
"#;
        fs::write(&harness, script).unwrap();
        let out = std::process::Command::new(&php).arg(&harness).arg(&plugin).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(
            text,
            r#"https://a-b.trycloudflare.com|on|a-b.trycloudflare.com|<a href="https://a-b.trycloudflare.com/p">{"u":"https:\/\/a-b.trycloudflare.com\/x"}"#,
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        // Without the Cloudflare header nothing changes.
        let path = plugin.display().to_string().replace('\\', "/");
        let local =
            std::process::Command::new(&php).arg("-r").arg(format!("function add_filter(){{echo 'HOOKED';}} require '{path}'; echo 'ok';")).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&local.stdout), "ok");
        remove_mu_plugin(&plugin);
        assert!(!plugin.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn url_from_log() {
        let log = "2026-11-17T18:00:00Z INF Requesting new quick Tunnel on trycloudflare.com...\n\
                   2026-11-17T18:00:01Z INF +----------------------------+\n\
                   2026-11-17T18:00:01Z INF |  https://brave-lion-sun-tree.trycloudflare.com                 |\n";
        assert_eq!(find_url(log).as_deref(), Some("https://brave-lion-sun-tree.trycloudflare.com"));
        assert_eq!(find_url("see https://api.trycloudflare.com/tunnel and https://example.com"), None);
        assert_eq!(find_url(""), None);
    }

    #[test]
    fn mu_plugin_escapes_and_targets_cloudflare_only() {
        let t = mu_plugin_text("https://shop.test/", "https://a-b.trycloudflare.com");
        assert!(t.contains("$localwi_local = 'https://shop.test';"));
        assert!(t.contains("$localwi_public = 'https://a-b.trycloudflare.com';"));
        assert!(t.contains("HTTP_CF_CONNECTING_IP"));
        assert!(mu_plugin_text("x'y", "z").contains("x\\'y"));
    }
}
