//! `localwi --selftest <folder>`, run by CI on Windows and macOS: in a scratch folder, install
//! the services, make an HTTPS project, start everything, check each service answers, stop
//! everything and check nothing is left. Prints a line per check, writes selftest-report.txt,
//! and exits with the number of failures.
//!
//! Options after the folder:
//!   --services nginx,php,mysql,...  only these (default: all)
//!   --prefer mysql=MySQL            newest version whose name contains this text
//!                                   (MySQL instead of MariaDB in the mysql slot)
//!   --web-ports 8080,8443           Nginx's http and https ports (when 80/443 are taken)

use crate::recovery::ManagedChild as Child;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::catalog::{self, InstallState, Package};
use crate::services::{self, ServiceKind, ALL_SERVICES, STOP_ORDER};
use crate::settings::Settings;
use crate::sites::{self, Site, SiteKind, SslMode};

const HOST: &str = "selftest.test";
const MARK: &str = "localwi-selftest-ok";

struct Report {
    lines: Vec<String>,
    failed: u32,
}

impl Report {
    fn check(&mut self, name: &str, r: Result<String, String>) -> bool {
        let (ok, line) = match r {
            Ok(d) => (true, format!("PASS  {name}{}", if d.is_empty() { String::new() } else { format!(": {d}") })),
            Err(e) => (false, format!("FAIL  {name}: {e}")),
        };
        if !ok {
            self.failed += 1;
        }
        println!("{line}");
        self.lines.push(line);
        ok
    }

    fn note(&mut self, text: &str) {
        let line = format!("      {text}");
        println!("{line}");
        self.lines.push(line);
    }
}

/// `args`: the words after --selftest. Returns the exit code.
pub fn run(args: &[String]) -> i32 {
    let Some(folder) = args.first().map(PathBuf::from) else {
        eprintln!("usage: localwi --selftest <empty folder> [--services nginx,php,...] [--prefer mysql=MySQL]");
        return 100;
    };
    let mut only: Option<Vec<String>> = None;
    let mut prefer: Vec<(String, String)> = Vec::new();
    let mut web_ports: Option<(u16, u16)> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--services" => {
                only = args.get(i + 1).map(|v| v.split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect());
                i += 1;
            }
            "--web-ports" => {
                web_ports = args.get(i + 1).and_then(|v| v.split_once(',')).and_then(|(a, b)| Some((a.trim().parse().ok()?, b.trim().parse().ok()?)));
                i += 1;
            }
            "--prefer" => {
                if let Some((k, v)) = args.get(i + 1).and_then(|v| v.split_once('=')) {
                    prefer.push((k.trim().to_lowercase(), v.trim().to_string()));
                }
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    if let Err(e) = fs::create_dir_all(&folder) {
        eprintln!("can't make {}: {e}", folder.display());
        return 100;
    }
    // Absolute, but not canonicalize(): on Windows that gives \?\ paths Nginx can't read.
    let folder = std::path::absolute(&folder).unwrap_or(folder);
    // Everything Localwi writes goes here (settings::home_dir reads it).
    std::env::set_var("LOCALWI_HOME", &folder);

    let mut rep = Report { lines: Vec::new(), failed: 0 };
    rep.note(&format!("Localwi {} self-test on {} in {}", crate::updater::CURRENT, catalog::platform(), folder.display()));
    let wanted: Vec<ServiceKind> = ALL_SERVICES.iter().copied().filter(|k| only.as_ref().is_none_or(|o| o.iter().any(|s| s == k.def().key))).collect();

    let mut settings = Settings::load();
    settings.protect_databases = true;
    if let Some((http, https)) = web_ports {
        if let Some(n) = settings.services.get_mut(&ServiceKind::Nginx) {
            n.port = http;
            n.ssl_port = https;
        }
    }
    let mut children: Vec<(ServiceKind, Child)> = Vec::new();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        steps(&mut rep, &mut settings, &wanted, &prefer, &mut children);
    }));
    if result.is_err() {
        rep.check("self-test ran to the end", Err("it panicked (see above)".into()));
    }
    // Whatever happened, stop what was started and check it's gone.
    stop_all(&mut rep, &settings, &mut children);

    rep.note(&format!("{} check(s) failed", rep.failed));
    let _ = fs::write(folder.join("selftest-report.txt"), rep.lines.join("\n") + "\n");
    rep.failed.min(99) as i32
}

fn steps(rep: &mut Report, settings: &mut Settings, wanted: &[ServiceKind], prefer: &[(String, String)], children: &mut Vec<(ServiceKind, Child)>) {
    // 1. Install from the built-in lists, newest first as the Versions tab shows them.
    let all = catalog::fixed().lock().map(|g| g.packages.clone()).unwrap_or_default();
    let mut installed: Vec<ServiceKind> = Vec::new();
    for &kind in wanted {
        let key = kind.def().key;
        let mut list: Vec<&Package> = all.iter().filter(|p| p.service == key && p.usable()).collect();
        if let Some((_, want)) = prefer.iter().find(|(k, _)| k == key) {
            list.retain(|p| p.name.to_lowercase().contains(&want.to_lowercase()));
        }
        // Lists are sorted newest first within a name; take the first.
        let Some(pkg) = list.first() else {
            rep.check(&format!("install {key}"), Err(format!("no version listed for {}", catalog::platform())));
            continue;
        };
        let start = Instant::now();
        let r = catalog::install_blocking(pkg, &settings.root, &settings.data_dir, settings.protect_databases, &|st| {
            if let InstallState::Building = st {
                println!("      {key}: downloading with Nix...");
            }
        });
        let secs = start.elapsed().as_secs();
        if rep.check(&format!("install {} {} ({}s)", pkg.name, pkg.version, secs), r.map(|m| m.trim().to_string())) {
            if let Some(s) = settings.services.get_mut(&kind) {
                s.version = pkg.folder.clone();
            }
            installed.push(kind);
        }
    }
    for &kind in &installed {
        let found = services::exe_path(settings, kind);
        rep.check(
            &format!("{} program found", kind.def().key),
            found.map(|p| p.display().to_string()).ok_or_else(|| format!("{} not in its folder", kind.def().exe)),
        );
        if matches!(kind, ServiceKind::MySql | ServiceKind::PostgreSql) {
            let missing = services::missing_data_dir(settings, kind);
            rep.check(
                &format!("{} data folder made", kind.def().key),
                match missing {
                    None => Ok(String::new()),
                    Some(d) => Err(format!("{} is missing", d.display())),
                },
            );
        }
    }

    // Xdebug for the PHP installed, loaded the way the Xdebug php-cgi and php-debug load it.
    if installed.contains(&ServiceKind::Php) {
        let folder = services::current_version(settings, ServiceKind::Php).unwrap_or_default();
        let src = all.iter().find(|p| p.service == ServiceKind::Php.def().key && p.folder == folder).and_then(|p| p.xdebug.clone().map(|x| (x, p.nix)));
        match src {
            Some((src, nix)) => {
                if rep.check("install Xdebug", catalog::install_xdebug_blocking(settings, &folder, &src, nix)) {
                    rep.check("php loads Xdebug", php_has_xdebug(settings, &folder));
                }
            }
            None => rep.note(&format!("no Xdebug listed for {folder}")),
        }
    }

    // 2. A PHP project with HTTPS from the local CA.
    let has = |k: ServiceKind| installed.contains(&k);
    let mut site_list: Vec<Site> = Vec::new();
    services::assign_php_ports(settings, &Default::default(), &[]);
    if has(ServiceKind::Nginx) {
        let root = settings.document_root.join("selftest");
        let _ = fs::create_dir_all(&root);
        let _ = fs::write(root.join("index.php"), format!("<?php echo '{MARK} ' . PHP_VERSION;\n"));
        let _ = fs::write(root.join("parallel.php"), "<?php usleep(250000); echo getmypid();\n");
        let _ = fs::write(root.join("static.txt"), format!("{MARK} static\n"));
        let mut s = Site::new_default(settings);
        s.name = "selftest".into();
        s.host = HOST.into();
        s.root = root.display().to_string();
        s.kind = SiteKind::Php;
        s.ssl = SslMode::On;
        site_list.push(s);
        if crate::certs::ca_serial().is_empty() {
            rep.check("local CA made", crate::certs::create_ca().map(|()| String::new()));
        }
        let _ = sites::save(&site_list);
        rep.check("nginx config written", sites::write_nginx(settings, &site_list).map(|n| format!("{n} project(s)")));
        rep.check("nginx -t accepts it", services::nginx_test(settings).map(|()| String::new()));
    }

    // 3. Start, in Start all's order.
    for &kind in &installed {
        if kind == ServiceKind::Php {
            if let Some(d) = services::exe_path(settings, kind).and_then(|e| e.parent().map(Path::to_path_buf)) {
                let _ = services::ensure_php_ini(&d);
            }
        }
        if let Some(missing) = services::missing_data_dir(settings, kind) {
            rep.note(&format!("{} has no data folder yet ({})", kind.def().key, missing.display()));
        }
        let _ = services::ensure_performance_config(settings, kind);
        let port = settings.services[&kind].port;
        // Something else on the port would answer: report it instead of testing it.
        if services::port_open(port) {
            rep.check(
                &format!("start {}", kind.def().key),
                Err(format!("port {port} is already in use by another program (pids {:?})", services::port_owners(port))),
            );
            continue;
        }
        match services::start(settings, kind) {
            Ok(c) => {
                children.push((kind, c));
                let up = wait_port(port, Duration::from_secs(if kind == ServiceKind::MySql { 90 } else { 45 }));
                let last = children.last_mut().map(|(_, c)| c.try_wait().ok().flatten());
                let r = if up {
                    Ok(format!("port {port}"))
                } else {
                    Err(format!(
                        "nothing answers on port {port}{}; log: {}",
                        match last {
                            Some(Some(s)) => format!(" (it ended: {s})"),
                            _ => String::new(),
                        },
                        log_tail(&services::service_log(kind))
                    ))
                };
                rep.check(&format!("start {}", kind.def().key), r);
                if kind == ServiceKind::Php {
                    if let Some(folder) = services::current_version(settings, kind) {
                        for p in services::php_worker_ports(settings, None).into_iter().skip(1) {
                            rep.check(
                                &format!("PHP worker {p}"),
                                services::start_worker(settings, &folder, p).and_then(|worker| {
                                    children.push((kind, worker));
                                    wait_port(p, Duration::from_secs(10)).then(|| format!("port {p}")).ok_or_else(|| "worker did not start".into())
                                }),
                            );
                        }
                    }
                }
            }
            Err(e) => {
                rep.check(&format!("start {}", kind.def().key), Err(e));
            }
        }
    }

    // 4. Each service answers.
    let sv = |k: ServiceKind| settings.services[&k].clone();
    if has(ServiceKind::Nginx) {
        let http = sv(ServiceKind::Nginx).port;
        rep.check("http static file through Nginx", curl(&format!("http://{HOST}:{http}/static.txt"), HOST, http, None).and_then(|b| expect(&b, MARK)));
        if has(ServiceKind::Php) {
            rep.check("http PHP page through Nginx", curl(&format!("http://{HOST}:{http}/"), HOST, http, None).and_then(|b| expect(&b, MARK)));
            let https = sv(ServiceKind::Nginx).ssl_port;
            let (ca, _) = crate::certs::ca_files();
            rep.check("https PHP page with Localwi's CA", curl(&format!("https://{HOST}:{https}/"), HOST, https, Some(&ca)).and_then(|b| expect(&b, MARK)));
            // PHP serves concurrent requests (php-cgi children on macOS).
            rep.check("4 PHP requests at once", parallel_requests(HOST, http, 4));
        }
    }
    if has(ServiceKind::MySql) {
        rep.check("MySQL/MariaDB answers a query", mysql_query(settings, false));
        if !cfg!(windows) {
            rep.check("MySQL/MariaDB answers through its socket (localhost)", mysql_query(settings, true));
        }
        if settings.protect_databases {
            rep.check(
                "MySQL/MariaDB root has a password",
                if services::db_password_for(settings, ServiceKind::MySql).is_some() { Ok(String::new()) } else { Err("none was set".into()) },
            );
        }
        if has(ServiceKind::Php) && has(ServiceKind::Nginx) {
            rep.check("PHP connects to MySQL/MariaDB (mysqli, localhost)", php_mysql(settings));
        }
    }
    if has(ServiceKind::PostgreSql) {
        rep.check("PostgreSQL answers a query", psql_query(settings));
    }
    if has(ServiceKind::Redis) {
        rep.check("Redis PING", talk(sv(ServiceKind::Redis).port, b"PING\r\n", "+PONG"));
    }
    if has(ServiceKind::Memcached) {
        rep.check("Memcached version", talk(sv(ServiceKind::Memcached).port, b"version\r\n", "VERSION"));
    }
    if has(ServiceKind::RustFs) {
        rep.check(
            "RustFS answers S3 (health)",
            curl(&format!("http://127.0.0.1:{}/health", sv(ServiceKind::RustFs).port), "127.0.0.1", sv(ServiceKind::RustFs).port, None).map(|_| String::new()),
        );
        // The console answers 503 "waiting for iam" until IAM is ready; then 200 (SPA) or 403 (API).
        let console_url = format!("http://127.0.0.1:{}/", services::RUSTFS_CONSOLE_PORT);
        rep.check(
            "RustFS web console",
            retry(20, || {
                let r = curl(&console_url, "127.0.0.1", services::RUSTFS_CONSOLE_PORT, None).map(|_| String::new());
                r.or_else(|e| if e.starts_with("HTTP 403") { Ok(String::new()) } else { Err(e) })
            }),
        );
    }
    if has(ServiceKind::Mailpit) {
        rep.check("Mailpit SMTP greets", talk(sv(ServiceKind::Mailpit).port, b"", "220"));
        rep.check(
            "Mailpit web inbox",
            curl(&format!("http://127.0.0.1:{}/api/v1/info", services::MAILPIT_WEB_PORT), "127.0.0.1", services::MAILPIT_WEB_PORT, None).map(|_| String::new()),
        );
    }
    if has(ServiceKind::MongoDb) {
        rep.check("MongoDB listens", if services::port_open(sv(ServiceKind::MongoDb).port) { Ok(String::new()) } else { Err("not listening".into()) });
    }

    // 5. The listeners belong to this user (the "another account" check sees them as ours).
    for (kind, _) in children.iter() {
        let port = settings.services[kind].port;
        if services::port_open(port) {
            rep.check(
                &format!("{} port {port} is held by this user", kind.def().key),
                if crate::acl::port_listener_is_mine(port) { Ok(String::new()) } else { Err("seen as another account's".into()) },
            );
        }
    }
}

/// Stop every service like Quit, then check ports are free and no program is left.
fn stop_all(rep: &mut Report, settings: &Settings, children: &mut Vec<(ServiceKind, Child)>) {
    if children.is_empty() {
        return;
    }
    for k in STOP_ORDER {
        while let Some(i) = children.iter().position(|(c, _)| *c == k) {
            let (_, mut child) = children.remove(i);
            services::stop(settings, k, Some(&mut child));
        }
    }
    std::thread::sleep(Duration::from_millis(500));
    for k in ALL_SERVICES {
        let port = settings.services[&k].port;
        let exe = k.def().exe;
        let mine: Vec<u32> = services::pids_by_image(exe).into_iter().filter(|p| crate::acl::process_is_mine(*p) == Some(true)).collect();
        let installed = services::exe_path(settings, k).is_some();
        if !installed {
            continue;
        }
        let free = !wait_port_open_for(port, Duration::from_secs(5));
        rep.check(
            &format!("{} stopped", k.def().key),
            if free && mine.is_empty() {
                Ok(String::new())
            } else {
                Err(format!("port {port} {} ; {exe} still running: {mine:?}", if free { "free" } else { "still in use" }))
            },
        );
    }
}

/// Retry `f` up to `n` times (a service warming up, e.g. RustFS's console).
fn retry(n: u32, f: impl Fn() -> Result<String, String>) -> Result<String, String> {
    let mut last = Err("no tries".into());
    for _ in 0..n {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) => {
                last = Err(e);
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    last
}

fn wait_port(port: u16, limit: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if services::port_open(port) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    false
}

/// True when the port is still open after `limit`.
fn wait_port_open_for(port: u16, limit: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if !services::port_open(port) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    services::port_open(port)
}

fn log_tail(p: &Path) -> String {
    services::tail(p, 6).map(|t| t.replace('\n', " | ")).unwrap_or_else(|e| e)
}

fn expect(body: &str, want: &str) -> Result<String, String> {
    if body.contains(want) {
        Ok(body.trim().chars().take(60).collect())
    } else {
        Err(format!("answer doesn't have \"{want}\": {}", body.trim().chars().take(200).collect::<String>()))
    }
}

/// System curl, with the name resolved to 127.0.0.1 (no hosts file needed).
fn curl(url: &str, host: &str, port: u16, ca: Option<&Path>) -> Result<String, String> {
    let mut c = services::system_cmd("curl");
    c.args(["-s", "-S", "--max-time", "20", "--resolve", &format!("{host}:{port}:127.0.0.1")]);
    if let Some(ca) = ca {
        c.arg("--cacert").arg(ca);
        // Windows' curl (Schannel) asks for a revocation list the local CA doesn't publish.
        if cfg!(windows) {
            c.arg("--ssl-no-revoke");
        }
    }
    c.arg("-w").arg("\n%{http_code}").arg(url);
    services::hide_window(&mut c);
    let out = c.output().map_err(|e| format!("curl: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", text.as_str()));
    match code.trim() {
        "200" => Ok(body.to_string()),
        c => Err(format!("HTTP {c}: {} {}", body.trim().chars().take(200).collect::<String>(), String::from_utf8_lossy(&out.stderr).trim())),
    }
}

fn parallel_requests(host: &str, port: u16, n: usize) -> Result<String, String> {
    let start = Instant::now();
    let handles: Vec<_> = (0..n)
        .map(|_| {
            let host = host.to_string();
            std::thread::spawn(move || curl(&format!("http://{host}:{port}/parallel.php"), &host, port, None))
        })
        .collect();
    let mut pids = std::collections::HashSet::new();
    for h in handles {
        let response = h.join().map_err(|_| "a request thread panicked".to_string())??;
        pids.insert(response.trim().parse::<u32>().map_err(|_| format!("unexpected worker response: {response}"))?);
    }
    if pids.len() < 2 {
        return Err("all concurrent requests ran on the same PHP worker".into());
    }
    Ok(format!("{} workers in {} ms", pids.len(), start.elapsed().as_millis()))
}

/// Read until the answer starts with `want`.
fn talk(port: u16, send: &[u8], want: &str) -> Result<String, String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(5))).map_err(|e| e.to_string())?;
    if !send.is_empty() {
        s.write_all(send).map_err(|e| e.to_string())?;
    }
    let mut buf = [0u8; 512];
    let n = s.read(&mut buf).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&buf[..n]).trim().to_string();
    if text.starts_with(want) {
        Ok(text.chars().take(60).collect())
    } else {
        Err(format!("answered \"{text}\""))
    }
}

/// A PHP page connecting with mysqli to "localhost" (socket on macOS, TCP on Windows).
/// `php -d zend_extension=... -m` lists Xdebug.
fn php_has_xdebug(settings: &Settings, folder: &str) -> Result<String, String> {
    let ext = services::xdebug_path(settings, folder).ok_or("not found after installing")?;
    let dir = services::php_dir(settings, folder).ok_or("PHP not found")?;
    let out =
        Command::new(dir.join(crate::platform::exe_name("php"))).args(services::xdebug_args(settings, &ext)).arg("-m").output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    if text.lines().any(|l| l.trim() == "Xdebug") {
        Ok(ext.display().to_string())
    } else {
        Err(text.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("no output").to_string())
    }
}

fn php_mysql(settings: &Settings) -> Result<String, String> {
    let root = settings.document_root.join("selftest");
    let pw = services::db_password_for(settings, ServiceKind::MySql).unwrap_or_default();
    let port = settings.services[&ServiceKind::MySql].port;
    let page = format!(
        "<?php mysqli_report(MYSQLI_REPORT_OFF); $m = @new mysqli('localhost', 'root', '{}', '', {port}); echo $m->connect_errno ? 'ERR ' . $m->connect_error : 'DB ' . $m->server_info;\n",
        pw.replace('\\', "\\\\").replace('\'', "\\'")
    );
    fs::write(root.join("db.php"), page).map_err(|e| e.to_string())?;
    let http = settings.services[&ServiceKind::Nginx].port;
    let body = curl(&format!("http://{HOST}:{http}/db.php"), HOST, http, None)?;
    if body.starts_with("DB ") {
        Ok(body.trim().to_string())
    } else {
        Err(body.trim().to_string())
    }
}

/// `mysql -e "SELECT VERSION()"` (mariadb's client on MariaDB) as root, over TCP or the socket
/// (`socket`: macOS).
fn mysql_query(settings: &Settings, socket: bool) -> Result<String, String> {
    let exe = services::exe_path(settings, ServiceKind::MySql).ok_or("not installed")?;
    let dir = exe.parent().ok_or("no folder")?;
    let client = [crate::platform::exe!("mysql"), crate::platform::exe!("mariadb")]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file())
        .ok_or("no mysql client next to the server")?;
    let port = settings.services[&ServiceKind::MySql].port;
    let mut c = Command::new(client);
    if socket {
        c.args(["-h", "localhost"]);
    } else {
        c.args(["-h", "127.0.0.1", "-P", &port.to_string()]);
    }
    c.args(["-u", "root", "-N", "-e", "SELECT VERSION()"]);
    if let Some(pw) = services::db_password_for(settings, ServiceKind::MySql) {
        c.env("MYSQL_PWD", pw);
    }
    services::capture(c, Duration::from_secs(20)).map(|o| o.trim().to_string())
}

fn psql_query(settings: &Settings) -> Result<String, String> {
    let exe = services::exe_path(settings, ServiceKind::PostgreSql).ok_or("not installed")?;
    let psql = exe.with_file_name(crate::platform::exe!("psql"));
    let port = settings.services[&ServiceKind::PostgreSql].port;
    let mut c = Command::new(psql);
    c.args(["-h", "127.0.0.1", "-p", &port.to_string(), "-U", "postgres", "-d", "postgres", "-tAc", "SELECT version()"]);
    if let Some(pw) = services::db_password_for(settings, ServiceKind::PostgreSql) {
        c.env("PGPASSWORD", pw);
    }
    services::capture(c, Duration::from_secs(20)).map(|o| o.trim().chars().take(60).collect())
}
