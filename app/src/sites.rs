//! Projects and their Nginx config. A NodeProxy project is a command Localwi runs, with Nginx in front.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::services::{self, ServiceKind};
use crate::settings::{app_data_dir, Settings};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SiteKind {
    Static,
    Php,
    WordPress,
    Laravel,
    NodeProxy,
    /// A Docker container's published port, given the project's address.
    Docker,
    /// The project's address forwarded to another host and port (a VM, another machine).
    Proxy,
}

/// What the project form's Type offers. WordPress and Laravel are templates of a PHP project.
pub const TYPE_CHOICES: [SiteKind; 5] = [SiteKind::Static, SiteKind::Php, SiteKind::NodeProxy, SiteKind::Docker, SiteKind::Proxy];

/// (template name, resulting type) for a project type.
pub fn templates_for(base: SiteKind) -> Vec<(&'static str, SiteKind)> {
    match base {
        SiteKind::Static => vec![("default", SiteKind::Static), ("Directory listing", SiteKind::Static)],
        SiteKind::NodeProxy | SiteKind::Docker | SiteKind::Proxy => Vec::new(),
        _ => vec![
            ("PHP front controller", SiteKind::Php),
            ("WordPress", SiteKind::WordPress),
            ("Laravel", SiteKind::Laravel),
            ("Symfony", SiteKind::Php),
            ("CodeIgniter", SiteKind::Php),
            ("Yii2", SiteKind::Php),
            ("Drupal", SiteKind::Php),
            ("Directory listing", SiteKind::Php),
        ],
    }
}

/// WordPress and Laravel by type, else the template whose rules match, else "Custom".
pub fn template_name(kind: SiteKind, rewrite: &str) -> &'static str {
    match kind {
        SiteKind::WordPress => "WordPress",
        SiteKind::Laravel => "Laravel",
        _ => templates_for(kind.base()).into_iter().map(|(n, _)| n).find(|n| rewrite_template(n).trim() == rewrite.trim()).unwrap_or("Custom"),
    }
}

impl SiteKind {
    pub fn base(self) -> SiteKind {
        match self {
            SiteKind::WordPress | SiteKind::Laravel => SiteKind::Php,
            k => k,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SiteKind::Static => crate::i18n::trs("Static (HTML)"),
            SiteKind::Php => "PHP",
            SiteKind::WordPress => "WordPress",
            SiteKind::Laravel => "Laravel",
            SiteKind::NodeProxy => crate::i18n::trs("Node / NPM project (proxy)"),
            SiteKind::Docker => crate::i18n::trs("Docker container (proxy)"),
            SiteKind::Proxy => crate::i18n::trs("Proxy (to an IP and port)"),
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            SiteKind::Static => crate::i18n::trs("Static"),
            SiteKind::Php => "PHP",
            SiteKind::WordPress => "WordPress",
            SiteKind::Laravel => "Laravel",
            SiteKind::NodeProxy => crate::i18n::trs("Node"),
            SiteKind::Docker => crate::i18n::trs("Docker"),
            SiteKind::Proxy => crate::i18n::trs("Proxy"),
        }
    }
    /// Nginx proxies the whole address to a port instead of serving a folder.
    pub fn is_proxy(self) -> bool {
        matches!(self, SiteKind::NodeProxy | SiteKind::Docker | SiteKind::Proxy)
    }
    pub fn uses_php(self) -> bool {
        matches!(self, SiteKind::Php | SiteKind::WordPress | SiteKind::Laravel)
    }
    /// The rewrite template a new site of this type starts with.
    pub fn default_rewrite(self) -> &'static str {
        match self {
            SiteKind::Static => "default",
            SiteKind::Php => "PHP front controller",
            SiteKind::WordPress => "WordPress",
            SiteKind::Laravel => "Laravel",
            SiteKind::NodeProxy | SiteKind::Docker | SiteKind::Proxy => "default",
        }
    }
}

/// Rewrite rules offered in the project form.
pub const REWRITE_TEMPLATES: [(&str, &str); 9] = [
    ("default", "location / {\n    try_files $uri $uri/ =404;\n}"),
    ("PHP front controller", "location / {\n    try_files $uri $uri/ /index.php$is_args$args;\n}"),
    ("Laravel", "location / {\n    try_files $uri $uri/ /index.php?$query_string;\n}"),
    ("WordPress", "location / {\n    try_files $uri $uri/ /index.php?$args;\n}\n\nrewrite /wp-admin$ $scheme://$host$uri/ permanent;"),
    ("Symfony", "location / {\n    try_files $uri /index.php$is_args$args;\n}"),
    ("CodeIgniter", "location / {\n    try_files $uri $uri/ /index.php;\n}"),
    ("Yii2", "location / {\n    try_files $uri $uri/ /index.php$is_args$args;\n}"),
    ("Drupal", "location / {\n    try_files $uri /index.php?$query_string;\n}"),
    ("Directory listing", "location / {\n    try_files $uri $uri/ =404;\n    autoindex on;\n}"),
];

pub fn rewrite_template(name: &str) -> &'static str {
    REWRITE_TEMPLATES.iter().find(|(n, _)| *n == name).map(|(_, t)| *t).unwrap_or(REWRITE_TEMPLATES[0].1)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProxyRule {
    /// Path on the site, e.g. /api
    pub path: String,
    /// Where to send it, e.g. http://127.0.0.1:8080
    pub url: String,
}

/// A site in a project subfolder, served under the project's address (c:\www\alice\blog at
/// alice.test/blog). Modules see it as "alice/blog".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubApp {
    /// Relative to the project folder ("blog", "sites/tech").
    pub folder: String,
    /// URL path ("/blog"); empty means "/" + folder.
    #[serde(default)]
    pub path: String,
    pub kind: SiteKind,
}

pub const SUBAPP_KINDS: [SiteKind; 3] = [SiteKind::WordPress, SiteKind::Php, SiteKind::Static];

impl SubApp {
    /// Forward slashes, no slash at either end.
    pub fn folder_clean(&self) -> String {
        self.folder.trim().replace('\\', "/").trim_matches('/').to_string()
    }

    /// "/blog": a leading slash, none at the end.
    pub fn url_path(&self) -> String {
        let p = if self.path.trim().is_empty() { self.folder_clean() } else { self.path.trim().replace('\\', "/") };
        format!("/{}", p.trim_matches('/'))
    }

    pub fn dir(&self, project_root: &str) -> PathBuf {
        let mut d = PathBuf::from(project_root);
        for part in self.folder_clean().split('/').filter(|p| !p.is_empty()) {
            d.push(part);
        }
        d
    }
}

/// Subfolders of `root` holding WordPress (wp-includes/version.php) or PHP (index.php), sorted.
pub fn detect_subapps(root: &Path) -> Vec<SubApp> {
    let mut out = Vec::new();
    let mut pending = vec![(root.to_owned(), 0)];
    while let Some((dir, depth)) = pending.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if !entry.metadata().is_ok_and(|m| m.file_attributes() & 0x400 == 0) {
                    continue;
                }
            }
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.starts_with('.')
                || matches!(name.as_str(), "wp-admin" | "wp-content" | "wp-includes" | "node_modules" | "vendor" | "target" | "dist" | "build")
            {
                continue;
            }
            if depth < 3 {
                pending.push((p.clone(), depth + 1));
            }
            let kind = if p.join("wp-includes").join("version.php").is_file() {
                SiteKind::WordPress
            } else if p.join("index.php").is_file() {
                SiteKind::Php
            } else {
                continue;
            };
            if let Ok(relative) = p.strip_prefix(root) {
                out.push(SubApp { folder: relative.to_string_lossy().replace('\\', "/"), path: String::new(), kind });
            }
        }
    }
    out.sort_by_key(|a| a.folder.to_lowercase());
    out
}

/// A process started and stopped with the project (queue worker, watcher...).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProcEntry {
    pub name: String,
    pub command: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CronTask {
    pub schedule: String,
    pub command: String,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SslMode {
    /// Use the Nginx service's SSL switch.
    #[default]
    FollowNginx,
    On,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnvMode {
    #[default]
    None,
    Lines,
    File,
}

/// Only Nginx for now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WebService {
    #[default]
    Nginx,
}

pub const WEBSERVICES: [WebService; 1] = [WebService::Nginx];

impl WebService {
    pub fn label(self) -> &'static str {
        match self {
            WebService::Nginx => "Nginx",
        }
    }
    pub fn kind(self) -> ServiceKind {
        match self {
            WebService::Nginx => ServiceKind::Nginx,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Site {
    pub name: String,
    /// May be empty for a Node project with no address.
    pub host: String,
    /// Laravel: the project folder (public/ is served). Node: the folder with package.json.
    pub root: String,
    pub kind: SiteKind,
    pub enabled: bool,
    /// When set, replaces the whole generated server block.
    #[serde(default)]
    pub custom_conf: Option<String>,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub app_port: u16,
    #[serde(default)]
    pub auto_start: bool,
    /// Separated by spaces or commas.
    #[serde(default)]
    pub aliases: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub ssl: SslMode,
    /// Empty: the install's etc\ssl certificate.
    #[serde(default)]
    pub cert: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub custom_ports: bool,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub ssl_port: u16,
    /// None: the type's default template.
    #[serde(default)]
    pub rewrite: Option<String>,
    #[serde(default)]
    pub proxies: Vec<ProxyRule>,
    #[serde(default)]
    pub env_mode: EnvMode,
    #[serde(default)]
    pub env_lines: String,
    #[serde(default)]
    pub env_file: String,
    #[serde(default)]
    pub use_procfile: bool,
    /// SHA-256 of the Procfile the person allowed. If it changes (git pull, another account),
    /// its commands wait for a new OK.
    #[serde(default)]
    pub procfile_sha: String,
    #[serde(default)]
    pub processes: Vec<ProcEntry>,
    #[serde(default)]
    pub cron: Vec<CronTask>,
    #[serde(default)]
    pub webservice: WebService,
    /// run_list keys ("main", "procfile-<name>", "proc<i>") that Start all skips.
    #[serde(default)]
    pub manual: Vec<String>,
    /// Docker: app_port is the published port.
    #[serde(default)]
    pub docker: crate::docker::DockerCfg,
    #[serde(default)]
    pub https_redirect: bool,
    /// PHP version folder (bin\php\<folder>); empty: the active one.
    #[serde(default)]
    pub php_version: String,
    /// Proxy target: "192.168.0.20:8080", optionally with http(s)://.
    #[serde(default)]
    pub proxy_target: String,
    /// Send the target's own address as Host instead of the project's.
    #[serde(default)]
    pub proxy_target_host: bool,
    /// Group shown in the projects column; empty: none.
    #[serde(default)]
    pub group: String,
    /// Modules (ModuleKind::key) that skip this project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skip_modules: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subapps: Vec<SubApp>,
    /// Not saved: set by module_sites() for a subfolder site ("/blog").
    #[serde(skip)]
    pub url_path: String,
}

impl Site {
    pub fn new_default(settings: &Settings) -> Site {
        Site {
            name: String::new(),
            host: String::new(),
            root: settings.document_root.display().to_string(),
            kind: SiteKind::Php,
            enabled: true,
            custom_conf: None,
            command: "npm run start".into(),
            app_port: 3000,
            auto_start: false,
            aliases: String::new(),
            comment: String::new(),
            ssl: SslMode::FollowNginx,
            cert: String::new(),
            key: String::new(),
            custom_ports: false,
            port: 80,
            ssl_port: 443,
            rewrite: None,
            proxies: Vec::new(),
            env_mode: EnvMode::None,
            env_lines: String::new(),
            env_file: String::new(),
            use_procfile: false,
            procfile_sha: String::new(),
            processes: Vec::new(),
            cron: Vec::new(),
            webservice: WebService::Nginx,
            manual: Vec::new(),
            docker: Default::default(),
            https_redirect: false,
            php_version: String::new(),
            proxy_target: String::new(),
            proxy_target_host: false,
            group: String::new(),
            skip_modules: Vec::new(),
            subapps: Vec::new(),
            url_path: String::new(),
        }
    }

    /// Serves its folder as is (not Laravel's public/, not a proxy).
    pub fn can_have_subapps(&self) -> bool {
        matches!(self.kind, SiteKind::Static | SiteKind::Php | SiteKind::WordPress)
    }

    pub fn active_subapps(&self) -> &[SubApp] {
        if self.can_have_subapps() {
            &self.subapps
        } else {
            &[]
        }
    }

    pub fn in_module(&self, m: crate::modules::ModuleKind) -> bool {
        !self.skip_modules.iter().any(|k| k == m.key())
    }

    pub fn set_in_module(&mut self, m: crate::modules::ModuleKind, on: bool) {
        self.skip_modules.retain(|k| k != m.key());
        if !on {
            self.skip_modules.push(m.key().to_string());
        }
    }

    /// What runs while the project is started: Node command, Procfile entries (if on), extra
    /// processes. (key, label, command)
    pub fn procfile_text(&self) -> Option<String> {
        // Unreadable counts as none, so an OK never covers text that wasn't read.
        crate::procfile::project_procfile(Path::new(&self.root)).and_then(|p| fs::read_to_string(p).ok())
    }

    pub fn procfile_allowed(&self) -> bool {
        self.procfile_text().is_some_and(|t| crate::settings::text_sha256(&t) == self.procfile_sha)
    }

    /// Allow the Procfile text that was shown (None: allow nothing).
    pub fn allow_procfile_text(&mut self, shown: Option<&str>) {
        self.procfile_sha = shown.map(crate::settings::text_sha256).unwrap_or_default();
    }

    pub fn run_list(&self) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        if self.kind == SiteKind::NodeProxy && !self.command.trim().is_empty() {
            out.push(("main".to_string(), "app".to_string(), self.command.clone()));
        }
        if self.kind == SiteKind::Docker && self.docker.compose {
            if let Some(cmd) = crate::docker::compose_up_command(Path::new(&self.root), &self.docker) {
                out.push(("main".to_string(), "docker compose".to_string(), cmd));
            }
        }
        // Read once: the text checked against the OK is the text that runs.
        let text = if self.use_procfile { self.procfile_text() } else { None };
        if let Some(text) = text.filter(|t| !self.procfile_sha.is_empty() && crate::settings::text_sha256(t) == self.procfile_sha) {
            for e in crate::procfile::parse_project(&text) {
                out.push((format!("procfile-{}", e.name), e.name, e.command));
            }
        }
        for (i, p) in self.processes.iter().enumerate() {
            if !p.command.trim().is_empty() {
                let label = if p.name.trim().is_empty() { format!("process {}", i + 1) } else { p.name.trim().to_string() };
                out.push((format!("proc{i}"), label, p.command.clone()));
            }
        }
        out
    }

    pub fn starts_with_all(&self, key: &str) -> bool {
        !self.manual.iter().any(|k| k == key)
    }

    pub fn set_starts_with_all(&mut self, key: &str, on: bool) {
        self.manual.retain(|k| k != key);
        if !on {
            self.manual.push(key.to_string());
        }
    }

    /// Later processes keep their "by hand" mark (their proc<n> keys shift down).
    pub fn remove_process(&mut self, i: usize) {
        if i >= self.processes.len() {
            return;
        }
        self.processes.remove(i);
        let mut out = Vec::new();
        for k in self.manual.drain(..) {
            match k.strip_prefix("proc").and_then(|n| n.parse::<usize>().ok()) {
                Some(n) if n == i => {}
                Some(n) if n > i => out.push(format!("proc{}", n - 1)),
                _ => out.push(k),
            }
        }
        self.manual = out;
    }

    pub fn runnable(&self) -> bool {
        !self.run_list().is_empty()
    }

    pub fn has_address(&self) -> bool {
        !self.host.trim().is_empty()
    }

    /// A name without a dot is a subdomain of the address: "tenant1" -> "tenant1.myapp.test".
    pub fn alias_list(&self) -> Vec<String> {
        let host = self.host.trim().to_lowercase();
        let mut out: Vec<String> = Vec::new();
        for a in self.aliases.split(|c: char| c == ',' || c.is_whitespace()).map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()) {
            let a = if !a.contains('.') && !a.contains('*') && a != "localhost" && !host.is_empty() { format!("{a}.{host}") } else { a };
            if !out.contains(&a) {
                out.push(a);
            }
        }
        out
    }

    pub fn http_port(&self, settings: &Settings) -> u16 {
        if self.custom_ports {
            self.port
        } else {
            settings.services[&ServiceKind::Nginx].port
        }
    }

    pub fn https_port(&self, settings: &Settings) -> u16 {
        if self.custom_ports {
            self.ssl_port
        } else {
            settings.services[&ServiceKind::Nginx].ssl_port
        }
    }

    /// When SSL is on and the files exist.
    pub fn ssl_files(&self, settings: &Settings) -> Option<(String, String)> {
        if !self.ssl_on(settings) {
            return None;
        }
        let (crt, key) = if self.has_own_cert() {
            (PathBuf::from(self.cert.trim()), PathBuf::from(self.key.trim()))
        } else if settings.auto_ssl {
            let (c, k) = crate::certs::project_files(&self.name);
            if c.is_file() && k.is_file() {
                (c, k)
            } else {
                default_cert(settings)
            }
        } else {
            default_cert(settings)
        };
        (crt.is_file() && key.is_file()).then(|| (fwd(&crt.display().to_string()), fwd(&key.display().to_string())))
    }

    pub fn has_own_cert(&self) -> bool {
        !self.cert.trim().is_empty() && !self.key.trim().is_empty()
    }

    /// The address and aliases, each with its one-level wildcard (Nginx answers *.address too).
    pub fn cert_names(&self) -> Vec<String> {
        let host = self.host.trim().to_lowercase();
        let mut v = Vec::new();
        let mut add = |n: String| {
            if !n.is_empty() && !v.contains(&n) {
                v.push(n);
            }
        };
        if !host.is_empty() {
            add(host.clone());
            add(format!("*.{host}"));
        }
        for a in self.alias_list() {
            let wild = (!a.contains('*') && a != "localhost").then(|| format!("*.{a}"));
            add(a);
            if let Some(w) = wild {
                add(w);
            }
        }
        v
    }

    pub fn ssl_on(&self, settings: &Settings) -> bool {
        match self.ssl {
            SslMode::On => true,
            SslMode::Off => false,
            SslMode::FollowNginx => settings.services[&self.webservice.kind()].ssl_enabled,
        }
    }

    /// Asked for, and SSL is on with its files.
    pub fn redirects_to_https(&self, settings: &Settings) -> bool {
        self.https_redirect && self.ssl_files(settings).is_some()
    }

    pub fn url(&self, settings: &Settings) -> String {
        let base = if self.redirects_to_https(settings) {
            let port = self.https_port(settings);
            if port == 443 {
                format!("https://{}", self.host)
            } else {
                format!("https://{}:{port}", self.host)
            }
        } else {
            let port = self.http_port(settings);
            if port == 80 {
                format!("http://{}", self.host)
            } else {
                format!("http://{}:{port}", self.host)
            }
        };
        if self.url_path.is_empty() {
            base
        } else {
            format!("{base}{}/", self.url_path)
        }
    }

    pub fn rewrite_text(&self) -> String {
        match &self.rewrite {
            Some(r) => r.clone(),
            None => rewrite_template(self.kind.default_rewrite()).to_string(),
        }
    }

    /// The person's own config, or the template.
    pub fn conf(&self, settings: &Settings) -> String {
        match &self.custom_conf {
            Some(c) if !c.trim().is_empty() => c.clone(),
            _ => template(self, settings),
        }
    }

    pub fn env_vars(&self) -> Vec<(String, String)> {
        let text = match self.env_mode {
            EnvMode::None => return Vec::new(),
            EnvMode::Lines => self.env_lines.clone(),
            EnvMode::File => fs::read_to_string(self.env_file.trim()).unwrap_or_default(),
        };
        parse_env(&text)
    }

    /// The proxy target as an http(s) URL with host and port, if valid.
    pub fn proxy_url(&self) -> Option<String> {
        parse_proxy_target(&self.proxy_target)
    }

    pub fn validate(&self, others: &[Site], editing: Option<usize>) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err(crate::i18n::tr("Please give it a name."));
        }
        if !services::name_is_valid(&self.name) {
            return Err(crate::i18n::tr("Name: use only letters, numbers, - . and _"));
        }
        let needs_host = self.kind != SiteKind::NodeProxy;
        if (needs_host || self.has_address()) && !services::name_is_valid(self.host.trim()) {
            return Err(crate::i18n::tr("Wrong format! Not a valid hostname!"));
        }
        for a in self.alias_list() {
            if !services::name_is_valid(&a.replace("*.", "")) {
                return Err(crate::trf!("Alias \"{a}\" is not a valid hostname.", a));
            }
        }
        for (i, o) in others.iter().enumerate() {
            if Some(i) == editing {
                continue;
            }
            if o.name.eq_ignore_ascii_case(&self.name) {
                return Err(crate::trf!("\"{name}\" already exists.", name = self.name));
            }
            if self.has_address() && o.host.eq_ignore_ascii_case(self.host.trim()) {
                return Err(crate::trf!("The address {host} is already used by \"{name}\".", host = self.host, name = o.name));
            }
            let theirs: Vec<String> = std::iter::once(o.host.trim().to_lowercase()).chain(o.alias_list()).collect();
            for a in self.alias_list() {
                if theirs.contains(&a) {
                    return Err(crate::trf!("The address {host} is already used by \"{name}\".", host = a, name = o.name));
                }
            }
            if self.has_address() && o.alias_list().contains(&self.host.trim().to_lowercase()) {
                return Err(crate::trf!("The address {host} is already used by \"{name}\".", host = self.host, name = o.name));
            }
        }
        if self.kind != SiteKind::Proxy && !Path::new(&self.root).is_dir() {
            return Err(crate::trf!("Folder not found: {folder}", folder = self.root));
        }
        let mut paths: Vec<String> = Vec::new();
        for a in self.active_subapps() {
            let f = a.folder_clean();
            if f.is_empty() || f.split('/').any(|p| p == ".." || p == "." || p.contains(':')) {
                return Err(crate::trf!("Subfolder \"{folder}\": give a folder inside the project's folder, e.g. blog.", folder = a.folder));
            }
            if !a.dir(&self.root).is_dir() {
                return Err(crate::trf!("Subfolder not found: {folder}", folder = a.dir(&self.root).display()));
            }
            let p = a.url_path();
            if p == "/" || !p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.')) || p.contains("//") {
                return Err(crate::trf!("Subfolder address \"{p}\": use letters, numbers, - _ . and /, e.g. /blog.", p));
            }
            if paths.iter().any(|q| q.eq_ignore_ascii_case(&p)) {
                return Err(crate::trf!("Two subfolders answer on {p}.", p));
            }
            paths.push(p);
        }
        if self.kind == SiteKind::Proxy && self.proxy_url().is_none() {
            return Err(crate::i18n::tr("Proxy target: an IP or host and a port, e.g. 192.168.0.20:8080 (http:// or https:// optional)."));
        }
        if self.custom_ports && (!services::port_is_valid(self.port as u32) || !services::port_is_valid(self.ssl_port as u32)) {
            return Err(crate::i18n::tr("The value is invalid. Port range is from 2 - 65535!"));
        }
        if matches!(self.ssl, SslMode::On) && (self.cert.trim().is_empty() != self.key.trim().is_empty()) {
            return Err(crate::i18n::tr("Give both the certificate and the key file (or neither, to use the default)."));
        }
        for p in &self.proxies {
            if !p.path.starts_with('/') {
                return Err(crate::trf!("Proxy path \"{path}\" must start with /", path = p.path));
            }
            if !(p.url.starts_with("http://") || p.url.starts_with("https://")) {
                return Err(crate::trf!("Proxy target \"{url}\" must start with http:// or https://", url = p.url));
            }
        }
        if self.kind == SiteKind::NodeProxy {
            if self.command.trim().is_empty() {
                return Err(crate::i18n::tr("Give the command that starts the project (e.g. npm run start)."));
            }
            if !services::port_is_valid(self.app_port as u32) {
                return Err(crate::trf!("The value: {value} is invalid. Port range is from 2 - 65535!", value = self.app_port));
            }
            if self.env_mode == EnvMode::File && !Path::new(self.env_file.trim()).is_file() {
                return Err(crate::trf!("Environment file not found: {file}", file = self.env_file));
            }
        }
        if self.kind == SiteKind::Docker {
            if !services::port_is_valid(self.app_port as u32) {
                return Err(crate::trf!("The value: {value} is invalid. Port range is from 2 - 65535!", value = self.app_port));
            }
            if self.docker.compose && crate::docker::compose_file(Path::new(&self.root), &self.docker).is_none() {
                return Err(crate::i18n::tr("No compose file in the project folder (compose.yaml or docker-compose.yml)."));
            }
        }
        Ok(())
    }
}

pub fn parse_env(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let l = l.strip_prefix("export ").unwrap_or(l);
            let (k, v) = l.split_once('=')?;
            let v = v.trim();
            let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\''))).unwrap_or(v);
            Some((k.trim().to_string(), v.to_string()))
        })
        .collect()
}

fn fwd(p: &str) -> String {
    p.replace('\\', "/")
}

pub fn default_cert(settings: &Settings) -> (PathBuf, PathBuf) {
    let d = settings.root.join("etc").join("ssl");
    (d.join("localwi.crt"), d.join("localwi.key"))
}

/// Nginx listens only on the loopback address. On macOS a non-root program can bind ports
/// below 1024 only on all addresses, so there Nginx listens on all and LOCAL_ONLY rejects
/// remote requests.
const LISTEN_ADDR: &str = if cfg!(windows) { "127.0.0.1" } else { "*" };

const LOCAL_ONLY: &str = if cfg!(windows) {
    ""
} else {
    "
    # Only this computer (Nginx listens on every address on macOS).
    allow 127.0.0.1;
    allow ::1;
    deny all;
"
};

fn service_ssl_on(settings: &Settings) -> bool {
    let (crt, key) = default_cert(settings);
    settings.services[&ServiceKind::Nginx].ssl_enabled && crt.is_file() && key.is_file()
}

/// Follows the Nginx service.
fn service_listen_lines(settings: &Settings) -> String {
    let sv = &settings.services[&ServiceKind::Nginx];
    let mut s = format!("    listen {LISTEN_ADDR}:{};\n", sv.port);
    let (crt, key) = default_cert(settings);
    if service_ssl_on(settings) {
        s += &format!(
            "    listen {LISTEN_ADDR}:{} ssl;\n    ssl_certificate \"{}\";\n    ssl_certificate_key \"{}\";\n",
            sv.ssl_port,
            fwd(&crt.display().to_string()),
            fwd(&key.display().to_string())
        );
    }
    s
}

/// `upstream`: php_upstream (the active PHP version), or the `$pass_` variable of the Xdebug map. `error_log`: the project's PHP log, set
/// through PHP_VALUE.
fn php_location(upstream: &str, error_log: Option<&str>) -> String {
    // An idle FastCGI connection would hold a php-cgi worker for one Nginx worker.
    let err = match error_log {
        Some(p) => format!("        fastcgi_param PHP_VALUE \"error_log={p}\";\n"),
        None => String::new(),
    };
    format!(
        "    location ~ \\.php$ {{
        try_files $uri =404;
        fastcgi_split_path_info ^(.+\\.php)(/.+)$;
        fastcgi_pass {upstream};
        fastcgi_keep_conn off;
        fastcgi_index index.php;
        include fastcgi_params;
        fastcgi_param SCRIPT_FILENAME $document_root$fastcgi_script_name;
        fastcgi_param PATH_INFO $fastcgi_path_info;
{err}    }}
"
    )
}

const COMMON_TAIL: &str = "    charset utf-8;
    client_max_body_size 256M;

    location = /favicon.ico { access_log off; log_not_found off; }
    location = /robots.txt  { access_log off; log_not_found off; }
    location ~ /\\.(?!well-known).* { deny all; }
";

fn proxy_block(path: &str, url: &str) -> String {
    proxy_block_host(path, url, "$host")
}

/// `host` is the Host header the upstream gets.
fn proxy_block_host(path: &str, url: &str, host: &str) -> String {
    format!(
        "    location ^~ {path} {{
        proxy_pass {url};
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection \"upgrade\";
        proxy_set_header Host {host};
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header X-Forwarded-Host $host;
        proxy_set_header X-Forwarded-Port $server_port;
        proxy_connect_timeout 60s;
        proxy_send_timeout 600s;
        proxy_read_timeout 600s;
    }}\n\n"
    )
}

/// With Xdebug requests on: a trigger (cookie or query XDEBUG_SESSION, XDEBUG_SESSION_START,
/// XDEBUG_TRIGGER) sends a request to the version's Xdebug php-cgi; others keep the usual pool.
pub fn xdebug_maps(settings: &Settings, sites: &[Site]) -> String {
    let mut pools: Vec<(String, u16)> = Vec::new();
    if let Some(p) = services::xdebug_port(settings, None) {
        pools.push(("php_upstream".into(), p));
    }
    for f in services::php_extra_versions(settings, sites) {
        if settings.php_ports.contains_key(&f) {
            if let Some(p) = services::xdebug_port(settings, Some(&f)) {
                pools.push((services::php_upstream_name(&f), p));
            }
        }
    }
    if pools.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "    # Xdebug: requests with a trigger go to the php-cgi that has Xdebug loaded.
    map \"$cookie_XDEBUG_SESSION$cookie_XDEBUG_TRIGGER$arg_XDEBUG_SESSION$arg_XDEBUG_SESSION_START$arg_XDEBUG_TRIGGER\" $localwi_xdebug {
        \"\"      0;
        default 1;
    }
",
    );
    for (up, port) in pools {
        s += &format!(
            "    upstream {up}_xdebug {{\n        server 127.0.0.1:{port};\n    }}\n    map $localwi_xdebug $pass_{up} {{\n        1       {up}_xdebug;\n        default {up};\n    }}\n"
        );
    }
    s
}

/// Case-insensitive; the first spelling wins. Sorted.
pub fn folders(sites: &[Site]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in sites {
        let g = s.group.trim();
        if !g.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(g)) {
            out.push(g.to_string());
        }
    }
    out.sort_by_key(|g| g.to_lowercase());
    out
}

/// "192.168.0.20:8080", "http://host:3000", "https://10.0.0.5:8443/" -> the proxy URL.
/// None unless http(s), a safe host or IP, and a valid port.
pub fn parse_proxy_target(t: &str) -> Option<String> {
    let t = t.trim().trim_end_matches('/');
    let (scheme, rest) = match t.split_once("://") {
        Some((s, r)) if s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https") => (s.to_ascii_lowercase(), r),
        Some(_) => return None,
        None => ("http".to_string(), t),
    };
    let (host, port) = rest.rsplit_once(':')?;
    let port: u32 = port.parse().ok()?;
    let host_ok = !host.is_empty() && host.len() <= 253 && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    (host_ok && services::port_is_valid(port)).then(|| format!("{scheme}://{host}:{port}"))
}

/// Subfolder sites reuse the project's root and PHP location; each adds its front controller.
fn subapp_locations(subs: &[SubApp]) -> String {
    let mut s = String::new();
    for a in subs {
        let p = a.url_path();
        s += &format!("    # {} in the subfolder {}\n", a.kind.short(), a.folder_clean());
        s += &format!("    location = {p} {{ return 301 {p}/$is_args$args; }}\n");
        let fallback = match a.kind {
            SiteKind::WordPress => format!("{p}/index.php?$args"),
            SiteKind::Php => format!("{p}/index.php$is_args$args"),
            _ => "=404".to_string(),
        };
        s += &format!("    location {p}/ {{\n        try_files $uri $uri/ {fallback};\n    }}\n\n");
    }
    s
}

/// Every project followed by its subfolder sites ("alice/blog", url_path "/blog"). A subfolder
/// site skips the modules its project skips.
pub fn module_sites(sites: &[Site]) -> Vec<Site> {
    let mut out = Vec::new();
    for s in sites {
        out.push(s.clone());
        for a in s.active_subapps() {
            let mut c = s.clone();
            c.name = format!("{}{}", s.name, a.url_path());
            c.root = a.dir(&s.root).display().to_string();
            c.kind = a.kind;
            c.url_path = a.url_path();
            c.subapps = Vec::new();
            c.rewrite = None;
            c.custom_conf = None;
            c.processes = Vec::new();
            c.cron = Vec::new();
            c.use_procfile = false;
            out.push(c);
        }
    }
    out
}

pub fn template(site: &Site, settings: &Settings) -> String {
    let host = site.host.trim().to_lowercase();
    let mut s = format!("# {} - {}\n", site.name, site.kind.label());
    if !site.comment.trim().is_empty() {
        for l in site.comment.lines() {
            s += &format!("# {l}\n");
        }
    }
    s += "server {\n";
    s += &format!("    listen {LISTEN_ADDR}:{};\n", site.http_port(settings));
    if let Some((crt, key)) = site.ssl_files(settings) {
        s += &format!(
            "    listen {LISTEN_ADDR}:{} ssl;\n    ssl_certificate \"{crt}\";\n    ssl_certificate_key \"{key}\";\n    ssl_session_timeout 10m;\n",
            site.https_port(settings)
        );
    }
    let mut names = vec![host.clone(), format!("*.{host}")];
    names.extend(site.alias_list());
    s += &format!("    server_name {};\n", names.join(" "));
    // Shown in the project's Logs window (prefix\logs\sites).
    s += &format!("    access_log logs/sites/{host}-access.log localwi;\n    error_log logs/sites/{host}-error.log warn;\n");
    if site.redirects_to_https(settings) {
        let port = site.https_port(settings);
        let port = if port == 443 { String::new() } else { format!(":{port}") };
        // Tunnel traffic (Cf-Connecting-IP) is already https for the visitor: no redirect.
        s += "\n    # Redirect HTTP to HTTPS\n    set $localwi_redirect $scheme;\n";
        s += "    if ($http_cf_connecting_ip) { set $localwi_redirect https; }\n";
        s += &format!("    if ($localwi_redirect = http) {{ return 301 https://$host{port}$request_uri; }}\n");
    }
    match site.kind {
        SiteKind::NodeProxy => {
            s += "\n";
            for p in &site.proxies {
                s += &proxy_block(&p.path, &p.url);
            }
            s += &proxy_block("/", &format!("http://127.0.0.1:{}", site.app_port));
        }
        SiteKind::Proxy => {
            s += "\n";
            for p in &site.proxies {
                s += &proxy_block(&p.path, &p.url);
            }
            let url = site.proxy_url().unwrap_or_else(|| "http://127.0.0.1:1".into());
            let target = url.split_once("://").map_or(url.as_str(), |(_, r)| r).to_string();
            let host = if site.proxy_target_host { target.as_str() } else { "$host" };
            if url.starts_with("https://") {
                // SNI for an https target.
                s += "    proxy_ssl_server_name on;\n";
            }
            s += &proxy_block_host("/", &url, host);
        }
        SiteKind::Docker => {
            s += "
";
            for p in &site.proxies {
                s += &proxy_block(&p.path, &p.url);
            }
            let host = if site.docker.host_localhost { "localhost" } else { "$host" };
            s += &proxy_block_host("/", &format!("http://127.0.0.1:{}", site.app_port), host);
        }
        _ => {
            let root = if site.kind == SiteKind::Laravel { fwd(&Path::new(&site.root).join("public").display().to_string()) } else { fwd(&site.root) };
            let subs = site.active_subapps();
            let php = site.kind.uses_php() || subs.iter().any(|a| a.kind.uses_php());
            let index = if php { "index.php index.html index.htm" } else { "index.html index.htm" };
            s += &format!("    root \"{root}\";\n    index {index};\n\n");
            s += "    # Rewrite rules\n";
            for l in site.rewrite_text().lines() {
                if l.trim().is_empty() {
                    s += "\n";
                } else {
                    s += &format!("    {l}\n");
                }
            }
            s += "\n";
            s += &subapp_locations(subs);
            for p in &site.proxies {
                s += &proxy_block(&p.path, &p.url);
            }
            if site.kind == SiteKind::Laravel {
                s += "    error_page 404 /index.php;\n\n";
            }
            if php {
                let php_log = fwd(&php_log(site).display().to_string());
                s += &php_location(&services::site_php_pass(settings, site), Some(&php_log));
            }
            s += "    location ~* \\.(css|gif|ico|jpe?g|js|png|svg|webp|woff2?)$ {\n        expires 7d;\n        access_log off;\n    }\n\n";
        }
    }
    s += "\n";
    s += COMMON_TAIL;
    s += "}\n";
    s
}

// ---------------------------------------------------------------- storage

fn sites_file() -> PathBuf {
    app_data_dir().join("sites.json")
}

/// Folders inside Localwi's home are stored relative to it (see settings::to_home).
pub fn load() -> Vec<Site> {
    let mut list: Vec<Site> = fs::read_to_string(sites_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    for s in &mut list {
        if !s.root.trim().is_empty() {
            s.root = crate::settings::from_home(&s.root).display().to_string();
        }
    }
    list
}

pub fn save(sites: &[Site]) -> Result<(), String> {
    fs::create_dir_all(app_data_dir()).map_err(|e| e.to_string())?;
    let stored: Vec<Site> = sites
        .iter()
        .cloned()
        .map(|mut s| {
            if !s.root.trim().is_empty() {
                s.root = crate::settings::to_home(std::path::Path::new(&s.root));
            }
            s
        })
        .collect();
    let t = serde_json::to_string_pretty(&stored).map_err(|e| e.to_string())?;
    fs::write(sites_file(), t).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- nginx files

/// Nginx prefix: conf/, logs/, temp/, sites/.
pub fn nginx_prefix() -> PathBuf {
    app_data_dir().join("nginx")
}

pub fn nginx_conf_path() -> PathBuf {
    nginx_prefix().join("conf").join("nginx.conf")
}

fn indent(text: &str) -> String {
    let mut out = String::new();
    for l in text.lines() {
        if !l.is_empty() {
            out += "    ";
            out += l;
        }
        out += "\n";
    }
    out
}

/// Default server for each port: closes requests for unknown hosts, so a page using DNS
/// rebinding to 127.0.0.1 can't read the Document Root or a project.
fn reject_servers(settings: &Settings, sites: &[Site]) -> String {
    let sv = &settings.services[&ServiceKind::Nginx];
    let mut http = std::collections::BTreeSet::from([sv.port]);
    let mut https = std::collections::BTreeSet::new();
    if service_ssl_on(settings) {
        https.insert(sv.ssl_port);
    }
    // Customized sites too: their port needs the same default when no other site uses it.
    for s in sites.iter().filter(|s| s.enabled && s.has_address()) {
        http.insert(s.http_port(settings));
        if s.ssl_files(settings).is_some() {
            https.insert(s.https_port(settings));
        }
    }
    let mut out = String::from("    # Unknown addresses: the connection is closed.\n");
    for p in &http {
        out += &format!("    server {{\n        listen {LISTEN_ADDR}:{p} default_server;\n        server_name _;\n        return 444;\n    }}\n");
    }
    for p in &https {
        out +=
            &format!("    server {{\n        listen {LISTEN_ADDR}:{p} ssl default_server;\n        server_name _;\n        ssl_reject_handshake on;\n    }}\n");
    }
    out
}

/// nginx.conf plus one file per enabled site with an address. Prefer `apply_nginx`, which
/// checks the config first.
pub fn write_nginx(settings: &Settings, sites: &[Site]) -> Result<usize, String> {
    ensure_certs(settings, sites);
    write_nginx_at(&nginx_prefix(), settings, sites)
}

/// Make or renew each SSL project's certificate from the local CA.
fn ensure_certs(settings: &Settings, sites: &[Site]) {
    for s in sites.iter().filter(|s| s.enabled && s.has_address()) {
        if settings.auto_ssl && s.ssl_on(settings) && !s.has_own_cert() {
            let _ = crate::certs::ensure_project(&s.name, &s.cert_names());
        }
    }
}

/// Nginx's error, with project file and line when it gives them.
#[derive(Clone, Debug, PartialEq)]
pub struct NginxError {
    /// Without "nginx: [emerg]" and the file.
    pub message: String,
    /// "shop.test" for sites\shop.test.conf; None for nginx.conf.
    pub host: Option<String>,
    pub line: Option<u32>,
}

impl NginxError {
    fn other(message: impl Into<String>) -> NginxError {
        NginxError { message: message.into(), host: None, line: None }
    }

    /// "shop.test, line 12: unknown directive \"foo\"".
    pub fn describe(&self) -> String {
        match (&self.host, self.line) {
            (Some(h), Some(l)) => format!("{h}, line {l}: {}", self.message),
            (None, Some(l)) => format!("nginx.conf, line {l}: {}", self.message),
            _ => self.message.clone(),
        }
    }

    /// The first [emerg] (or other error) line of `nginx -t`.
    pub fn parse(out: &str) -> NginxError {
        let line = out
            .lines()
            .map(str::trim)
            .find(|l| l.contains("[emerg]") || l.contains("[alert]") || l.contains("[crit]") || l.contains("[error]"))
            .or_else(|| out.lines().map(str::trim).find(|l| !l.is_empty() && !l.contains("test failed")))
            .unwrap_or("Nginx refused the config.");
        // "nginx: [emerg] <message> in <path>:<line>"
        let msg = line.split_once("] ").map_or(line, |(_, m)| m);
        let (message, place) = match msg.rsplit_once(" in ") {
            Some((m, p)) if p.rsplit_once(':').is_some_and(|(_, n)| n.trim().parse::<u32>().is_ok()) => (m, Some(p)),
            _ => (msg, None),
        };
        let mut e = NginxError::other(message.trim());
        if let Some((path, n)) = place.and_then(|p| p.rsplit_once(':')) {
            e.line = n.trim().parse().ok();
            let p = path.replace('\\', "/");
            if let Some(file) = p.rsplit('/').next() {
                if p.contains("/sites/") {
                    e.host = file.strip_suffix(".conf").map(str::to_string);
                }
            }
        }
        e
    }
}

/// Test the config with `nginx -t` in a scratch prefix (usr\nginx-check\<n>). Ok when Nginx
/// isn't installed.
pub fn check_nginx(settings: &Settings, sites: &[Site]) -> Result<(), NginxError> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    if services::exe_path(settings, ServiceKind::Nginx).is_none() {
        return Ok(());
    }
    let prefix = app_data_dir().join("nginx-check").join(format!("{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = fs::remove_dir_all(&prefix);
    let r = write_nginx_at(&prefix, settings, sites)
        .map_err(NginxError::other)
        .and_then(|_| services::nginx_test_at(settings, &prefix).map_err(|out| NginxError::parse(&out)));
    let _ = fs::remove_dir_all(&prefix);
    r
}

/// Replace the live config only when Nginx accepts the new one.
pub fn apply_nginx(settings: &Settings, sites: &[Site]) -> Result<usize, NginxError> {
    // Certificates first, so the check sees the files the config uses.
    ensure_certs(settings, sites);
    check_nginx(settings, sites)?;
    write_nginx_at(&nginx_prefix(), settings, sites).map_err(NginxError::other)
}

const NGINX_WORKERS: &str = if cfg!(windows) { "1" } else { "auto" };

pub fn write_nginx_at(prefix: &Path, settings: &Settings, sites: &[Site]) -> Result<usize, String> {
    let prefix = prefix.to_path_buf();
    let conf_dir = prefix.join("conf");
    let sites_dir = prefix.join("sites");
    for d in [&conf_dir, &sites_dir, &prefix.join("logs"), &prefix.join("logs").join("sites"), &prefix.join("temp")] {
        fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    if let Some(vd) = services::version_dir(settings, ServiceKind::Nginx) {
        for f in ["mime.types", "fastcgi_params"] {
            let src = vd.join("conf").join(f);
            if src.is_file() {
                let _ = fs::copy(&src, conf_dir.join(f));
            }
        }
    }
    if let Ok(rd) = fs::read_dir(&sites_dir) {
        for e in rd.flatten() {
            if e.path().extension().is_some_and(|x| x == "conf") {
                let _ = fs::remove_file(e.path());
            }
        }
    }
    let mut n = 0;
    for s in sites.iter().filter(|s| s.enabled && s.has_address()) {
        fs::write(sites_dir.join(format!("{}.conf", s.host.trim())), s.conf(settings)).map_err(|e| e.to_string())?;
        n += 1;
    }
    let servers =
        |folder: Option<&str>| services::php_worker_ports(settings, folder).into_iter().map(|p| format!("        server 127.0.0.1:{p};\n")).collect::<String>();
    let php_servers = servers(None);
    // Other PHP versions in use, each on its own port.
    let mut php_more = String::new();
    for f in services::php_extra_versions(settings, sites) {
        if settings.php_ports.contains_key(&f) {
            php_more += &format!("    upstream {} {{\n{}    }}\n", services::php_upstream_name(&f), servers(Some(&f)));
        }
    }
    php_more += &xdebug_maps(settings, sites);
    let docroot = fwd(&settings.document_root.display().to_string());
    let reject = reject_servers(settings, sites);
    let main = format!(
        "# Written by Localwi. Edit each project in Localwi instead.
worker_processes  {workers};
error_log  logs/error.log;
pid        logs/nginx.pid;

events {{
    worker_connections  2048;
}}

http {{
    include       mime.types;
    default_type  application/octet-stream;
    sendfile        on;
    tcp_nodelay     on;
    keepalive_timeout  65;
    keepalive_requests 1000;
    server_tokens   off;
    server_names_hash_bucket_size 128;
    client_max_body_size 256M;

    # Compressed responses: smaller pages, CSS and scripts.
    gzip            on;
    gzip_comp_level 5;
    gzip_min_length 1024;
    gzip_proxied    any;
    gzip_vary       on;
    gzip_types      text/plain text/css text/xml text/javascript application/javascript application/json application/xml application/rss+xml image/svg+xml;

    # Room for big responses and headers from PHP and Node apps, kept in memory.
    fastcgi_buffer_size 32k;
    fastcgi_buffers     16 16k;
    proxy_buffer_size   32k;
    proxy_buffers       16 16k;

    client_body_temp_path temp/client_body;
    proxy_temp_path       temp/proxy;
    fastcgi_temp_path     temp/fastcgi;
    uwsgi_temp_path       temp/uwsgi;
    scgi_temp_path        temp/scgi;
    # One line per request, with how long it took (rt) and how long PHP/the app took (ut);
    # each project gets its own access and error log in this format (logs/sites).
    log_format localwi '$remote_addr - [$time_local] \"$request\" $status $body_bytes_sent rt=$request_time ut=$upstream_response_time';
    access_log logs/access.log localwi;
{local_only}
    upstream php_upstream {{
{php_servers}    }}
{php_more}
{reject}
    # Fallback: http://localhost shows the Document Root.
    server {{
{listen}        server_name localhost 127.0.0.1;
        root \"{docroot}\";
        index index.php index.html index.htm;
        location / {{ try_files $uri $uri/ =404; autoindex on; }}
        location ~ /\\.(?!well-known).* {{ deny all; }}
{php}    }}

    include \"{sites}/*.conf\";
}}
",
        workers = NGINX_WORKERS,
        local_only = LOCAL_ONLY,
        listen = indent(&service_listen_lines(settings)),
        php = indent(&php_location(&services::default_php_pass(settings), None)),
        sites = fwd(&sites_dir.display().to_string()),
    );
    fs::write(conf_dir.join("nginx.conf"), main).map_err(|e| e.to_string())?;
    Ok(n)
}

/// "127.0.0.1      host", inside Localwi's marker lines.
pub fn hosts_line(host: &str) -> String {
    format!("127.0.0.1      {host}")
}

pub const HOSTS_BEGIN: &str = "# Added by Localwi";
pub const HOSTS_END: &str = "# End of Localwi";

/// `block` is exactly the two markers with only "127.0.0.1 <name>" lines between. The
/// administrator mode (--write-hosts) checks this before writing.
pub fn valid_hosts_block(block: &str) -> bool {
    let lines: Vec<&str> = block.lines().map(str::trim).collect();
    if lines.len() < 2 || lines[0] != HOSTS_BEGIN || lines[lines.len() - 1] != HOSTS_END || block.len() > 256 * 1024 {
        return false;
    }
    lines[1..lines.len() - 1].iter().all(|l| {
        let mut parts = l.split_whitespace();
        matches!((parts.next(), parts.next(), parts.next()), (Some("127.0.0.1"), Some(name), None) if services::name_is_valid(name))
    })
}

/// Localwi's hosts lines between marker lines, so the block can be found and replaced.
pub fn hosts_block(sites: &[Site]) -> String {
    let mut out = vec![HOSTS_BEGIN.to_string()];
    out.extend(hosts_lines(sites));
    out.push(HOSTS_END.to_string());
    out.join("\r\n")
}

/// Replace the earlier block in place, or append it. Everything else stays.
pub fn merge_hosts(existing: &str, block: &str) -> String {
    let lines: Vec<&str> = existing.lines().collect();
    let begin = lines.iter().position(|l| l.trim() == HOSTS_BEGIN);
    let end = begin.and_then(|b| lines.iter().skip(b).position(|l| l.trim() == HOSTS_END).map(|e| b + e));
    let mut out: Vec<String> = Vec::new();
    match (begin, end) {
        (Some(b), Some(e)) => {
            out.extend(lines[..b].iter().map(|s| s.to_string()));
            out.push(block.to_string());
            out.extend(lines[e + 1..].iter().map(|s| s.to_string()));
        }
        _ => {
            out.extend(lines.iter().map(|s| s.to_string()));
            while out.last().is_some_and(|l| l.trim().is_empty()) {
                out.pop();
            }
            if !out.is_empty() {
                out.push(String::new());
            }
            out.push(block.to_string());
        }
    }
    let mut s = out.join("\r\n");
    s.push_str("\r\n");
    s
}

pub fn current_hosts_block(existing: &str) -> Option<String> {
    let lines: Vec<&str> = existing.lines().collect();
    let b = lines.iter().position(|l| l.trim() == HOSTS_BEGIN)?;
    let e = b + lines.iter().skip(b).position(|l| l.trim() == HOSTS_END)?;
    Some(lines[b..=e].iter().map(|l| l.trim_end()).collect::<Vec<_>>().join("\r\n"))
}

/// A hosts file for --write-hosts-file: text, no NUL bytes, at most 1 MB.
pub fn valid_hosts_file(text: &str) -> bool {
    text.len() <= 1024 * 1024 && !text.contains('\0')
}

#[cfg(test)]
mod manual_tests {
    use super::*;

    #[test]
    fn removing_a_process_keeps_later_marks() {
        let mut s = Site::new_default(&crate::settings::Settings::from_ini(std::path::PathBuf::from(r"C:\l"), &Default::default()));
        for n in ["a", "b", "c"] {
            s.processes.push(ProcEntry { name: n.into(), command: "x".into() });
        }
        s.set_starts_with_all("proc1", false);
        s.set_starts_with_all("proc2", false);
        s.set_starts_with_all("main", false);
        s.remove_process(1);
        assert_eq!(s.processes.len(), 2);
        assert!(s.starts_with_all("proc0"));
        assert!(!s.starts_with_all("proc1"), "c moved to proc1 and stays by hand");
        assert!(!s.starts_with_all("main"));
        assert_eq!(s.manual.len(), 2);
        s.set_starts_with_all("main", true);
        assert!(s.starts_with_all("main"));
    }

    #[test]
    fn docker_template_proxies_published_port() {
        let settings = crate::settings::Settings::from_ini(std::path::PathBuf::from(r"C:\l"), &Default::default());
        let mut s = Site::new_default(&settings);
        s.name = "shop".into();
        s.host = "shop.test".into();
        s.kind = SiteKind::Docker;
        s.app_port = 8081;
        let t = template(&s, &settings);
        assert!(t.contains("proxy_pass http://127.0.0.1:8081;"));
        assert!(t.contains("proxy_set_header Host $host;"));
        assert!(!t.contains("root \""));
        s.docker.host_localhost = true;
        assert!(template(&s, &settings).contains("proxy_set_header Host localhost;"));
        // No compose: nothing to run.
        assert!(s.run_list().is_empty());
    }

    #[test]
    fn short_aliases_are_subdomains_and_certs_cover_wildcards() {
        let settings = crate::settings::Settings::from_ini(std::path::PathBuf::from(r"C:\l"), &Default::default());
        let mut s = Site::new_default(&settings);
        s.name = "acme".into();
        s.host = "acme.test".into();
        s.aliases = "tenant1, www.acme.test *.eu.test localhost tenant1.acme.test".into();
        assert_eq!(s.alias_list(), ["tenant1.acme.test", "www.acme.test", "*.eu.test", "localhost"]);
        assert_eq!(
            s.cert_names(),
            ["acme.test", "*.acme.test", "tenant1.acme.test", "*.tenant1.acme.test", "www.acme.test", "*.www.acme.test", "*.eu.test", "localhost"]
        );
        let conf = template(&s, &settings);
        assert!(conf.contains("server_name acme.test *.acme.test tenant1.acme.test www.acme.test *.eu.test localhost;"), "{conf}");
        let lines = hosts_lines(std::slice::from_ref(&s));
        assert!(lines.contains(&hosts_line("tenant1.acme.test")));
        assert!(!lines.iter().any(|l| l.contains('*')));
        // No address: short names stay as typed.
        s.host.clear();
        s.aliases = "api".into();
        assert_eq!(s.alias_list(), ["api"]);
    }

    /// Windows only: on macOS Xdebug's link lives in the app data folder, outside the test's.
    #[cfg(windows)]
    #[test]
    fn xdebug_requests_go_to_their_own_php_only_when_on() {
        let root = std::env::temp_dir().join(format!("localwi-xdbg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let php = root.join("bin").join("php").join("php-8.4.1");
        fs::create_dir_all(php.join("ext")).unwrap();
        for f in ["php-cgi.exe", "php.exe"] {
            fs::write(php.join(f), "").unwrap();
        }
        let mut settings = crate::settings::Settings::from_ini(root.clone(), &Default::default());
        settings.services.get_mut(&ServiceKind::Php).unwrap().version = "php-8.4.1".into();
        let mut s = Site::new_default(&settings);
        s.name = "shop".into();
        s.host = "shop.test".into();
        s.root = root.display().to_string();
        let sites = [s];
        let prefix = root.join("nginx");
        let conf = |settings: &Settings| {
            write_nginx_at(&prefix, settings, &sites).unwrap();
            let read = |p: PathBuf| fs::read_to_string(p).unwrap().lines().filter(|l| !l.contains("PHP_VALUE")).collect::<Vec<_>>().join("\n");
            (read(prefix.join("conf").join("nginx.conf")), read(prefix.join("sites").join("shop.test.conf")))
        };
        services::assign_php_ports(&mut settings, &Default::default(), &[]);
        let (off_main, off_site) = conf(&settings);
        assert!(!off_main.contains("localwi_xdebug") && off_site.contains("fastcgi_pass php_upstream;"), "{off_site}");

        // On, but no Xdebug for the version yet: nothing changes.
        settings.xdebug = true;
        services::assign_php_ports(&mut settings, &Default::default(), &[]);
        let port = settings.php_ports[&services::xdebug_key("")];
        assert!(!settings.services.values().any(|sv| sv.port == port));
        assert_eq!(conf(&settings), (off_main.clone(), off_site.clone()));

        fs::write(php.join("ext").join("php_xdebug.dll"), "").unwrap();
        let (main, site) = conf(&settings);
        assert!(main.contains("$arg_XDEBUG_TRIGGER\" $localwi_xdebug {"), "{main}");
        assert!(main.contains(&format!("upstream php_upstream_xdebug {{\n        server 127.0.0.1:{port};")), "{main}");
        assert!(main.contains("map $localwi_xdebug $pass_php_upstream {\n        1       php_upstream_xdebug;\n        default php_upstream;"), "{main}");
        assert!(site.contains("fastcgi_pass $pass_php_upstream;"), "{site}");
        assert!(main.contains("fastcgi_pass $pass_php_upstream;"), "the localhost fallback too");
        // php-debug: Xdebug loaded and triggered.
        settings.services.get_mut(&ServiceKind::Php).unwrap().path_version = crate::shims::ACTIVE.into();
        let shims = crate::shims::wanted(&settings);
        let dbg = &shims.iter().find(|(c, _)| c == "php-debug").unwrap().1;
        assert!(dbg.contains("XDEBUG_TRIGGER=1") && dbg.contains("php_xdebug.dll") && dbg.contains("xdebug.start_with_request=trigger"), "{dbg}");

        settings.xdebug = false;
        assert_eq!(conf(&settings), (off_main, off_site));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_gets_a_single_nginx_worker() {
        let root = std::env::temp_dir().join(format!("localwi-workers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let settings = crate::settings::Settings::from_ini(root.clone(), &Default::default());
        write_nginx_at(&root, &settings, &[]).unwrap();
        let main = fs::read_to_string(root.join("conf").join("nginx.conf")).unwrap();
        let want = if cfg!(windows) { "worker_processes  1;" } else { "worker_processes  auto;" };
        assert!(main.lines().any(|l| l == want), "{main}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_alias_cannot_take_another_projects_address() {
        let dir = std::env::temp_dir();
        let settings = crate::settings::Settings::from_ini(dir.clone(), &Default::default());
        let mk = |name: &str, host: &str, aliases: &str| Site {
            name: name.into(),
            host: host.into(),
            aliases: aliases.into(),
            root: dir.display().to_string(),
            ..Site::new_default(&settings)
        };
        let others = [mk("acme", "acme.test", "admin")];
        assert!(mk("shop", "shop.test", "acme.test").validate(&others, None).is_err());
        assert!(mk("shop", "shop.test", "admin.acme.test").validate(&others, None).is_err());
        assert!(mk("shop", "admin.acme.test", "").validate(&others, None).is_err());
        // A subdomain of another project is fine: an exact name wins over its *.acme.test.
        assert!(mk("accounts", "accounts.acme.test", "").validate(&others, None).is_ok());
    }

    #[test]
    fn hosts_file_check() {
        assert!(valid_hosts_file("127.0.0.1 localhost\r\n"));
        assert!(!valid_hosts_file("a\0b"));
        assert!(!valid_hosts_file(&"x".repeat(1024 * 1024 + 1)));
    }

    #[test]
    fn each_project_gets_its_own_logs() {
        let settings = crate::settings::Settings::from_ini(std::path::PathBuf::from(r"C:\l"), &Default::default());
        let mut s = Site::new_default(&settings);
        s.name = "shop".into();
        s.host = "shop.test".into();
        s.kind = SiteKind::Php;
        let t = template(&s, &settings);
        assert!(t.contains("access_log logs/sites/shop.test-access.log localwi;"), "{t}");
        assert!(t.contains("error_log logs/sites/shop.test-error.log warn;"), "{t}");
        // PHP writes its errors into the project's own log (PHP_VALUE).
        let log = fwd(&php_log(&s).display().to_string());
        assert!(t.contains(&format!("fastcgi_param PHP_VALUE \"error_log={log}\";")), "{t}");
        // A static project: its own logs too, but no PHP one.
        let mut st = Site::new_default(&settings);
        st.name = "docs".into();
        st.host = "docs.test".into();
        st.kind = SiteKind::Static;
        let t = template(&st, &settings);
        assert!(t.contains("access_log logs/sites/docs.test-access.log localwi;"), "{t}");
        assert!(!t.contains("PHP_VALUE"), "{t}");
        // Most useful first (requests, Nginx errors, PHP, cron), so Logs opens on requests.
        // Pure paths; log_files filters by is_file.
        let names = |f: fn(&Site) -> PathBuf| f(&st).file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(names(access_log), "docs.test-access.log");
        assert_eq!(names(nginx_error_log), "docs.test-error.log");
        assert_eq!(names(php_log), "php-docs.log");
        assert_eq!(names(cron_log), "cron-docs.log");
    }

    #[test]
    fn access_lines_are_parsed() {
        let l = parse_access_line("127.0.0.1 - [24/Nov/2026:10:15:30 -0300] \"GET /blog/wp-admin/?x=1 HTTP/1.1\" 200 1234 rt=0.123 ut=0.100").unwrap();
        assert_eq!(l.time, "24/Nov/2026:10:15:30 -0300");
        assert_eq!((l.method.as_str(), l.path.as_str()), ("GET", "/blog/wp-admin/?x=1"));
        assert_eq!((l.status, l.bytes), (200, 1234));
        assert_eq!((l.rt, l.ut), (0.123, Some(0.1)));
        // No upstream (a static file), retries (the last upstream answered) and a bad request.
        assert_eq!(parse_access_line("127.0.0.1 - [24/Nov/2026:10:15:30 -0300] \"GET /a.png HTTP/1.1\" 304 0 rt=0.001 ut=-").unwrap().ut, None);
        assert_eq!(parse_access_line("127.0.0.1 - [24/Nov/2026:10:15:30 -0300] \"GET / HTTP/1.1\" 200 1 rt=0.2 ut=0.1, 0.2").unwrap().ut, Some(0.2));
        let bad = parse_access_line("127.0.0.1 - [24/Nov/2026:10:15:30 -0300] \"-\" 400 0 rt=0.001 ut=-").unwrap();
        assert_eq!(bad.method, "-");
        // Other formats (the combined one, process logs) aren't access lines.
        assert!(parse_access_line("127.0.0.1 - - [24/Nov/2026:10:15:30 -0300] \"GET / HTTP/1.1\" 200 1 \"-\" \"UA\"").is_none());
        assert!(parse_access_line("hello world").is_none());
    }

    #[test]
    fn big_logs_keep_their_tail() {
        let dir = std::env::temp_dir().join(format!("localwi-truncate-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.log");
        let line = "x".repeat(99) + "\n";
        fs::write(&f, line.repeat(200)).unwrap();
        truncate_log(&f, 10_000);
        // The last 10,000 bytes minus the partial first line (100 bytes per line).
        assert_eq!(fs::metadata(&f).unwrap().len(), 9_900);
        truncate_log(&f, 1_000);
        let kept = fs::read_to_string(&f).unwrap();
        assert!(kept.len() <= 1_000 && kept.starts_with('x') && kept.ends_with('\n'), "{} bytes", kept.len());
        // A small log is left alone; a missing one is no error.
        truncate_log(&f, 1_000);
        assert_eq!(fs::read_to_string(&f).unwrap(), kept);
        truncate_log(&dir.join("missing.log"), 10);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod hosts_tests {
    use super::*;

    #[test]
    fn only_localwi_blocks_are_accepted() {
        assert!(valid_hosts_block(&format!("{HOSTS_BEGIN}\r\n127.0.0.1      a.test\r\n127.0.0.1      b.test\r\n{HOSTS_END}")));
        assert!(valid_hosts_block(&format!("{HOSTS_BEGIN}\r\n{HOSTS_END}")));
        for bad in [
            format!("{HOSTS_BEGIN}\r\n6.6.6.6      bank.example\r\n{HOSTS_END}"),
            format!("{HOSTS_BEGIN}\r\n127.0.0.1 a.test evil.example\r\n{HOSTS_END}"),
            format!("{HOSTS_BEGIN}\r\n127.0.0.1 a.test\r\n"),
            "127.0.0.1 a.test".to_string(),
            format!("{HOSTS_BEGIN}\r\n127.0.0.1 a/b\r\n{HOSTS_END}"),
        ] {
            assert!(!valid_hosts_block(&bad), "{bad}");
        }
    }

    #[test]
    fn block_is_added_then_replaced_in_place() {
        let block1 = format!("{HOSTS_BEGIN}\r\n127.0.0.1      a.test\r\n{HOSTS_END}");
        let original = "# Windows comment\r\n127.0.0.1 localhost\r\n\r\n";
        let once = merge_hosts(original, &block1);
        assert_eq!(once, crate::trf!("# Windows comment\r\n127.0.0.1 localhost\r\n\r\n{block1}\r\n", block1));
        assert_eq!(current_hosts_block(&once).as_deref(), Some(block1.as_str()));
        // Something added after our block by hand stays after it.
        let edited = crate::trf!("{once}10.0.0.5 nas\r\n", once);
        let block2 = format!("{HOSTS_BEGIN}\r\n127.0.0.1      b.test\r\n{HOSTS_END}");
        let twice = merge_hosts(&edited, &block2);
        assert_eq!(twice, crate::trf!("# Windows comment\r\n127.0.0.1 localhost\r\n\r\n{block2}\r\n10.0.0.5 nas\r\n", block2));
        assert!(!twice.contains("a.test"));
        // Same block again: nothing changes.
        assert_eq!(merge_hosts(&twice, &block2), twice);
    }
}

/// Each enabled site's address and aliases.
pub fn hosts_lines(sites: &[Site]) -> Vec<String> {
    let mut out = Vec::new();
    for s in sites.iter().filter(|s| s.enabled && s.has_address()) {
        out.push(hosts_line(s.host.trim()));
        for a in s.alias_list() {
            if !a.contains('*') {
                out.push(hosts_line(&a));
            }
        }
    }
    out
}

// ---------------------------------------------------------------- logs

fn safe(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).collect()
}

pub fn log_file(site: &Site, key: &str) -> PathBuf {
    app_data_dir().join("logs").join(format!("project-{}-{}.log", safe(&site.name), safe(key)))
}

pub fn cron_log(site: &Site) -> PathBuf {
    app_data_dir().join("logs").join(format!("cron-{}.log", safe(&site.name)))
}

/// Inside Nginx's own prefix.
pub fn nginx_logs_dir() -> PathBuf {
    nginx_prefix().join("logs").join("sites")
}

/// One line per request, in the `localwi` format.
pub fn access_log(site: &Site) -> PathBuf {
    nginx_logs_dir().join(format!("{}-access.log", site.host.trim()))
}

pub fn nginx_error_log(site: &Site) -> PathBuf {
    nginx_logs_dir().join(format!("{}-error.log", site.host.trim()))
}

/// Set through PHP_VALUE error_log in the server block.
pub fn php_log(site: &Site) -> PathBuf {
    app_data_dir().join("logs").join(format!("php-{}.log", safe(&site.name)))
}

/// Existing logs, most useful first (requests, errors, PHP, processes, scheduled tasks).
pub fn log_files(site: &Site) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if site.has_address() {
        out.push(access_log(site));
        out.push(nginx_error_log(site));
    }
    if !site.kind.is_proxy() {
        out.push(php_log(site));
    }
    out.extend(site.run_list().iter().map(|(k, _, _)| log_file(site, k)));
    out.push(cron_log(site));
    out.retain(|p| p.is_file());
    out
}

/// A line of `log_format localwi`.
#[derive(Clone, Debug, PartialEq)]
pub struct AccessLine {
    pub time: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub bytes: u64,
    /// $request_time, seconds.
    pub rt: f32,
    /// $upstream_response_time, seconds; None when there was no upstream.
    pub ut: Option<f32>,
}

/// `$remote_addr - [$time_local] "$request" $status $body_bytes_sent rt=$request_time
/// ut=$upstream_response_time`. None for other lines.
pub fn parse_access_line(line: &str) -> Option<AccessLine> {
    let (_ip, rest) = line.split_once(" - [")?;
    let (time, rest) = rest.split_once("] \"")?;
    let (req, rest) = rest.split_once("\" ")?;
    let mut parts = rest.split_whitespace();
    let status = parts.next()?.parse().ok()?;
    let bytes = parts.next()?.parse().ok()?;
    // ut= may list several tries ("ut=0.1, 0.2"): the last one answered.
    let rest = parts.collect::<Vec<_>>().join(" ");
    let (rt, ut) = rest.split_once(" ut=")?;
    let rt = rt.strip_prefix("rt=")?.parse().ok()?;
    let ut = if ut.trim() == "-" { None } else { ut.rsplit(',').next()?.trim().parse().ok() };
    // A request nginx couldn't read is logged as "-".
    let mut rp = req.split_whitespace();
    let (method, path) = match (rp.next(), rp.next()) {
        (Some(m), Some(p)) => (m.to_string(), p.to_string()),
        _ => ("-".into(), req.to_string()),
    };
    Some(AccessLine { time: time.into(), method, path, status, bytes, rt, ut })
}

/// Keep the last `max` bytes, from a line start. Nginx can't rotate logs on Windows while it
/// runs, so Localwi trims them when Nginx starts.
pub fn truncate_log(path: &Path, max: u64) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = fs::File::open(path) else { return };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len <= max {
        return;
    }
    if f.seek(SeekFrom::Start(len - max)).is_err() {
        return;
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return;
    }
    let from = buf.iter().position(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
    let _ = fs::write(path, &buf[from..]);
}

/// Trim per-project logs over 8 MB; called as Nginx starts.
pub fn truncate_site_logs() {
    if let Ok(rd) = fs::read_dir(nginx_logs_dir()) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "log") {
                truncate_log(&p, 8 * 1024 * 1024);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project with its own certificate files (so SSL has what it needs).
    fn ssl_site(dir: &Path) -> (Site, Settings) {
        let _ = fs::create_dir_all(dir);
        let (crt, key) = (dir.join("p.crt"), dir.join("p.key"));
        fs::write(&crt, "x").unwrap();
        fs::write(&key, "x").unwrap();
        let settings = Settings::from_ini(dir.to_path_buf(), &Default::default());
        let mut s = Site::new_default(&settings);
        s.name = "shop".into();
        s.host = "shop.test".into();
        s.ssl = SslMode::On;
        s.cert = crt.display().to_string();
        s.key = key.display().to_string();
        (s, settings)
    }

    #[test]
    fn nested_audits_read_the_child_installation_not_the_parent_or_url_alias() {
        use crate::modules::{security::scan, wordpress::audit};
        let dir = std::env::temp_dir().join(format!("localwi-nested-audit-{}", std::process::id()));
        let child = dir.join("clients/acme/blog");
        for (root, version) in [(&dir, "6.1"), (&child, "6.8")] {
            fs::create_dir_all(root.join("wp-includes")).unwrap();
            fs::write(root.join("wp-includes/version.php"), crate::trf!("<?php\n$wp_version = '{version}';", version)).unwrap();
        }
        fs::create_dir_all(child.join("wp-admin")).unwrap();
        fs::write(child.join("wp-admin/index.php"), "<?php").unwrap();
        fs::write(child.join("composer.lock"), r#"{"packages":[{"name":"acme/blog","version":"1.2.3"}]}"#).unwrap();
        let mut found = detect_subapps(&dir);
        assert_eq!(found.iter().map(|a| a.folder.as_str()).collect::<Vec<_>>(), ["clients/acme/blog"]);
        found[0].path = "/news".into();
        let settings = Settings::from_ini(dir.clone(), &Default::default());
        let parent = Site { name: "acme".into(), kind: SiteKind::WordPress, root: dir.display().to_string(), subapps: found, ..Site::new_default(&settings) };
        let sites = module_sites(&[parent]);
        assert_eq!(sites[1].name, "acme/news");
        let root = Path::new(&sites[1].root);
        assert_eq!(audit::audit_site(None, root, None, false, &|_| {}).core.as_deref(), Some("6.8"));
        assert_eq!(scan::scan(root, scan::Eco::Composer).packages[0].name, "acme/blog");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn subfolder_sites() {
        let dir = std::env::temp_dir().join(format!("localwi-subapps-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("blog").join("wp-includes")).unwrap();
        fs::write(dir.join("blog").join("wp-includes").join("version.php"), "<?php").unwrap();
        fs::create_dir_all(dir.join("tech")).unwrap();
        fs::write(dir.join("tech").join("index.php"), "<?php").unwrap();
        fs::create_dir_all(dir.join("assets")).unwrap();

        let found = detect_subapps(&dir);
        assert_eq!(found.iter().map(|a| (a.folder.as_str(), a.kind)).collect::<Vec<_>>(), [("blog", SiteKind::WordPress), ("tech", SiteKind::Php)]);

        let settings = Settings::from_ini(dir.clone(), &Default::default());
        let mut s = Site::new_default(&settings);
        s.name = "alice".into();
        s.host = "alice.test".into();
        s.root = dir.display().to_string();
        s.kind = SiteKind::Static;
        s.subapps = found;
        s.subapps[1].path = "/tech-news/".into();
        assert!(s.validate(&[], None).is_ok());

        // Static project, PHP subfolders: the PHP location is there, one location per subfolder.
        let conf = template(&s, &settings);
        assert!(conf.contains("location /blog/ {\n        try_files $uri $uri/ /blog/index.php?$args;"), "{conf}");
        assert!(conf.contains("location /tech-news/ {\n        try_files $uri $uri/ /tech-news/index.php$is_args$args;"), "{conf}");
        assert!(conf.contains("location = /blog { return 301 /blog/$is_args$args; }"));
        assert!(conf.contains("location ~ \\.php$"));

        // The modules see each subfolder as a site of its own.
        let m = module_sites(std::slice::from_ref(&s));
        assert_eq!(m.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["alice", "alice/blog", "alice/tech-news"]);
        assert_eq!(m[1].root, dir.join("blog").display().to_string());
        assert_eq!(m[1].kind, SiteKind::WordPress);
        assert_eq!(m[1].url(&settings), "http://alice.test/blog/");

        // Outside the project's folder, missing or twice on one path: refused.
        let mut bad = s.clone();
        bad.subapps[0].folder = "../other".into();
        assert!(bad.validate(&[], None).is_err());
        let mut bad = s.clone();
        bad.subapps[0].folder = "nope".into();
        assert!(bad.validate(&[], None).is_err());
        let mut bad = s.clone();
        bad.subapps[1].path = "/blog".into();
        assert!(bad.validate(&[], None).is_err());
        // A proxy serves no folder: its subfolders aren't served.
        let mut px = s.clone();
        px.kind = SiteKind::NodeProxy;
        assert!(px.active_subapps().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_folders() {
        let settings = Settings::from_ini(std::env::temp_dir(), &Default::default());
        let mk = |g: &str| Site { group: g.into(), ..Site::new_default(&settings) };
        let list = [mk("Client 2"), mk(""), mk("acme"), mk("Acme"), mk("  ")];
        assert_eq!(folders(&list), ["acme", "Client 2"]);
        // Projects saved before folders existed have none.
        let old: Site = serde_json::from_str(r#"{"name":"a","host":"a.test","root":".","kind":"Static","enabled":true}"#).unwrap();
        assert_eq!(old.group, "");
    }

    #[test]
    fn proxy_targets() {
        assert_eq!(parse_proxy_target("192.168.0.20:8080").as_deref(), Some("http://192.168.0.20:8080"));
        assert_eq!(parse_proxy_target(" https://nas.lan:8443/ ").as_deref(), Some("https://nas.lan:8443"));
        assert_eq!(parse_proxy_target("HTTP://10.0.0.5:80").as_deref(), Some("http://10.0.0.5:80"));
        for bad in ["", "192.168.0.20", "10.0.0.5:0", "10.0.0.5:70000", "ftp://x:21", "a b:80", "x;y:80", "x:80/path"] {
            assert_eq!(parse_proxy_target(bad), None, "{bad}");
        }
    }

    #[test]
    fn proxy_project() {
        let dir = std::env::temp_dir().join(format!("localwi-proxy-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let settings = Settings::from_ini(dir.clone(), &Default::default());
        let mut s = Site::new_default(&settings);
        s.name = "nas".into();
        s.host = "nas.test".into();
        s.kind = SiteKind::Proxy;
        s.ssl = SslMode::Off;
        s.root = dir.join("missing").display().to_string();
        assert!(s.validate(&[], None).unwrap_err().contains("Proxy target"));
        s.proxy_target = "192.168.0.20:8080".into();
        assert_eq!(s.validate(&[], None), Ok(()), "no folder needed");
        assert!(s.run_list().is_empty(), "nothing to run");
        let t = template(&s, &settings);
        assert!(t.contains("proxy_pass http://192.168.0.20:8080;"), "{t}");
        assert!(t.contains("proxy_set_header Host $host;"), "{t}");
        assert!(!t.contains("root \""), "{t}");
        s.proxy_target = "https://nas.lan:8443".into();
        s.proxy_target_host = true;
        let t = template(&s, &settings);
        assert!(
            t.contains("proxy_pass https://nas.lan:8443;") && t.contains("proxy_set_header Host nas.lan:8443;") && t.contains("proxy_ssl_server_name on;"),
            "{t}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn nginx_error_lines() {
        let e = NginxError::parse(
            "nginx: [emerg] unknown directive \"foo\" in C:\\x\\usr/nginx-check/1-0/sites/shop.test.conf:12\nnginx: configuration file C:\\x/conf/nginx.conf test failed",
        );
        assert_eq!(e, NginxError { message: "unknown directive \"foo\"".into(), host: Some("shop.test".into()), line: Some(12) });
        assert_eq!(e.describe(), "shop.test, line 12: unknown directive \"foo\"");

        let e = NginxError::parse("nginx: [emerg] unexpected \"}\" in C:/x/usr/nginx/conf/nginx.conf:40");
        assert_eq!((e.host, e.line), (None, Some(40)));

        let e = NginxError::parse("nginx: [emerg] cannot load certificate \"C:/a b/p.crt\": BIO_new_file() failed");
        assert_eq!(e.line, None);
        assert!(e.message.starts_with("cannot load certificate"));
        assert_eq!(NginxError::parse("").message, "Nginx refused the config.");
    }

    /// Needs a real nginx.exe (LOCALWI_NGINX_DIR = an unpacked nginx folder): a broken config is
    /// refused with its line and the live one stays.
    #[test]
    #[ignore]
    fn real_nginx_check_keeps_the_live_config() {
        let src = PathBuf::from(std::env::var("LOCALWI_NGINX_DIR").expect("LOCALWI_NGINX_DIR"));
        let root = std::env::temp_dir().join(format!("localwi-nginx-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let vd = root.join("bin").join("nginx").join("nginx-test");
        fs::create_dir_all(vd.join("conf")).unwrap();
        fs::copy(src.join("nginx.exe"), vd.join("nginx.exe")).unwrap();
        for f in ["mime.types", "fastcgi_params"] {
            fs::copy(src.join("conf").join(f), vd.join("conf").join(f)).unwrap();
        }
        // usr\ (the live config, the scratch checks) inside the test folder.
        std::env::set_var("LOCALWI_HOME", &root);
        let mut settings = Settings::from_ini(root.clone(), &Default::default());
        settings.auto_ssl = false;
        let mut s = Site::new_default(&settings);
        s.name = "shop".into();
        s.host = "shop.test".into();
        s.root = root.display().to_string();
        s.ssl = SslMode::Off;
        let mut proxy = s.clone();
        proxy.name = "nas".into();
        proxy.host = "nas.test".into();
        proxy.kind = SiteKind::Proxy;
        proxy.proxy_target = "https://192.168.0.20:8443".into();
        proxy.proxy_target_host = true;
        let good = vec![s.clone(), proxy.clone()];
        // Nginx resolves host names on load: one that doesn't resolve is refused here, with its
        // project, instead of stopping Nginx.
        let mut unknown = proxy.clone();
        unknown.proxy_target = "no-such-host.invalid:8080".into();
        let e = check_nginx(&settings, &[s.clone(), unknown]).unwrap_err();
        assert_eq!(e.host.as_deref(), Some("nas.test"), "{e:?}");
        assert!(e.message.contains("host not found"), "{e:?}");
        assert_eq!(check_nginx(&settings, &good), Ok(()));
        assert_eq!(apply_nginx(&settings, &good), Ok(2));
        let live = nginx_prefix().join("sites").join("shop.test.conf");
        let before = fs::read_to_string(&live).unwrap();

        let mut bad = s.clone();
        bad.custom_conf = Some("server {\n    listen 127.0.0.1:80;\n    server_name shop.test;\n    foo bar;\n}\n".into());
        let e = check_nginx(&settings, &[bad.clone()]).unwrap_err();
        assert_eq!((e.host.as_deref(), e.line), (Some("shop.test"), Some(4)), "{e:?}");
        assert!(e.message.contains("foo"), "{e:?}");
        assert!(apply_nginx(&settings, &[bad]).is_err());
        assert_eq!(fs::read_to_string(&live).unwrap(), before, "the live config is untouched");
        assert!(services::nginx_test(&settings).is_ok(), "the live config still passes");
        assert!(fs::read_dir(app_data_dir().join("nginx-check")).map(|r| r.count()).unwrap_or(0) == 0, "scratch copies removed");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn php_version_per_project() {
        let dir = std::env::temp_dir().join(format!("localwi-php-{}", std::process::id()));
        for v in ["php-8.2.28-nts-Win32-vs16-x64", "php-8.4.10-nts-Win32-vs17-x64"] {
            let d = dir.join("bin").join("php").join(v);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join(crate::platform::exe!("php-cgi")), "").unwrap();
        }
        let mut settings = Settings::from_ini(dir.clone(), &Default::default());
        let mut s = Site::new_default(&settings);
        s.name = "old".into();
        s.host = "old.test".into();
        // Default: the active version (the newest), through php_upstream.
        assert!(template(&s, &settings).contains("fastcgi_pass php_upstream;"));
        assert_eq!(services::site_php_extra(&settings, &s), None);

        s.php_version = "php-8.2.28-nts-Win32-vs16-x64".into();
        let need = services::php_extra_versions(&settings, std::slice::from_ref(&s));
        assert_eq!(need.len(), 1);
        // No port yet: still the active one, never an upstream Nginx doesn't have.
        assert!(template(&s, &settings).contains("fastcgi_pass php_upstream;"));
        assert!(services::assign_php_ports(&mut settings, &need, &[]));
        assert!(!services::assign_php_ports(&mut settings, &need, &[]), "the port is kept");
        let port = settings.php_ports["php-8.2.28-nts-Win32-vs16-x64"];
        assert_ne!(port, settings.services[&ServiceKind::Php].port);
        assert!(template(&s, &settings).contains("fastcgi_pass php_php_8_2_28_nts_win32_vs16_x64;"));
        // Saved and read back.
        let again = Settings::from_ini(dir.clone(), &crate::settings::parse_ini(&settings.to_ini_text()));
        assert_eq!(again.php_ports, settings.php_ports);

        // Set to the active version, or to one that isn't installed: the PHP service.
        s.php_version = "php-8.4.10-nts-Win32-vs17-x64".into();
        assert_eq!(services::site_php_extra(&settings, &s), None);
        s.php_version = "php-7.4.0".into();
        assert_eq!(services::site_php_extra(&settings, &s), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn https_redirect() {
        let dir = std::env::temp_dir().join(format!("localwi-redirect-{}", std::process::id()));
        let (mut s, mut settings) = ssl_site(&dir);
        assert!(!template(&s, &settings).contains("return 301"));
        assert_eq!(s.url(&settings), "http://shop.test");

        s.https_redirect = true;
        let t = template(&s, &settings);
        assert!(t.contains("return 301 https://$host$request_uri;"), "{t}");
        assert!(t.contains("$http_cf_connecting_ip"), "a shared tunnel isn't redirected");
        assert_eq!(s.url(&settings), "https://shop.test");

        settings.services.get_mut(&ServiceKind::Nginx).unwrap().ssl_port = 8443;
        assert!(template(&s, &settings).contains("return 301 https://$host:8443$request_uri;"));
        assert_eq!(s.url(&settings), "https://shop.test:8443");

        // No SSL: nothing to redirect to.
        s.ssl = SslMode::Off;
        assert!(!template(&s, &settings).contains("return 301"));
        assert_eq!(s.url(&settings), "http://shop.test");
        let _ = fs::remove_dir_all(&dir);
    }
}
