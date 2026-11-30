use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{json, Value};

use crate::services::{self, ServiceKind, ALL_SERVICES};
use crate::settings::{McpAccess, Settings};
use crate::sites::{self, Site, SiteKind, SslMode};
use crate::App;

fn kind_from_key(k: &str) -> Result<SiteKind, String> {
    match k.trim().to_lowercase().as_str() {
        "static" => Ok(SiteKind::Static),
        "php" => Ok(SiteKind::Php),
        "wordpress" => Ok(SiteKind::WordPress),
        "laravel" => Ok(SiteKind::Laravel),
        "node" => Ok(SiteKind::NodeProxy),
        other => Err(format!("Type \"{other}\" can't be created through AI tools; use static, php, wordpress, laravel or node, or add it in Localwi.")),
    }
}

pub fn php_folder_for(settings: &Settings, wanted: &str) -> Result<String, String> {
    let w = wanted.trim().to_lowercase();
    let w = w.strip_prefix("php-").or_else(|| w.strip_prefix("php")).unwrap_or(&w).to_string();
    let versions = services::versions(settings, ServiceKind::Php);
    versions
        .iter()
        .find(|v| v.eq_ignore_ascii_case(wanted.trim()))
        .or_else(|| {
            versions
                .iter()
                .filter(|v| services::short_version(v).trim_start_matches("php-").starts_with(&w))
                .max_by(|a, b| services::short_version(a).cmp(&services::short_version(b)))
        })
        .cloned()
        .ok_or_else(|| {
            format!("PHP {wanted} isn't installed. Installed: {}", versions.iter().map(|v| services::short_version(v)).collect::<Vec<_>>().join(", "))
        })
}

fn name_from_folder(folder: &Path) -> String {
    let raw = folder.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let s: String = raw.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '-' }).collect();
    s.trim_matches('-').to_string()
}

pub fn new_site_from(settings: &Settings, existing: &[Site], params: &Value) -> Result<Site, String> {
    let arg = |k: &str| params.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let folder = PathBuf::from(arg("folder").ok_or("Give `folder`: the project's folder (absolute path).")?);
    if !folder.is_absolute() {
        return Err("`folder` must be an absolute path.".into());
    }
    if !folder.is_dir() {
        return Err(format!("Folder not found: {}", folder.display()));
    }
    let mut site = Site::new_default(settings);
    site.root = folder.display().to_string();
    site.kind = match arg("type") {
        Some(k) => kind_from_key(k)?,
        None => match crate::git::detect_kind(&folder) {
            k @ (SiteKind::Docker | SiteKind::Proxy) => {
                return Err(format!("The folder looks like a {} project; add it in Localwi.", crate::mcp::tools::kind_key(k)));
            }
            k => k,
        },
    };
    site.name = arg("name").map(str::to_string).unwrap_or_else(|| name_from_folder(&folder));
    site.host = arg("host").map(str::to_lowercase).unwrap_or_else(|| settings.hostname_format.replace("{name}", &site.name.to_lowercase()));
    if let Some(a) = arg("aliases") {
        site.aliases = a.to_string();
    }
    if let Some(v) = arg("php_version") {
        site.php_version = php_folder_for(settings, v)?;
    }
    if let Some(on) = params.get("ssl").and_then(Value::as_bool) {
        site.ssl = if on { SslMode::On } else { SslMode::Off };
    }
    site.validate(existing, None)?;
    Ok(site)
}

pub fn updated_site(settings: &Settings, all: &[Site], idx: usize, params: &Value) -> Result<(Site, Vec<&'static str>), String> {
    let mut site = all[idx].clone();
    let mut changed = Vec::new();
    if let Some(a) = params.get("aliases").and_then(Value::as_str) {
        site.aliases = a.trim().to_string();
        changed.push("aliases");
    }
    if let Some(v) = params.get("php_version").and_then(Value::as_str) {
        site.php_version = if v.trim().is_empty() { String::new() } else { php_folder_for(settings, v)? };
        changed.push("PHP version");
    }
    if let Some(on) = params.get("ssl").and_then(Value::as_bool) {
        site.ssl = if on { SslMode::On } else { SslMode::Off };
        changed.push("SSL");
    }
    if let Some(on) = params.get("https_redirect").and_then(Value::as_bool) {
        site.https_redirect = on;
        changed.push("https redirect");
    }
    if let Some(on) = params.get("enabled").and_then(Value::as_bool) {
        site.enabled = on;
        changed.push(if on { "turned on" } else { "turned off" });
    }
    if changed.is_empty() {
        return Err("Nothing to change: give aliases, php_version, ssl, https_redirect or enabled.".into());
    }
    site.validate(all, Some(idx))?;
    Ok((site, changed))
}

fn service_param(params: &Value) -> Result<ServiceKind, String> {
    let key = params.get("service").and_then(Value::as_str).unwrap_or("");
    crate::mcp::tools::service_by_key(key)
        .ok_or_else(|| format!("Unknown service \"{key}\". One of: {}", ALL_SERVICES.iter().map(|k| k.def().key).collect::<Vec<_>>().join(", ")))
}

impl App {
    pub(crate) fn sync_control(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        match (self.settings.mcp_enabled, self.control.is_some()) {
            (true, false) => {
                self.control = crate::control::start(self.ctx.clone());
                self.add_log("AI tools (MCP) turned on.".to_string());
            }
            (false, true) => {
                self.control = None;
                self.add_log("AI tools (MCP) turned off: Localwi no longer answers AI clients.".to_string());
            }
            _ => {}
        }
    }

    pub(crate) fn handle_control(&mut self) {
        let Some(queue) = self.control.as_ref().map(|c| c.queue.clone()) else { return };
        let requests: Vec<crate::control::Request> = queue.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
        for r in requests {
            let answer = self.control_call(&r.method, &r.params);
            let _ = r.reply.send(answer);
        }
    }

    fn control_call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        let need = match method {
            "status" => McpAccess::Read,
            "create_project" | "update_project" => McpAccess::Projects,
            _ => McpAccess::Control,
        };
        if self.settings.mcp_level() < need {
            return Err(format!("Localwi's AI access is \"{}\"; this needs \"{}\" (Preferences > AI (MCP)).", self.settings.mcp_level().key(), need.key()));
        }
        let t0 = Instant::now();
        let (result, done) = match self.control_action(method, params) {
            Ok((v, done)) => (Ok(v), done),
            Err(e) => (Err(e), None),
        };
        let messages: Vec<Value> = self.toasts.iter().filter(|t| t.born >= t0).map(|t| json!({"text": t.text, "error": t.error})).collect();
        if let Some(what) = done {
            self.add_log(format!("AI (MCP): {what}"));
            self.notify(crate::trf!("AI (MCP): {what}", what));
        }
        match result {
            Ok(mut v) => {
                if !messages.is_empty() {
                    v["messages"] = json!(messages);
                }
                Ok(v)
            }
            Err(e) => {
                let extra: Vec<&str> = messages.iter().filter_map(|m| m["text"].as_str()).collect();
                Err(if extra.is_empty() { e } else { format!("{e} {}", extra.join(" ")) })
            }
        }
    }

    fn control_action(&mut self, method: &str, params: &Value) -> Result<(Value, Option<String>), String> {
        match method {
            "status" => Ok((self.control_status(), None)),
            "start_service" | "stop_service" | "restart_service" => {
                let kind = service_param(params)?;
                let name = kind.def().name;
                if !self.installed(kind) {
                    return Err(format!("{name} isn't installed. The person can install a version on its page in Localwi."));
                }
                let verb = match method {
                    "start_service" => {
                        self.start_service(kind);
                        "started"
                    }
                    "stop_service" => {
                        self.stop_service(kind);
                        "stopped"
                    }
                    _ => {
                        self.restart_service(kind);
                        "restarted"
                    }
                };
                let pid = self.own_pid(kind);
                let wanted_running = method != "stop_service";
                if wanted_running && pid.is_none() {
                    let why = self.failed.get(&kind).cloned().unwrap_or_else(|| format!("{name} isn't running."));
                    return Err(why);
                }
                Ok((json!({"service": kind.def().key, "running": pid.is_some(), "pid": pid}), Some(format!("{name} {verb}"))))
            }
            "reload_nginx" => {
                let before = self.toasts.iter().filter(|t| t.error).count();
                self.apply_sites(false);
                if self.toasts.iter().filter(|t| t.error).count() > before {
                    return Err("The configuration wasn't applied.".into());
                }
                let running = self.own_pid(ServiceKind::Nginx).is_some();
                Ok((json!({"applied": true, "nginx_running": running}), Some("Nginx configuration applied".into())))
            }
            "start_project" | "stop_project" => {
                let wanted = params.get("project").and_then(Value::as_str).unwrap_or("");
                let idx = self.site_index(wanted)?;
                let name = self.sites[idx].name.clone();
                if method == "stop_project" {
                    self.stop_project(&name);
                    return Ok((json!({"project": name, "processes": []}), Some(format!("project \"{name}\" stopped"))));
                }
                let site = self.sites[idx].clone();
                if site.run_list().is_empty() {
                    let why = if site.use_procfile && site.procfile_text().is_some() && !site.procfile_allowed() {
                        "Its Procfile hasn't been allowed (or changed since). The person allows it in the project's settings in Localwi."
                    } else {
                        "It has no processes to run (Node command, Procfile or extra processes)."
                    };
                    return Err(format!("\"{name}\" wasn't started. {why}"));
                }
                self.start_project(idx, false);
                let procs: Vec<Value> = self.project_procs(&name).into_iter().map(|(k, pid)| json!({"key": k, "pid": pid})).collect();
                if procs.is_empty() {
                    return Err(format!("\"{name}\" didn't start."));
                }
                Ok((json!({"project": name, "processes": procs}), Some(format!("project \"{name}\" started"))))
            }
            "set_xdebug" => {
                let on = params.get("on").and_then(Value::as_bool).ok_or("Give `on`: true or false.")?;
                if self.settings.xdebug != on {
                    self.settings.xdebug = on;
                    self.save_settings();
                    self.apply_sites(false);
                }
                let pools: Vec<Value> = self.xdebug_pools().into_iter().map(|(p, f)| json!({"php": crate::services::short_version(&f), "port": p})).collect();
                Ok((
                    json!({"xdebug_requests": on, "pools": pools, "ide_port": self.settings.xdebug_client_port}),
                    Some(if on { "Xdebug requests turned on".into() } else { "Xdebug requests turned off".into() }),
                ))
            }
            "create_project" => {
                let site = new_site_from(&self.settings, &self.sites, params)?;
                let mut list = self.sites.clone();
                list.push(site.clone());
                // Nginx must accept it first, as in the form.
                sites::check_nginx(&self.settings, &list).map_err(|e| format!("Not added: Nginx refuses this config. {}", e.describe()))?;
                let name = site.name.clone();
                self.sites.push(site);
                self.sites.sort_by_key(|s| s.name.to_lowercase());
                self.apply_sites(false);
                Ok((self.project_answer(&name), Some(format!("project \"{name}\" added"))))
            }
            "update_project" => {
                let wanted = params.get("project").and_then(Value::as_str).unwrap_or("");
                let idx = self.site_index(wanted)?;
                let (site, changed) = updated_site(&self.settings, &self.sites, idx, params)?;
                let mut list = self.sites.clone();
                list[idx] = site.clone();
                sites::check_nginx(&self.settings, &list).map_err(|e| format!("Not changed: Nginx refuses this config. {}", e.describe()))?;
                let name = site.name.clone();
                self.sites[idx] = site;
                self.apply_sites(false);
                Ok((self.project_answer(&name), Some(format!("project \"{name}\" changed ({})", changed.join(", ")))))
            }
            _ => Err(format!("Unknown request \"{method}\".")),
        }
    }

    fn project_answer(&self, name: &str) -> Value {
        let Some(s) = self.sites.iter().find(|s| s.name == name) else { return json!({"project": name}) };
        json!({
            "project": s.name,
            "type": crate::mcp::tools::kind_key(s.kind),
            "url": s.has_address().then(|| s.url(&self.settings)),
            "aliases": s.alias_list(),
            "folder": s.root,
            "php": s.php_version,
            "ssl": s.ssl_on(&self.settings),
            "enabled": s.enabled,
            "hosts_file_up_to_date": self.hosts_up_to_date(),
        })
    }

    pub(crate) fn site_index(&self, wanted: &str) -> Result<usize, String> {
        let w = wanted.trim().to_lowercase();
        self.sites
            .iter()
            .position(|s| s.name.to_lowercase() == w)
            .or_else(|| self.sites.iter().position(|s| s.host.trim().to_lowercase() == w || s.alias_list().contains(&w)))
            .ok_or_else(|| format!("No project \"{wanted}\"."))
    }

    fn control_status(&mut self) -> Value {
        let mut services = Vec::new();
        for k in ALL_SERVICES {
            let pid = self.own_pid(k);
            services.push(json!({
                "service": k.def().key,
                "installed": self.installed(k),
                "running": pid.is_some(),
                "pid": pid,
                "other_program_on_port": pid.is_none() && self.port_busy(k),
                "failed": self.failed.get(&k),
            }));
        }
        let names: Vec<String> = self.sites.iter().map(|s| s.name.clone()).collect();
        let projects: Vec<Value> = names
            .into_iter()
            .filter_map(|n| {
                let procs = self.project_procs(&n);
                (!procs.is_empty())
                    .then(|| json!({"project": n, "processes": procs.into_iter().map(|(k, pid)| json!({"key": k, "pid": pid})).collect::<Vec<_>>()}))
            })
            .collect();
        json!({"pid": std::process::id(), "services": services, "running_projects": projects})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(tag: &str) -> (Settings, PathBuf) {
        let root = std::env::temp_dir().join(format!("localwi-mcp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for v in ["php-8.2.26-nts-Win32-vs16-x64", "php-8.4.12-nts-Win32-vs17-x64"] {
            let d = root.join("bin").join("php").join(v);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(crate::platform::exe_name("php-cgi")), "").unwrap();
        }
        let shop = root.join("My Shop");
        std::fs::create_dir_all(&shop).unwrap();
        std::fs::write(shop.join("artisan"), "").unwrap();
        (Settings::from_ini(root.clone(), &Default::default()), shop)
    }

    #[test]
    fn projects_from_requests() {
        let (settings, shop) = setup("create");
        let s = new_site_from(&settings, &[], &json!({"folder": shop.display().to_string(), "aliases": "api", "php_version": "8.2", "ssl": true})).unwrap();
        assert_eq!((s.name.as_str(), s.host.as_str(), s.kind), ("my-shop", "my-shop.test", SiteKind::Laravel));
        assert_eq!(s.alias_list(), ["api.my-shop.test"]);
        assert_eq!(s.php_version, "php-8.2.26-nts-Win32-vs16-x64");
        assert_eq!(s.ssl, SslMode::On);
        assert!(new_site_from(&settings, std::slice::from_ref(&s), &json!({"folder": shop.display().to_string()})).is_err());
        assert!(new_site_from(&settings, &[], &json!({"folder": "shop"})).unwrap_err().contains("absolute"));
        assert!(new_site_from(&settings, &[], &json!({"folder": shop.join("nope").display().to_string()})).unwrap_err().contains("not found"));
        assert!(new_site_from(&settings, &[], &json!({"folder": shop.display().to_string(), "php_version": "7.4"})).unwrap_err().contains("8.4.12"));
        assert!(new_site_from(&settings, &[], &json!({"folder": shop.display().to_string(), "type": "docker"})).is_err());

        let all = vec![s];
        let (u, changed) = updated_site(&settings, &all, 0, &json!({"php_version": "", "https_redirect": true, "aliases": "admin www.my-shop.test"})).unwrap();
        assert_eq!(u.php_version, "");
        assert!(u.https_redirect);
        assert_eq!(u.alias_list(), ["admin.my-shop.test", "www.my-shop.test"]);
        assert_eq!(changed, ["aliases", "PHP version", "https redirect"]);
        assert!(updated_site(&settings, &all, 0, &json!({})).unwrap_err().contains("Nothing to change"));
        let _ = std::fs::remove_dir_all(settings.root);
    }
}
