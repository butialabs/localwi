//! Windows/macOS differences: program names, shell, process groups, ports, opening things,
//! PATH, hosts file, sign-in start and Nix. Windows code mostly lives in the modules using it;
//! this holds the macOS side and shared helpers.

// The pure macOS helpers (quoting, profiles, Nix names) are tested on Windows too.
#![cfg_attr(windows, allow(dead_code))]

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Child;
use std::process::Command;
#[cfg(unix)]
use std::time::{Duration, Instant};

/// `exe!("nginx")` is "nginx.exe" on Windows, "nginx" elsewhere. Usable in constants.
#[cfg(windows)]
macro_rules! exe {
    ($name:literal) => {
        concat!($name, ".exe")
    };
}
#[cfg(not(windows))]
macro_rules! exe {
    ($name:literal) => {
        $name
    };
}
pub(crate) use exe;

/// `exe!` for a run-time name.
pub fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// For messages ("Windows asks you to allow it").
pub const OS_NAME: &str = if cfg!(target_os = "macos") {
    "macOS"
} else if cfg!(windows) {
    "Windows"
} else {
    "the system"
};

/// A PATH value with `rest` (the current PATH) last. Folders containing the separator are skipped.
pub fn join_path_env(dirs: &[PathBuf], rest: &str) -> String {
    let sep = if cfg!(windows) { ';' } else { ':' };
    let mut parts: Vec<String> = dirs.iter().map(|d| d.display().to_string()).filter(|d| !d.is_empty() && !d.contains(sep)).collect();
    if !rest.is_empty() {
        parts.push(rest.to_string());
    }
    parts.join(&sep.to_string())
}

/// macOS: folders `shell` puts back in front after the login profile runs.
pub const FRONT_PATH: &str = "LOCALWI_PATH";

/// `cmd /C` on Windows; the login zsh on macOS, so ~/.zprofile tools (nvm, Homebrew...) are found.
pub fn shell(command: &str) -> Command {
    #[cfg(windows)]
    {
        let mut c = crate::services::system_cmd("cmd");
        c.arg("/C").arg(command);
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = Command::new(if Path::new("/bin/zsh").is_file() { "/bin/zsh" } else { "/bin/sh" });
        c.arg("-lc").arg(format!("if [ -n \"${FRONT_PATH}\" ]; then PATH=\"${FRONT_PATH}:$PATH\"; export PATH; fi\n{command}"));
        c
    }
}

/// Own process group, so `end_tree` reaches its children (nginx workers, php-cgi, npm -> node).
/// Nothing to do on Windows (taskkill /t follows parent links).
pub fn own_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

/// The signal sent before forcing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// SIGTERM: most servers' clean shutdown.
    Terminate,
    /// SIGINT: PostgreSQL's fast shutdown (SIGTERM waits for clients).
    Interrupt,
}

/// macOS: signal the child's process group, wait `grace`, then force what's left.
#[cfg(unix)]
pub fn end_tree(child: &mut Child, ask: Ask, grace: Duration) {
    // Already reaped: its pid may belong to another process by now.
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    let pid = child.id() as libc::pid_t;
    // SAFETY: libc calls on a pid we started; an ended process only gives ESRCH.
    let group = unsafe { libc::getpgid(pid) } == pid;
    let target = if group { -pid } else { pid };
    let sig = match ask {
        Ask::Terminate => libc::SIGTERM,
        Ask::Interrupt => libc::SIGINT,
    };
    unsafe { libc::kill(target, sig) };
    let start = Instant::now();
    while start.elapsed() < grace {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Force whatever is left (the program or its children).
    unsafe { libc::kill(target, libc::SIGKILL) };
    let _ = child.kill();
    let _ = child.wait();
}

/// macOS: SIGTERM a process Localwi didn't start, SIGKILL after two seconds. True once gone.
#[cfg(unix)]
pub fn end_pid(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    if pid <= 1 {
        return false;
    }
    // SAFETY: libc calls; kill(pid, 0) only checks existence.
    if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
        return false;
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        if unsafe { libc::kill(pid, 0) } != 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe { libc::kill(pid, libc::SIGKILL) };
    std::thread::sleep(Duration::from_millis(100));
    unsafe { libc::kill(pid, 0) != 0 }
}

#[cfg(unix)]
pub fn pid_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: signal 0 only checks; EPERM means it exists but isn't ours.
    pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

/// macOS: a process's user id.
#[cfg(unix)]
pub fn process_uid(pid: u32) -> Option<u32> {
    let mut c = Command::new("/bin/ps");
    c.args(["-o", "uid=", "-p", &pid.to_string()]);
    let out = c.output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

#[cfg(unix)]
pub fn my_uid() -> u32 {
    // SAFETY: getuid can't fail.
    unsafe { libc::getuid() }
}

/// macOS: (port, pid) of every listening TCP socket, from `lsof`.
#[cfg(unix)]
pub fn tcp_listeners() -> Vec<(u16, u32)> {
    let out = Command::new(lsof()).args(["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pn"]).output();
    let Ok(out) = out else { return Vec::new() };
    parse_lsof(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(unix)]
fn lsof() -> &'static str {
    if Path::new("/usr/sbin/lsof").is_file() {
        "/usr/sbin/lsof"
    } else {
        "lsof"
    }
}

/// `lsof -F pn`: "p<pid>" starts a process, then "n<address>:<port>" per socket
/// ("n127.0.0.1:80", "n*:443", "n[::1]:3306").
#[cfg_attr(not(unix), allow(dead_code))]
pub fn parse_lsof(text: &str) -> Vec<(u16, u32)> {
    let mut out = Vec::new();
    let mut pid = 0u32;
    for line in text.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.trim().parse().unwrap_or(0);
        } else if let Some(n) = line.strip_prefix('n') {
            let port = n.rsplit_once(':').and_then(|(_, p)| p.trim().parse::<u16>().ok());
            if let Some(port) = port {
                if pid != 0 && !out.contains(&(port, pid)) {
                    out.push((port, pid));
                }
            }
        }
    }
    out
}

/// Names a program runs under: Nix wraps PHP (php-cgi runs as .php-cgi-wrapped), and mysqld
/// links to mariadbd.
pub fn process_names(name: &str) -> Vec<String> {
    let mut v = vec![name.to_string()];
    if !cfg!(windows) {
        if name.starts_with("php") {
            v.push(format!(".{name}-wrapped"));
        }
        if name == "mysqld" {
            v.push("mariadbd".into());
        }
    }
    v
}

/// macOS: `pgrep -x` under every name in process_names.
#[cfg(unix)]
pub fn pids_named(name: &str) -> Vec<u32> {
    let pgrep = if Path::new("/usr/bin/pgrep").is_file() { "/usr/bin/pgrep" } else { "pgrep" };
    let mut out: Vec<u32> = Vec::new();
    for n in process_names(name) {
        let found: Vec<u32> = Command::new(pgrep)
            .arg("-x")
            .arg(&n)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.trim().parse().ok()).collect())
            .unwrap_or_default();
        for p in found {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// macOS: from lsof, cached for a second (the status check asks for every service in a row).
/// None when lsof fails. No connecting: MariaDB logs every silently dropped connection.
#[cfg(unix)]
pub fn port_listening(port: u16) -> Option<bool> {
    use std::sync::Mutex;
    /// (read time, (port, pid) pairs)
    type Listeners = Option<(Instant, Vec<(u16, u32)>)>;
    static CACHE: Mutex<Listeners> = Mutex::new(None);
    let mut g = CACHE.lock().ok()?;
    let fresh = g.as_ref().is_some_and(|(t, _)| t.elapsed() < Duration::from_millis(900));
    if !fresh {
        let out = Command::new(lsof()).args(["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pn"]).output().ok()?;
        // lsof exits 1 when nothing listens; anything else without output is a failure.
        if !out.status.success() && !out.stdout.is_empty() {
            return None;
        }
        *g = Some((Instant::now(), parse_lsof(&String::from_utf8_lossy(&out.stdout))));
    }
    g.as_ref().map(|(_, l)| l.iter().any(|(p, _)| *p == port))
}

/// macOS: the program's file name ("nginx"), or "" when it's gone.
#[cfg(unix)]
pub fn process_name(pid: u32) -> String {
    let out = Command::new("/bin/ps").args(["-o", "comm=", "-p", &pid.to_string()]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    Path::new(&text).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(text)
}

/// macOS: `open` (Finder, browser, or the file's app).
#[cfg(unix)]
pub fn open(target: &str) {
    let _ = Command::new("/usr/bin/open").arg(target).spawn();
}

#[cfg(unix)]
pub fn open_text(path: &Path) {
    let _ = Command::new("/usr/bin/open").arg("-t").arg(path).spawn();
}

/// POSIX shell quoting: 'it'\''s'.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// AppleScript string literal: "a \"b\" \\ c".
pub fn applescript_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// macOS: a Terminal window in `dir` with `path` as PATH, running `command` if given.
#[cfg(unix)]
pub fn open_terminal(dir: &Path, path: &str, command: Option<&str>) -> Result<(), String> {
    let mut line = format!("cd {} && export PATH={}", sh_quote(&dir.display().to_string()), sh_quote(path));
    for (k, v) in db_client_env() {
        line.push_str(&format!(" && export {k}={}", sh_quote(&v)));
    }
    if let Some(c) = command {
        line.push_str(" && ");
        line.push_str(c);
    }
    let script = format!("tell application \"Terminal\"\nactivate\ndo script {}\nend tell", applescript_quote(&line));
    Command::new("/usr/bin/osascript").arg("-e").arg(script).spawn().map(|_| ()).map_err(|e| e.to_string())
}

pub fn hosts_file() -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\drivers\etc\hosts")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/etc/hosts")
    }
}

/// macOS: rerun this program as administrator with `args` (macOS asks for the password), then
/// flush the hosts cache. Waits for the person.
#[cfg(unix)]
pub fn run_self_as_admin(args: &[&str]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut line = sh_quote(&exe.display().to_string());
    for a in args {
        line.push(' ');
        line.push_str(&sh_quote(a));
    }
    line.push_str(" && (/usr/bin/dscacheutil -flushcache; /usr/bin/killall -HUP mDNSResponder; true)");
    let script = format!("do shell script {} with administrator privileges", applescript_quote(&line));
    let out = Command::new("/usr/bin/osascript").arg("-e").arg(script).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("-128") {
        Err(crate::i18n::tr("macOS didn't allow it (cancelled?)."))
    } else {
        Err(format!("the hosts file couldn't be written ({}).", err.trim()))
    }
}

/// macOS: the LaunchAgent that opens Localwi at sign-in.
#[cfg(unix)]
fn launch_agent() -> PathBuf {
    home().join("Library").join("LaunchAgents").join("com.butialabs.localwi.plist")
}

#[cfg(unix)]
pub fn set_run_at_login(on: bool) -> Result<(), String> {
    let file = launch_agent();
    if !on {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // Inside Localwi.app, open the app (one Dock icon); otherwise the program.
    let args: Vec<String> = match app_bundle() {
        Some(b) => vec!["/usr/bin/open".into(), "-a".into(), b.display().to_string()],
        None => vec![exe.display().to_string()],
    };
    std::fs::create_dir_all(file.parent().unwrap_or(Path::new("."))).map_err(|e| e.to_string())?;
    std::fs::write(&file, launch_agent_plist(&args)).map_err(|e| e.to_string())
}

/// Runs `args` once at sign-in.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn launch_agent_plist(args: &[String]) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let items: String = args.iter().map(|a| format!("    <string>{}</string>\n", esc(a))).collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>com.butialabs.localwi</string>\n  <key>ProgramArguments</key>\n  <array>\n{items}  </array>\n  <key>RunAtLoad</key>\n  <true/>\n</dict>\n</plist>\n"
    )
}

#[cfg(unix)]
pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// macOS: the Localwi.app around this program (…/Localwi.app/Contents/MacOS/localwi).
pub fn app_bundle() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && bundle.extension()? == "app").then(|| bundle.to_path_buf())
}

/// Bundled files (locales): Contents/Resources in Localwi.app, else next to the program.
pub fn resources_dir() -> Option<PathBuf> {
    match app_bundle() {
        Some(b) => Some(b.join("Contents").join("Resources")),
        None => std::env::current_exe().ok()?.parent().map(Path::to_path_buf),
    }
}

/// macOS: the MySQL/MariaDB socket, fixed and in the user's temp folder (socket paths are
/// limited to ~100 characters). Clients and PHP get it via MYSQL_UNIX_PORT and php.ini, since
/// Nix builds look in /run/mysqld, which doesn't exist on macOS.
pub fn mysql_socket() -> PathBuf {
    std::env::temp_dir().join("localwi-mysql.sock")
}

/// macOS: PostgreSQL's socket folder (the file name holds the port).
pub fn postgres_socket_dir() -> PathBuf {
    std::env::temp_dir()
}

/// macOS: variables pointing mysql, mariadb, psql and PHP's pgsql at Localwi's sockets. Set
/// for Localwi (children inherit them) and written into shims and new Terminal windows.
pub fn db_client_env() -> [(&'static str, String); 2] {
    [("MYSQL_UNIX_PORT", mysql_socket().display().to_string()), ("PGHOST", postgres_socket_dir().display().to_string())]
}

/// As sh `export` lines.
pub fn db_client_exports() -> String {
    db_client_env().iter().map(|(k, v)| format!("{k}={}; export {k}\n", sh_quote(v))).collect()
}

/// macOS, at start: PATH (see widen_path) and the database client variables.
#[cfg(unix)]
pub fn prepare_env() {
    widen_path();
    for (k, v) in db_client_env() {
        if std::env::var_os(k).is_none() {
            // SAFETY of set_var: called once at start, before any thread exists.
            std::env::set_var(k, v);
        }
    }
}

/// macOS: apps opened from Finder get /usr/bin:/bin:/usr/sbin:/sbin. Add Homebrew, Nix and the
/// user's tool folders so git, docker, node... are found.
#[cfg(unix)]
pub fn widen_path() {
    let current = std::env::var("PATH").unwrap_or_default();
    let have: Vec<PathBuf> = std::env::split_paths(&current).collect();
    let h = home();
    let extra = [
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        h.join(".nix-profile").join("bin"),
        PathBuf::from("/nix/var/nix/profiles/default/bin"),
        PathBuf::from("/run/current-system/sw/bin"),
        h.join(".local").join("bin"),
    ];
    let add: Vec<PathBuf> = extra.into_iter().filter(|d| d.is_dir() && !have.contains(d)).collect();
    if !add.is_empty() {
        // SAFETY of set_var: called once at start, before any thread exists.
        std::env::set_var("PATH", join_path_env(&add, &current));
    }
}

// ---------------------------------------------------------------- Nix (macOS services)

/// The system install (official and Determinate installers), else PATH.
pub fn nix_exe() -> Option<PathBuf> {
    let fixed = PathBuf::from("/nix/var/nix/profiles/default/bin/nix");
    if fixed.is_file() {
        return Some(fixed);
    }
    crate::services::find_on_path("nix")
}

/// The Nix install command (Determinate Systems installer).
pub const NIX_INSTALL: &str = "curl -fsSL https://install.determinate.systems/nix | sh -s -- install";

/// https://github.com/NixOS/nixpkgs/archive/<40 hex>.tar.gz -> the revision.
pub fn nixpkgs_rev(url: &str) -> Option<&str> {
    let rev = url.strip_prefix("https://github.com/NixOS/nixpkgs/archive/")?.strip_suffix(".tar.gz")?;
    (rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())).then_some(rev)
}

/// php84, postgresql_17, mariadb_114...
pub fn nix_attr_ok(attr: &str) -> bool {
    !attr.is_empty()
        && attr.len() <= 64
        && attr.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && attr.as_bytes()[0].is_ascii_alphabetic()
}

/// Pinned nixpkgs, attribute, main output.
pub fn nix_ref(url: &str, attr: &str) -> Option<String> {
    let rev = nixpkgs_rev(url)?;
    nix_attr_ok(attr).then(|| format!("github:NixOS/nixpkgs/{rev}#{attr}^out"))
}

/// A package inside a set, such as php84Extensions.xdebug: two plain attributes.
pub fn nix_ext_ref(url: &str, attr: &str) -> Option<String> {
    let rev = nixpkgs_rev(url)?;
    let parts: Vec<&str> = attr.split('.').collect();
    (parts.len() == 2 && parts.iter().all(|p| nix_attr_ok(p))).then(|| format!("github:NixOS/nixpkgs/{rev}#{attr}^out"))
}

/// Build (in practice, download from cache.nixos.org) and link at `link`, the version folder
/// under bin/<service>/; the link keeps the package from garbage collection. `log` gets nix's output.
pub fn nix_build(flake_ref: &str, link: &Path, log: &Path) -> Result<(), String> {
    let nix = nix_exe().ok_or("Nix isn't installed")?;
    let mut c = Command::new(nix);
    c.args(["--extra-experimental-features", "nix-command flakes", "build", "--no-update-lock-file", "--print-build-logs", "--out-link"])
        .arg(link)
        .arg(flake_ref);
    let out_file = std::fs::File::create(log).map_err(|e| e.to_string())?;
    let err_file = out_file.try_clone().map_err(|e| e.to_string())?;
    c.stdin(std::process::Stdio::null()).stdout(out_file).stderr(err_file);
    let status = c.status().map_err(|e| format!("nix: {e}"))?;
    if status.success() && link.exists() {
        Ok(())
    } else {
        let text = std::fs::read_to_string(log).unwrap_or_default();
        let last = text.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("").to_string();
        Err(if last.is_empty() { format!("nix build ended with {status}") } else { last })
    }
}

// ---------------------------------------------------------------- after a download (macOS)

/// macOS: make an unpacked download runnable: set the executable bit (zips drop it) and ad-hoc
/// sign unsigned programs (Apple silicon refuses them). Only regular files under bin/, sbin/
/// or the top folder.
#[cfg(unix)]
pub fn make_runnable(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut cands = Vec::new();
    for sub in [dir.to_path_buf(), dir.join("bin"), dir.join("sbin")] {
        if let Ok(rd) = std::fs::read_dir(&sub) {
            cands.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_file()));
        }
    }
    for p in cands {
        if !is_macho(&p) {
            continue;
        }
        if let Ok(meta) = std::fs::metadata(&p) {
            let mut perm = meta.permissions();
            if perm.mode() & 0o111 == 0 {
                perm.set_mode(perm.mode() | 0o755);
                let _ = std::fs::set_permissions(&p, perm);
            }
        }
        let signed = Command::new("/usr/bin/codesign").arg("-v").arg(&p).output().is_ok_and(|o| o.status.success());
        if !signed {
            let _ = Command::new("/usr/bin/codesign").args(["--force", "-s", "-"]).arg(&p).output();
        }
    }
}

/// Starts like a Mach-O program (thin or universal).
#[cfg_attr(not(unix), allow(dead_code))]
pub fn is_macho(p: &Path) -> bool {
    use std::io::Read;
    let mut b = [0u8; 4];
    let ok = std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut b)).is_ok();
    ok && matches!(u32::from_be_bytes(b), 0xfeedfacf | 0xcffaedfe | 0xfeedface | 0xcefaedfe | 0xcafebabe | 0xbebafeca)
}

/// Owner-only file (private keys).
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
        // An existing file keeps its mode through open(); force it private.
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(data)
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, data)
    }
}

/// rwxr-xr-x; nothing to do on Windows.
pub fn make_executable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

// ---------------------------------------------------------------- the person's PATH (macOS)

/// Marker lines of Localwi's block in ~/.zprofile and ~/.bash_profile.
const PROFILE_BEGIN: &str = "# >>> localwi >>>";
const PROFILE_END: &str = "# <<< localwi <<<";

#[cfg(unix)]
fn profiles() -> Vec<PathBuf> {
    let h = home();
    vec![h.join(".zprofile"), h.join(".bash_profile")]
}

/// The profile with Localwi's block listing `dirs` (first on PATH, in order), or without the
/// block when `dirs` is empty. Everything else stays.
pub fn profile_with_block(text: &str, dirs: &[PathBuf]) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line.trim() == PROFILE_BEGIN {
            inside = true;
            continue;
        }
        if inside {
            if line.trim() == PROFILE_END {
                inside = false;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !dirs.is_empty() {
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        let list: Vec<String> = dirs.iter().map(|d| sh_quote(&d.display().to_string())).collect();
        out.push_str(&format!(
            "{PROFILE_BEGIN}\n# Added by Localwi (its PATH manager); Localwi changes and removes these lines itself.\nfor d in {}; do case \":$PATH:\" in *\":$d:\"*) ;; *) PATH=\"$d:$PATH\" ;; esac; done; export PATH; unset d\n{PROFILE_END}\n",
            list.iter().rev().cloned().collect::<Vec<_>>().join(" ")
        ));
    }
    out
}

pub fn profile_dirs(text: &str) -> Vec<PathBuf> {
    let mut inside = false;
    for line in text.lines() {
        let t = line.trim();
        if t == PROFILE_BEGIN {
            inside = true;
        } else if t == PROFILE_END {
            inside = false;
        } else if inside {
            if let Some(rest) = t.strip_prefix("for d in ") {
                let list = rest.split("; do").next().unwrap_or("");
                let mut v: Vec<PathBuf> = shell_words(list).into_iter().map(PathBuf::from).collect();
                v.reverse();
                return v;
            }
        }
    }
    Vec::new()
}

/// Split single-quoted words written by `sh_quote`.
fn shell_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                quoted = !quoted;
                any = true;
            }
            '\\' if !quoted => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ' ' if !quoted => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            _ => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// macOS: add a folder to Localwi's block in ~/.zprofile and ~/.bash_profile (new Terminal
/// windows see it). `first`: before the block's other folders. Ok(true) when added.
#[cfg(unix)]
pub fn profile_add(dir: &Path, first: bool) -> Result<bool, String> {
    change_profiles(|dirs| {
        if dirs.iter().any(|d| d == dir) {
            return false;
        }
        if first {
            dirs.insert(0, dir.to_path_buf());
        } else {
            dirs.push(dir.to_path_buf());
        }
        true
    })
}

/// Ok(true) when it was there.
#[cfg(unix)]
pub fn profile_remove(dir: &Path) -> Result<bool, String> {
    change_profiles(|dirs| {
        let before = dirs.len();
        dirs.retain(|d| d != dir);
        dirs.len() != before
    })
}

#[cfg(unix)]
fn change_profiles(change: impl Fn(&mut Vec<PathBuf>) -> bool) -> Result<bool, String> {
    let mut changed = false;
    for p in profiles() {
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        let mut dirs = profile_dirs(&text);
        if change(&mut dirs) {
            std::fs::write(&p, profile_with_block(&text, &dirs)).map_err(|e| format!("{}: {e}", p.display()))?;
            changed = true;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_names() {
        let n = exe!("nginx");
        assert_eq!(n, if cfg!(windows) { "nginx.exe" } else { "nginx" });
        assert_eq!(exe_name("php-cgi"), if cfg!(windows) { "php-cgi.exe" } else { "php-cgi" });
    }

    #[test]
    fn path_values() {
        let dirs = [PathBuf::from("/a"), PathBuf::from("/b")];
        let sep = if cfg!(windows) { ";" } else { ":" };
        assert_eq!(join_path_env(&dirs, "/rest"), format!("/a{sep}/b{sep}/rest"));
        assert_eq!(join_path_env(&[], ""), "");
    }

    #[test]
    fn lsof_lines() {
        let text = "p101\nn127.0.0.1:80\nn*:443\np202\nn[::1]:3306\nn127.0.0.1:80\n";
        assert_eq!(parse_lsof(text), vec![(80, 101), (443, 101), (3306, 202), (80, 202)]);
    }

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert_eq!(applescript_quote(r#"a "b" \ c"#), r#""a \"b\" \\ c""#);
    }

    #[test]
    fn nix_references() {
        let rev = "f68407657ad294471eb4b2e65d193df26edf729f";
        let url = format!("https://github.com/NixOS/nixpkgs/archive/{rev}.tar.gz");
        assert_eq!(nixpkgs_rev(&url), Some(rev));
        assert_eq!(nix_ref(&url, "php84").as_deref(), Some(format!("github:NixOS/nixpkgs/{rev}#php84^out").as_str()));
        assert_eq!(nixpkgs_rev("https://github.com/NixOS/nixpkgs/archive/main.tar.gz"), None, "a branch moves: refused");
        assert_eq!(nixpkgs_rev(&url.replace("NixOS/nixpkgs", "someone/nixpkgs")), None);
        assert_eq!(nix_ref(&url, "php84 --impure"), None);
        assert_eq!(nix_ref(&url, "php84#x"), None);
        assert_eq!(nix_ref(&url, "-L"), None);
        assert!(nix_attr_ok("postgresql_17") && nix_attr_ok("mongodb-ce"));
    }

    #[test]
    fn profile_block_round_trip() {
        let a = PathBuf::from("/Users/me/Library/Application Support/Localwi/bin/shims");
        let b = PathBuf::from("/Users/me/it's here");
        let start = "export FOO=1\n";
        let with = profile_with_block(start, &[a.clone(), b.clone()]);
        assert!(with.starts_with("export FOO=1\n\n# >>> localwi >>>\n"));
        assert_eq!(profile_dirs(&with), vec![a.clone(), b.clone()]);
        // Changing it again keeps one block and the person's lines.
        let again = profile_with_block(&with, std::slice::from_ref(&b));
        assert_eq!(again.matches(PROFILE_BEGIN).count(), 1);
        assert_eq!(profile_dirs(&again), vec![b]);
        assert!(again.starts_with("export FOO=1\n"));
        // No folders: the block goes away.
        assert_eq!(profile_with_block(&again, &[]).trim_end(), "export FOO=1");
    }

    /// Run by a real shell, the block puts the folders first on PATH, in order, once.
    #[cfg(unix)]
    #[test]
    fn profile_block_sets_path() {
        let block = profile_with_block("", &[PathBuf::from("/x/first"), PathBuf::from("/x/second dir")]);
        let script = format!("PATH=/usr/bin:/bin\n{block}{block}echo \"$PATH\"");
        let out = Command::new("/bin/sh").arg("-c").arg(script).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "/x/first:/x/second dir:/usr/bin:/bin");
    }

    #[test]
    fn launch_agent_text() {
        let t = launch_agent_plist(&["/usr/bin/open".into(), "-a".into(), "/Applications/A&B.app".into()]);
        assert!(t.contains("<string>/Applications/A&amp;B.app</string>"));
        assert!(t.contains("<key>RunAtLoad</key>"));
    }

    #[cfg(unix)]
    #[test]
    fn ends_a_process_group() {
        // sh starts a child sleep; ending the group ends both.
        let mut c = Command::new("/bin/sh");
        c.args(["-c", "sleep 30 & echo $! ; wait"]).stdout(std::process::Stdio::piped());
        own_group(&mut c);
        let mut child = c.spawn().unwrap();
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(child.stdout.take().unwrap()), &mut line).unwrap();
        let grandchild: u32 = line.trim().parse().unwrap();
        assert!(pid_alive(grandchild));
        end_tree(&mut child, Ask::Terminate, Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!pid_alive(grandchild), "the child's own child was ended too");
    }

    #[cfg(unix)]
    #[test]
    fn sees_a_listening_port() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(tcp_listeners().contains(&(port, std::process::id())));
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(port_listening(port), Some(true));
        assert_eq!(process_uid(std::process::id()), Some(my_uid()));
    }
}
