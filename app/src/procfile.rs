//! The install's usr\Procfile and project Procfiles.
//!
//! usr\Procfile lines:
//!   Program Name: [autorun] COMMANDS env_file=PATH pwd=PATH VAR=VALUE VAR2="VALUE WITH SPACE"
//! - a colon is required;
//! - autorun starts it with the services;
//! - env_file and pwd are removed from the command; other KEY=VALUE words become environment
//!   variables; relative paths are relative to the install folder;
//! - lines starting with ; or # are comments.
//!
//! Project Procfiles use the common `name: command` form.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub name: String,
    pub command: String,
    pub autorun: bool,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
}

/// Keeps "quoted text" (and KEY="quoted text") together.
fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for ch in s.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                cur.push(ch);
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn is_key(k: &str) -> bool {
    let mut cs = k.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_') && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn unquote(v: &str) -> String {
    v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(v).to_string()
}

/// $VAR and ${VAR} take the line's own values.
fn expand(cmd: &str, env: &[(String, String)]) -> String {
    let mut s = cmd.to_string();
    for (k, v) in env {
        s = s.replace(&format!("${{{k}}}"), v).replace(&format!("${k}"), v);
    }
    s
}

/// Returns the entries and the malformed lines.
pub fn parse_localwi(text: &str, root: &Path) -> (Vec<Proc>, Vec<String>) {
    parse_localwi_with(text, root, |f| fs::read_to_string(f).unwrap_or_default())
}

fn parse_localwi_with(text: &str, root: &Path, mut read_env: impl FnMut(&Path) -> String) -> (Vec<Proc>, Vec<String>) {
    let mut procs = Vec::new();
    let mut bad = Vec::new();
    for line in text.lines() {
        let l = line.trim().trim_start_matches('\u{feff}');
        if l.is_empty() || l.starts_with(';') || l.starts_with('#') || l.starts_with("--") {
            continue;
        }
        let Some((name, rest)) = l.split_once(':') else {
            bad.push(format!("Wrong format: {l}\nA Proc line must have colon \":\". Format:\nProgram Name: COMMANDS"));
            continue;
        };
        let mut autorun = false;
        let mut cwd = None;
        let mut env_file = None;
        let mut env: Vec<(String, String)> = Vec::new();
        let mut cmd_words = Vec::new();
        for (i, w) in words(rest).into_iter().enumerate() {
            if i == 0 && w.eq_ignore_ascii_case("autorun") {
                autorun = true;
                continue;
            }
            if let Some((k, v)) = w.split_once('=') {
                if is_key(k) {
                    let v = unquote(v);
                    match k.to_lowercase().as_str() {
                        "pwd" => cwd = Some(root.join(native_seps(&v))),
                        "env_file" => env_file = Some(root.join(native_seps(&v))),
                        _ => env.push((k.to_string(), v)),
                    }
                    continue;
                }
            }
            cmd_words.push(w);
        }
        if let Some(f) = env_file {
            let mut from_file = crate::sites::parse_env(&read_env(&f));
            from_file.extend(env);
            env = from_file;
        }
        let command = expand(&cmd_words.join(" "), &env);
        if command.trim().is_empty() {
            continue;
        }
        procs.push(Proc { name: name.trim().to_string(), command, autorun, cwd, env });
    }
    (procs, bad)
}

pub fn parse_project(text: &str) -> Vec<Proc> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let (n, c) = l.split_once(':')?;
            let (n, c) = (n.trim(), c.trim());
            (!n.is_empty() && !c.is_empty() && !n.contains(char::is_whitespace)).then(|| Proc {
                name: n.to_string(),
                command: c.to_string(),
                autorun: true,
                cwd: None,
                env: Vec::new(),
            })
        })
        .collect()
}

/// A program line as written, for in-place edits: line number, name, autorun and the rest.
#[derive(Clone, Debug, PartialEq)]
pub struct RawLine {
    pub line: usize,
    pub name: String,
    pub autorun: bool,
    pub rest: String,
}

pub fn raw_entries(text: &str) -> Vec<RawLine> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let l = line.trim().trim_start_matches('\u{feff}');
        if l.is_empty() || l.starts_with(';') || l.starts_with('#') || l.starts_with("--") {
            continue;
        }
        let Some((name, rest)) = l.split_once(':') else { continue };
        let rest = rest.trim();
        let (autorun, rest) = match rest.split_once(char::is_whitespace) {
            Some((w, r)) if w.eq_ignore_ascii_case("autorun") => (true, r.trim()),
            _ if rest.eq_ignore_ascii_case("autorun") => (true, ""),
            _ => (false, rest),
        };
        out.push(RawLine { line: i, name: name.trim().to_string(), autorun, rest: rest.to_string() });
    }
    out
}

/// Or why the fields can't make one.
pub fn format_line(name: &str, autorun: bool, rest: &str) -> Result<String, String> {
    let (name, rest) = (name.trim(), rest.trim());
    if name.is_empty() || name.contains(':') || name.starts_with([';', '#']) || name.starts_with("--") {
        return Err(crate::i18n::tr("Give the program a name without a colon (:), and not starting with ; # or --."));
    }
    if rest.is_empty() {
        return Err(crate::i18n::tr("Type the command that runs it."));
    }
    if name.contains(['\r', '\n']) || rest.contains(['\r', '\n']) {
        return Err(crate::i18n::tr("A program takes one line."));
    }
    Ok(format!("{name}: {}{rest}", if autorun { "autorun " } else { "" }))
}

/// (Some, Some) replaces line `line`, (Some, None) removes it, (None, Some) appends. Other lines
/// and line ends stay as they are.
pub fn set_line(text: &str, line: Option<usize>, new: Option<&str>) -> String {
    let eol = if text.contains("\r\n") || text.is_empty() { "\r\n" } else { "\n" };
    let mut lines: Vec<&str> = text.lines().collect();
    match (line, new) {
        (Some(i), Some(n)) if i < lines.len() => lines[i] = n,
        (Some(i), None) if i < lines.len() => {
            lines.remove(i);
        }
        (None, Some(n)) => lines.push(n),
        _ => {}
    }
    if lines.is_empty() {
        return String::new();
    }
    lines.join(eol) + eol
}

/// Procfiles use "/"; converts to this system's separator.
fn native_seps(v: &str) -> String {
    if cfg!(windows) {
        v.replace('/', "\\")
    } else {
        v.to_string()
    }
}

pub fn project_procfile(folder: &Path) -> Option<PathBuf> {
    let own = if cfg!(windows) { "Procfile.windows" } else { "Procfile.macos" };
    ["Procfile", own, "Procfile.dev"].iter().map(|n| folder.join(n)).find(|p| p.is_file())
}

pub fn localwi_procfile(root: &Path) -> PathBuf {
    root.join("usr").join("Procfile")
}

/// Give a `cmd /C` child Localwi's PATH and the project's variables without letting the
/// project folder supply commands: cmd.exe searches the current folder before PATH, so
/// NoDefaultCurrentDirectoryInExePath is set (last, so .env can't undo it); a project PATH is
/// appended after Localwi's without relative entries such as "."; PATHEXT is ignored.
pub fn apply_env(c: &mut std::process::Command, env: &[(String, String)], path_env: &str) {
    let sep = if cfg!(windows) { ';' } else { ':' };
    let mut path = path_env.to_string();
    for (k, v) in env {
        if k.eq_ignore_ascii_case("PATH") {
            for e in v.split(sep).map(str::trim).filter(|e| !e.is_empty()) {
                if Path::new(e.trim_matches('"')).is_absolute() {
                    if !path.is_empty() {
                        path.push(sep);
                    }
                    path.push_str(e);
                }
            }
        } else if !k.eq_ignore_ascii_case("PATHEXT") && !k.eq_ignore_ascii_case("NoDefaultCurrentDirectoryInExePath") {
            c.env(k, v);
        }
    }
    if !path.is_empty() {
        // macOS: the login profile may put other folders first (Homebrew's PHP); platform::shell
        // puts this PATH back in front.
        if !cfg!(windows) {
            c.env(crate::platform::FRONT_PATH, &path);
        }
        c.env("PATH", path);
    }
    if cfg!(windows) {
        c.env("NoDefaultCurrentDirectoryInExePath", "1");
    }
}

/// Output goes to `log`.
pub fn run(command: &str, cwd: &Path, env: &[(String, String)], path_env: &str, log: &Path) -> Result<Child, String> {
    if let Some(p) = log.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let out = fs::File::create(log).map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut c = crate::platform::shell(command);
    if cwd.is_dir() {
        c.current_dir(cwd);
    }
    apply_env(&mut c, env, path_env);
    c.stdin(Stdio::null()).stdout(out).stderr(err);
    crate::services::hide_window(&mut c);
    crate::platform::own_group(&mut c);
    c.spawn().map_err(|e| crate::trf!("Couldn't start \"{command}\": {e}", command, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A .bat named like a tool in the project folder isn't run.
    #[cfg(windows)]
    #[test]
    fn project_folder_cant_stand_in_for_a_tool() {
        let dir = std::env::temp_dir().join(format!("localwi-cwd-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("lwfaketool.bat"), "@echo PLANTED\r\n").unwrap();
        // Whatever this process inherited: run() must set the variable itself.
        std::env::remove_var("NoDefaultCurrentDirectoryInExePath");
        let log = dir.join("out.log");
        let path = std::env::var("PATH").unwrap_or_default();
        let mut child = run("lwfaketool", &dir, &[], &path, &log).unwrap();
        child.wait().unwrap();
        let out = fs::read_to_string(&log).unwrap_or_default();
        assert!(!out.contains("PLANTED"), "the project's lwfaketool.bat ran: {out}");
        // Nor through a project .env PATH pointing back at its folder.
        for p in [".", ".\\", "sub\\..", "."] {
            let env = vec![("Path".to_string(), crate::trf!("{p};C:\\Windows\\System32", p))];
            let mut child = run("lwfaketool", &dir, &env, &path, &log).unwrap();
            child.wait().unwrap();
            let out = fs::read_to_string(&log).unwrap_or_default();
            assert!(!out.contains("PLANTED"), "a .env PATH of {p} ran the project's lwfaketool.bat: {out}");
        }
        // Without the setting cmd.exe would run it, so the test covers the lookup.
        let plain =
            crate::services::system_cmd("cmd").args(["/C", "lwfaketool"]).current_dir(&dir).env_remove("NoDefaultCurrentDirectoryInExePath").output().unwrap();
        assert!(String::from_utf8_lossy(&plain.stdout).contains("PLANTED"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn localwi_lines() {
        let root = Path::new(r"C:\localwi");
        let text = "; comment\n# Help\nMy Cool App: autorun node start $PORT PORT=9000 PWD=usr/proj/myapp DB_PASS=\"a b\"\nNo colon here\nTool: \"C:/Program Files/x.exe\" --flag=1\n";
        let (procs, bad) = parse_localwi(text, root);
        assert_eq!(bad.len(), 1);
        assert_eq!(procs.len(), 2);
        assert_eq!(procs[0].name, "My Cool App");
        assert!(procs[0].autorun);
        assert_eq!(procs[0].command, "node start 9000");
        assert_eq!(procs[0].cwd, Some(root.join("usr").join("proj").join("myapp")));
        assert!(procs[0].env.contains(&("DB_PASS".into(), "a b".into())));
        assert!(!procs[1].autorun);
        assert_eq!(procs[1].command, "\"C:/Program Files/x.exe\" --flag=1");
        // The install's own Procfile: only comments today.
        if let Ok(real) = std::fs::read_to_string(r"C:\localwi\usr\Procfile") {
            let (p, b) = parse_localwi(&real, root);
            assert!(b.is_empty(), "{b:?}");
            let _ = p;
        }
    }

    #[test]
    fn raw_lines_edit_in_place() {
        let text = "; Localwi Procfile\r\n# Format: Name: [autorun] COMMAND\r\nQueue: autorun php artisan queue:work pwd=www/shop\r\nWatch: npm run dev\r\n";
        let raw = raw_entries(text);
        assert_eq!(raw.len(), 2);
        assert_eq!(raw[0], RawLine { line: 2, name: "Queue".into(), autorun: true, rest: "php artisan queue:work pwd=www/shop".into() });
        assert!(!raw[1].autorun);
        // Changing one line keeps the comments and the other line byte for byte.
        let line = format_line("Watch", true, "npm run watch").unwrap();
        let edited = set_line(text, Some(raw[1].line), Some(&line));
        assert_eq!(
            edited,
            "; Localwi Procfile\r\n# Format: Name: [autorun] COMMAND\r\nQueue: autorun php artisan queue:work pwd=www/shop\r\nWatch: autorun npm run watch\r\n"
        );
        let removed = set_line(&edited, Some(2), None);
        assert_eq!(removed, "; Localwi Procfile\r\n# Format: Name: [autorun] COMMAND\r\nWatch: autorun npm run watch\r\n");
        let added = set_line(&removed, None, Some("Mail: mailer"));
        assert!(added.ends_with("Watch: autorun npm run watch\r\nMail: mailer\r\n"));
        assert_eq!(parse_localwi(&added, Path::new(r"C:\l")).0.len(), 2);
        // LF files stay LF; a new file gets Windows line ends.
        assert_eq!(set_line("a: b\n", None, Some("c: d")), "a: b\nc: d\n");
        assert_eq!(set_line("", None, Some("c: d")), "c: d\r\n");
        assert!(format_line("a:b", false, "x").is_err());
        assert!(format_line("a", false, " ").is_err());
        assert!(format_line("# a", false, "x").is_err());
    }

    #[test]
    fn project_procfile() {
        let p = parse_project("web: php -S 0.0.0.0:8000\n# note\nworker: php artisan queue:work\n");
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].name, "worker");
    }
}
