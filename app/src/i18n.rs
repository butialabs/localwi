//! Interface language. English and pt-BR are built in; other languages, or corrections to a
//! built-in one, come from <code>.json files in `locales` beside localwi.exe or in usr\locales
//! (format in locales/README.md). Keys are the English text; missing entries stay English.
//! Shared widgets look their text up; text with values uses `trf!` with `{name}` placeholders.
//! en-US.json, the base for new languages, is generated from the source by
//! `base_locale_is_current` (LOCALWI_UPDATE_LOCALE=1 rewrites it) and written to usr\locales at start.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use serde::Deserialize;

pub const ENGLISH: &str = "en";
/// English, so it isn't listed as a second language.
pub const BASE: &str = "en-US";
/// locales/en-US.json
const BASE_JSON: &str = include_str!("../locales/en-US.json");
const BUILTIN: &[&str] = &[include_str!("../locales/pt-BR.json")];

fn builtin() -> impl Iterator<Item = LocaleFile> {
    BUILTIN.iter().filter_map(|json| serde_json::from_str::<LocaleFile>(json).ok())
}

/// Marks a text stored in a table so the base file has it; shown later through `tr`.
pub const fn mark(english: &'static str) -> &'static str {
    english
}

/// `tr` returning `&'static str`. Each distinct translation is kept for the program's life.
pub fn trs(english: &'static str) -> &'static str {
    static KEPT: OnceLock<RwLock<HashMap<String, &'static str>>> = OnceLock::new();
    let translated = match table().read().ok().and_then(|t| t.get(english).filter(|s| !s.is_empty()).cloned()) {
        Some(t) => t,
        None => return english,
    };
    let kept = KEPT.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some(s) = kept.read().ok().and_then(|k| k.get(&translated).copied()) {
        return s;
    }
    let s: &'static str = Box::leak(translated.clone().into_boxed_str());
    if let Ok(mut k) = kept.write() {
        k.insert(translated, s);
    }
    s
}

/// `trf!("Port {port} is in use.", port)` or `trf!("\"{name}\" was removed.", name = site.name)`.
#[macro_export]
macro_rules! trf {
    ($template:literal $(, $key:ident $(= $value:expr)?)* $(,)?) => {
        $crate::i18n::fill($template, &[$($crate::trf!(@arg $key $(= $value)?)),*])
    };
    (@arg $key:ident = $value:expr) => {
        (stringify!($key), &$value as &dyn ::std::fmt::Display)
    };
    (@arg $key:ident) => {
        (stringify!($key), &$key as &dyn ::std::fmt::Display)
    };
}

/// `template` translated, with each `{name}` replaced.
pub fn fill(template: &str, values: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = tr(template);
    for (name, value) in values {
        let slot = format!("{{{name}}}");
        debug_assert!(template.contains(&slot), "no {slot} in \"{template}\"");
        out = out.replace(&slot, &value.to_string());
    }
    out
}

/// A new install's language: the system's when built in, else English.
pub fn default_language() -> String {
    static D: OnceLock<String> = OnceLock::new();
    D.get_or_init(|| pick(&system_languages())).clone()
}

/// The first system language that is English or built in (same code, or same language:
/// pt-PT gets pt-BR).
fn pick(system: &[String]) -> String {
    let codes: Vec<String> = builtin().map(|l| l.code).collect();
    for want in system {
        // "pt_BR.UTF-8" -> "pt-br"
        let want = want.split(['.', '@']).next().unwrap_or("").replace('_', "-").to_lowercase();
        let lang = want.split('-').next().unwrap_or("");
        if lang.is_empty() {
            continue;
        }
        if lang == ENGLISH {
            break;
        }
        let same_lang = |c: &&String| c.to_lowercase().split('-').next() == Some(lang);
        if let Some(c) = codes.iter().find(|c| c.to_lowercase() == want).or_else(|| codes.iter().find(same_lang)) {
            return c.clone();
        }
    }
    ENGLISH.into()
}

/// The system's UI languages, preferred first.
#[cfg(windows)]
fn system_languages() -> Vec<String> {
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let mut count = 0u32;
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    // Zero-terminated names, with an extra zero at the end.
    let ok = unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buf.as_mut_ptr(), &mut len) };
    if ok == 0 {
        return Vec::new();
    }
    buf[..(len as usize).min(buf.len())].split(|c| *c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
}

/// macOS keeps the list in user defaults (apps opened from Finder get no LANG).
#[cfg(target_os = "macos")]
fn system_languages() -> Vec<String> {
    let out = std::process::Command::new("defaults").args(["read", "-g", "AppleLanguages"]).output();
    // Printed as ( "pt-BR", "en-US" ), one per line.
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.lines().map(|l| l.trim().trim_end_matches(',').trim_matches('"').to_string()).filter(|l| !l.is_empty() && *l != "(" && *l != ")").collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn system_languages() -> Vec<String> {
    // LANGUAGE is a list ("pt_BR:en"); the others name one locale.
    let mut v: Vec<String> = std::env::var("LANGUAGE").map(|l| l.split(':').map(String::from).collect()).unwrap_or_default();
    v.extend(["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()));
    v
}

#[derive(Deserialize)]
struct LocaleFile {
    code: String,
    name: String,
    #[serde(default)]
    strings: HashMap<String, String>,
}

/// Code, name and source file.
#[derive(Clone, Debug, PartialEq)]
pub struct Language {
    pub code: String,
    pub name: String,
    pub file: Option<PathBuf>,
}

fn table() -> &'static RwLock<HashMap<String, String>> {
    static T: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    T.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Searched in order; a later folder wins for the same code.
pub fn folders() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = crate::platform::resources_dir().map(|d| d.join("locales")) {
        v.push(d);
    }
    v.push(crate::settings::app_data_dir().join("locales"));
    v
}

fn read(path: &PathBuf) -> Option<LocaleFile> {
    serde_json::from_str::<LocaleFile>(&fs::read_to_string(path).ok()?).ok()
}

/// English, the built-in languages and every readable file.
pub fn available() -> Vec<Language> {
    let mut out = vec![Language { code: ENGLISH.into(), name: "English".into(), file: None }];
    out.extend(builtin().map(|l| Language { code: l.code, name: l.name, file: None }));
    for dir in folders() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        files.sort();
        for f in files {
            if let Some(l) = read(&f) {
                if l.code.eq_ignore_ascii_case(ENGLISH) || l.code.eq_ignore_ascii_case(BASE) {
                    continue;
                }
                // A file for a listed language replaces it.
                match out.iter_mut().find(|x| x.code.eq_ignore_ascii_case(&l.code)) {
                    Some(x) => *x = Language { code: l.code, name: l.name, file: Some(f) },
                    None => out.push(Language { code: l.code, name: l.name, file: Some(f) }),
                }
            }
        }
    }
    out
}

/// Write usr\locales\en-US.json when missing or outdated.
pub fn write_base() {
    let dir = crate::settings::app_data_dir().join("locales");
    let f = dir.join(format!("{BASE}.json"));
    if fs::read_to_string(&f).is_ok_and(|cur| cur == BASE_JSON) {
        return;
    }
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(&f, BASE_JSON);
}

/// English when the code is neither built in nor a file. File texts go over built-in ones.
pub fn set(code: &str) {
    let mut strings = builtin().find(|l| l.code.eq_ignore_ascii_case(code)).map(|l| l.strings).unwrap_or_default();
    let file = available().into_iter().find(|l| l.code.eq_ignore_ascii_case(code)).and_then(|l| l.file).and_then(|f| read(&f));
    if let Some(f) = file {
        strings.extend(f.strings.into_iter().filter(|(_, v)| !v.is_empty()));
    }
    if let Ok(mut t) = table().write() {
        *t = strings;
    }
}

/// The translation, or the English text itself.
pub fn tr(english: &str) -> String {
    table().read().ok().and_then(|t| t.get(english).filter(|s| !s.is_empty()).cloned()).unwrap_or_else(|| english.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn file_format_and_fallback() {
        let f: LocaleFile = serde_json::from_str(r#"{"code":"pt-BR","name":"Português","strings":{"Start all":"Iniciar tudo"}}"#).unwrap();
        if let Ok(mut t) = table().write() {
            *t = f.strings;
        }
        assert_eq!(tr("Start all"), "Iniciar tudo");
        assert_eq!(tr("Stop all"), "Stop all");
        set(ENGLISH);
        assert_eq!(tr("Start all"), "Start all");
    }

    // ------------------------------------------------------------ the base file's keys

    /// Calls whose first string argument goes through `tr`.
    const FIRST: &[&str] = &[
        "title",
        "section",
        "muted",
        "small_muted",
        "busy_label",
        "button",
        "primary",
        "secondary",
        "danger",
        "form_label",
        "col",
        "dot_with_tip",
        "nav_row",
        "nav_row_colored",
        "group_header",
        "search",
        "tr",
        "trs",
        "mark",
        "notify",
        "notify_error",
    ];
    /// The macro whose first literal is a key.
    const TEMPLATE: &str = "trf!";
    /// Calls whose every string argument goes through `tr` (tab labels, page title and subtitle).
    const ALL: &[&str] = &["tab_bar", "page_header"];

    /// The Rust string literal whose body starts at `i`, and the index after its closing quote.
    fn string_at(b: &[char], mut i: usize) -> (String, usize) {
        let mut out = String::new();
        while i < b.len() {
            match b[i] {
                '"' => return (out, i + 1),
                '\\' if i + 1 < b.len() => {
                    i += 1;
                    match b[i] {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        '0' => out.push('\0'),
                        '\n' | '\r' => {
                            // Line continuation: the break and the next line's indent are dropped.
                            while i + 1 < b.len() && b[i + 1].is_whitespace() {
                                i += 1;
                            }
                        }
                        'u' => {
                            let end = (i..b.len()).find(|&j| b[j] == '}').unwrap_or(i);
                            let hex: String = b[(i + 2).min(end)..end].iter().collect();
                            if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                                out.push(c);
                            }
                            i = end;
                        }
                        c => out.push(c),
                    }
                }
                c => out.push(c),
            }
            i += 1;
        }
        (out, i)
    }

    /// An open bracket while scanning.
    struct Frame {
        bracket: char,
        /// An ALL call: its literals are keys.
        all: bool,
        /// A FIRST call: its first literal argument is a key.
        first: bool,
        taken: bool,
        /// format!, vec!...: nothing inside is a key on its own.
        skip: bool,
    }

    /// English keys a source file passes to `tr`, tests excluded.
    fn keys_in(src: &str, keys: &mut BTreeSet<String>) {
        let src = src.split("#[cfg(test)]").next().unwrap_or("");
        let b: Vec<char> = src.chars().collect();
        let mut stack: Vec<Frame> = Vec::new();
        let mut ident = String::new();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if c == '/' && b.get(i + 1) == Some(&'/') {
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
                ident.clear();
                continue;
            }
            if c == '/' && b.get(i + 1) == Some(&'*') {
                i += 2;
                while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                    i += 1;
                }
                i += 2;
                ident.clear();
                continue;
            }
            // Raw strings are never keys; skipped whole.
            if c == 'r' && ident.is_empty() {
                let mut j = i + 1;
                let mut hashes = 0;
                while b.get(j) == Some(&'#') {
                    hashes += 1;
                    j += 1;
                }
                if b.get(j) == Some(&'"') {
                    j += 1;
                    while j < b.len() {
                        if b[j] == '"' && (0..hashes).all(|k| b.get(j + 1 + k) == Some(&'#')) {
                            j += 1 + hashes;
                            break;
                        }
                        j += 1;
                    }
                    i = j;
                    continue;
                }
            }
            // Char literals ('"', '\'', '\n') and lifetimes ('a).
            if c == '\'' {
                ident.clear();
                if b.get(i + 1) == Some(&'\\') {
                    i = (i + 3..b.len()).find(|&j| b[j] == '\'').map_or(b.len(), |j| j + 1);
                } else if b.get(i + 2) == Some(&'\'') {
                    i += 3;
                } else {
                    i += 1;
                }
                continue;
            }
            if c == '"' {
                let (text, next) = string_at(&b, i + 1);
                i = next;
                ident.clear();
                let mut key = false;
                if let Some(top) = stack.last_mut() {
                    if top.first && !top.taken {
                        top.taken = true;
                        key = true;
                    }
                }
                if !key {
                    // Inside an ALL call (through tuples, slices and Some(..)), not in a block or macro.
                    for f in stack.iter().rev() {
                        if f.skip || f.first || f.bracket == '{' {
                            break;
                        }
                        if f.all {
                            key = true;
                            break;
                        }
                    }
                }
                if key && text.chars().any(char::is_alphabetic) {
                    keys.insert(text);
                }
                continue;
            }
            if c.is_alphanumeric() || c == '_' || c == '!' {
                ident.push(c);
                i += 1;
                continue;
            }
            if c == '(' || c == '[' || c == '{' {
                let name = ident.trim_start_matches('!').to_string();
                let is_macro = name.ends_with('!');
                // `fn name(` is a definition, not a call.
                let start = i - ident.chars().count();
                let before: String = b[start.saturating_sub(4)..start].iter().collect();
                let call = c == '(' && !is_macro && !name.is_empty() && !before.trim_end().ends_with("fn");
                stack.push(Frame {
                    bracket: c,
                    all: call && ALL.contains(&name.as_str()),
                    first: (call && FIRST.contains(&name.as_str())) || (c == '(' && name == TEMPLATE),
                    taken: false,
                    skip: is_macro && name != TEMPLATE,
                });
                ident.clear();
                i += 1;
                continue;
            }
            if c == ')' || c == ']' || c == '}' {
                let open = match c {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                while let Some(f) = stack.pop() {
                    if f.bracket == open {
                        break;
                    }
                }
                // An argument that is itself a call or macro counts as the first one.
                if let Some(top) = stack.last_mut() {
                    if top.first {
                        top.taken = true;
                    }
                }
                ident.clear();
                i += 1;
                continue;
            }
            ident.clear();
            i += 1;
        }
    }

    /// locales/en-US.json as the source makes it.
    fn base_from_source() -> String {
        let mut files = Vec::new();
        let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(d) = dirs.pop() {
            for e in fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    files.push(p);
                }
            }
        }
        files.sort();
        let mut keys = BTreeSet::new();
        for f in files {
            keys_in(&fs::read_to_string(&f).unwrap(), &mut keys);
        }
        let strings: serde_json::Map<String, serde_json::Value> = keys.into_iter().map(|k| (k.clone(), serde_json::Value::String(k))).collect();
        let doc = serde_json::json!({ "code": BASE, "name": "English (US)", "strings": strings });
        let mut out = serde_json::to_string_pretty(&doc).unwrap();
        out.push('\n');
        out
    }

    #[test]
    fn finds_keys() {
        let mut k = BTreeSet::new();
        keys_in(
            r#"fn x() { ui::button(ui, "Reload", ui::Kind::Secondary, !busy); ui::muted(format!("{n} left"));
               page_header(ui, "Overview", Some("At a glance."), |ui| { ui::primary(ui, "Add"); ui.label(x.hint("no")); });
               ui::tab_bar(ui, &mut t, &[(T::A, "Sites"), (T::B, "Plugins")]);
               let c = '"'; ui::section(ui, "Say \"hi\""); fn title(ui: &mut Ui, text: &str) {}
               ui::section(ui, &name); ui.label("not a key");
               self.notify(format!("x")); crate::i18n::tr("Click to close"); let r = r"raw ";
               self.notify(trf!("{n} left", n)); ui.label(crate::trf!("Port {port}", port = s.port));
               const T: [&str; 1] = [crate::i18n::mark("Light")]; }"#,
            &mut k,
        );
        let got: Vec<&str> = k.iter().map(|s| s.as_str()).collect();
        assert_eq!(got, ["Add", "At a glance.", "Click to close", "Light", "Overview", "Plugins", "Port {port}", "Reload", "Say \"hi\"", "Sites", "{n} left"]);
    }

    #[test]
    fn values_go_where_the_translation_puts_them() {
        assert_eq!(crate::trf!("Port {port} of {name}", port = 80, name = "nginx"), "Port 80 of nginx");
        let n = 3;
        assert_eq!(crate::trf!("{n} left", n), "3 left");
    }

    #[test]
    fn system_language_picks_a_built_in_one() {
        let sys = |v: &[&str]| pick(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(sys(&["pt-BR", "en-US"]), "pt-BR");
        assert_eq!(sys(&["pt_PT.UTF-8"]), "pt-BR");
        // English listed first wins, even with Portuguese after it.
        assert_eq!(sys(&["en-GB", "pt-BR"]), ENGLISH);
        assert_eq!(sys(&["de-DE", "pt-BR"]), "pt-BR");
        assert_eq!(sys(&["ja-JP"]), ENGLISH);
        assert_eq!(sys(&[]), ENGLISH);
    }

    /// The `{names}` in a text, sorted.
    fn slots(text: &str) -> Vec<String> {
        let mut v: Vec<String> = text
            .split('{')
            .skip(1)
            .filter_map(|p| p.split_once('}').map(|(name, _)| name.to_string()))
            .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_'))
            .collect();
        v.sort();
        v
    }

    /// A built-in translation has every base text, none empty, with the same placeholders.
    #[test]
    fn built_in_translations_are_complete() {
        let base: LocaleFile = serde_json::from_str(BASE_JSON).unwrap();
        assert_eq!(builtin().count(), BUILTIN.len(), "a built-in translation isn't valid JSON");
        for l in builtin() {
            let missing: Vec<&String> = base.strings.keys().filter(|k| l.strings.get(*k).is_none_or(|v| v.trim().is_empty())).collect();
            assert!(missing.is_empty(), "{}: {} text(s) not translated, e.g. {:?}", l.code, missing.len(), &missing[..missing.len().min(5)]);
            let extra: Vec<&String> = l.strings.keys().filter(|k| !base.strings.contains_key(*k)).collect();
            assert!(extra.is_empty(), "{}: {} text(s) the app no longer has, e.g. {:?}", l.code, extra.len(), &extra[..extra.len().min(5)]);
            for (k, v) in &l.strings {
                assert_eq!(slots(k), slots(v), "{}: the values in {k:?} and in its translation differ", l.code);
            }
        }
    }

    #[test]
    fn base_locale_is_current() {
        let want = base_from_source();
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("locales").join(format!("{BASE}.json"));
        if std::env::var_os("LOCALWI_UPDATE_LOCALE").is_some() {
            fs::write(&file, &want).unwrap();
            return;
        }
        let have = fs::read_to_string(&file).unwrap_or_default().replace("\r\n", "\n");
        assert!(have == want, "locales/{BASE}.json is out of date: run LOCALWI_UPDATE_LOCALE=1 cargo test base_locale");
        let f: LocaleFile = serde_json::from_str(BASE_JSON).unwrap();
        assert_eq!(f.code, BASE);
        assert!(f.strings.iter().all(|(k, v)| k == v));
    }
}
