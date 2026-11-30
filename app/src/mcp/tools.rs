//! The MCP tools

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::services::{self, ServiceKind, ALL_SERVICES};
use crate::settings::{McpAccess, Settings};
use crate::sites::{self, Site, SiteKind};

pub struct Ctx {
    pub settings: Settings,
    pub sites: Vec<Site>,
}

impl Ctx {
    pub fn load() -> Ctx {
        Ctx { settings: Settings::load(), sites: sites::load() }
    }
}

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub level: McpAccess,
    pub schema: fn() -> Value,
    handler: fn(&Ctx, &Value) -> Result<Value, String>,
}

impl Tool {
    fn read_only(&self) -> bool {
        self.level == McpAccess::Read
    }

    fn definition(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": (self.schema)(),
            "annotations": {"title": self.title, "readOnlyHint": self.read_only(), "destructiveHint": false, "openWorldHint": false},
        })
    }
}

fn no_args() -> Value {
    json!({"type": "object", "properties": {}})
}

fn project_arg() -> Value {
    json!({"type": "object", "properties": {"project": {"type": "string", "description": "Project name or address (as in list_projects)"}}, "required": ["project"]})
}

pub const TOOLS: &[Tool] = &[
    Tool {
        name: "localwi_status",
        title: "Localwi status",
        description: "Services (installed version, ports, whether each listens), whether the hosts file and the local certificate authority are set up, Xdebug, and the AI access level.",
        level: McpAccess::Read,
        schema: no_args,
        handler: status,
    },
    Tool {
        name: "list_projects",
        title: "List projects",
        description: "Every project Localwi serves: name, type, local URL, aliases, folder, PHP version, SSL. Match `folder` with your working directory to find the current project.",
        level: McpAccess::Read,
        schema: no_args,
        handler: list_projects,
    },
    Tool {
        name: "get_project",
        title: "Project details",
        description: "One project: addresses, folder, PHP version, environment variable names (not values), processes, scheduled tasks, log files and git state.",
        level: McpAccess::Read,
        schema: project_arg,
        handler: get_project,
    },
    Tool {
        name: "read_log",
        title: "Read a log",
        description: "The end of a log: a project's (requests, Nginx errors, PHP errors, processes, cron) or a service's (nginx, php, mysql, postgresql, redis...). Without `file`, the first one listed. Use `contains` to keep only matching lines.",
        level: McpAccess::Read,
        schema: || {
            json!({"type": "object", "properties": {
                "source": {"type": "string", "description": "A project name, or a service: nginx, php, mysql, postgresql, mongodb, redis, memcached, mailpit, rustfs"},
                "file": {"type": "string", "description": "Part of the log file name, as listed in `files` (e.g. \"error\", \"php-\", \"access\")"},
                "lines": {"type": "integer", "minimum": 1, "maximum": 1000, "default": 100},
                "contains": {"type": "string", "description": "Only lines containing this text (case-insensitive)"}
            }, "required": ["source"]})
        },
        handler: read_log,
    },
    Tool {
        name: "recent_requests",
        title: "Recent requests",
        description: "A project's latest HTTP requests from its access log, newest first: method, path, status, total time and PHP/app time in ms. Filter by status (e.g. 500) or slow requests.",
        level: McpAccess::Read,
        schema: || {
            json!({"type": "object", "properties": {
                "project": {"type": "string"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 500, "default": 30},
                "min_status": {"type": "integer", "description": "Only status codes at or above this (400: client and server errors)"},
                "slow_ms": {"type": "integer", "description": "Only requests that took at least this many milliseconds"}
            }, "required": ["project"]})
        },
        handler: recent_requests,
    },
    Tool {
        name: "list_php_versions",
        title: "PHP versions",
        description: "Installed PHP versions: which is active, which projects use each, and whether Xdebug is installed.",
        level: McpAccess::Read,
        schema: no_args,
        handler: list_php_versions,
    },
    // ------------------------------------------------ control
    Tool {
        name: "start_service",
        title: "Start a service",
        description: "Start a Localwi service (nginx, php, mysql, postgresql, mongodb, redis, memcached, mailpit, rustfs). Opens Localwi in the tray if it isn't open.",
        level: McpAccess::Control,
        schema: service_arg,
        handler: start_service,
    },
    Tool {
        name: "stop_service",
        title: "Stop a service",
        description: "Stop a Localwi service.",
        level: McpAccess::Control,
        schema: service_arg,
        handler: stop_service,
    },
    Tool {
        name: "restart_service",
        title: "Restart a service",
        description: "Restart a Localwi service, e.g. after changing its config, or PHP after changing php.ini.",
        level: McpAccess::Control,
        schema: service_arg,
        handler: restart_service,
    },
    Tool {
        name: "reload_nginx",
        title: "Apply the web server config",
        description: "Write every project's Nginx config, check it with nginx -t and reload Nginx (a broken config is never applied). Also updates the hosts file and the PHP versions in use.",
        level: McpAccess::Control,
        schema: no_args,
        handler: reload_nginx,
    },
    Tool {
        name: "start_project",
        title: "Start a project's processes",
        description: "Start a project's processes: its Node command, its Procfile (only when the person allowed it in Localwi) and its extra processes (queue workers, watchers).",
        level: McpAccess::Control,
        schema: project_arg,
        handler: start_project,
    },
    Tool {
        name: "stop_project",
        title: "Stop a project's processes",
        description: "Stop every process of a project.",
        level: McpAccess::Control,
        schema: project_arg,
        handler: stop_project,
    },
    Tool {
        name: "set_xdebug",
        title: "Xdebug requests on or off",
        description: "Turn on or off sending requests with an Xdebug trigger (?XDEBUG_TRIGGER=1, XDEBUG_SESSION cookie) to a PHP with Xdebug. The IDE listens on the port returned.",
        level: McpAccess::Control,
        schema: || json!({"type": "object", "properties": {"on": {"type": "boolean"}}, "required": ["on"]}),
        handler: set_xdebug,
    },
    Tool {
        name: "get_connection_info",
        title: "Connection details",
        description: "How to connect to a service from an app: host, port, user, password and .env lines (mysql, postgresql, mongodb, redis, memcached, mailpit, rustfs).",
        level: McpAccess::Control,
        schema: service_arg,
        handler: connection_info,
    },
    // ------------------------------------------------ projects
    Tool {
        name: "create_project",
        title: "Add a project",
        description: "Serve a folder at a local address (by default <folder name>.test). The type is detected from the folder (WordPress, Laravel, PHP, Node, static) unless given. Nginx's test must pass first; Windows may ask the person before the hosts file changes.",
        level: McpAccess::Projects,
        schema: || {
            json!({"type": "object", "properties": {
                "folder": {"type": "string", "description": "Absolute path of the project's folder"},
                "name": {"type": "string", "description": "Letters, numbers, - . _ (default: the folder's name)"},
                "type": {"type": "string", "enum": ["static", "php", "wordpress", "laravel", "node"]},
                "host": {"type": "string", "description": "Address, e.g. shop.test (default from Localwi's address format)"},
                "aliases": {"type": "string", "description": "Other addresses, space separated; a name without a dot is a subdomain (api -> api.shop.test)"},
                "php_version": {"type": "string", "description": "e.g. 8.3 (default: the active version)"},
                "ssl": {"type": "boolean", "description": "HTTPS with Localwi's local certificate authority"}
            }, "required": ["folder"]})
        },
        handler: create_project,
    },
    Tool {
        name: "update_project",
        title: "Change a project",
        description: "Change a project's aliases, PHP version, SSL, http-to-https redirect, or turn it on or off. Other settings are changed in Localwi.",
        level: McpAccess::Projects,
        schema: || {
            json!({"type": "object", "properties": {
                "project": {"type": "string"},
                "aliases": {"type": "string", "description": "Replaces the aliases (empty: none)"},
                "php_version": {"type": "string", "description": "e.g. 8.4; empty: the active version"},
                "ssl": {"type": "boolean"},
                "https_redirect": {"type": "boolean"},
                "enabled": {"type": "boolean"}
            }, "required": ["project"]})
        },
        handler: update_project,
    },
];

fn service_arg() -> Value {
    let keys: Vec<&str> = ALL_SERVICES.iter().map(|k| k.def().key).collect();
    json!({"type": "object", "properties": {"service": {"type": "string", "enum": keys}}, "required": ["service"]})
}

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.name == name)
}

pub fn list(access: McpAccess) -> Vec<Value> {
    if access == McpAccess::Off {
        return Vec::new();
    }
    TOOLS.iter().filter(|t| t.level <= access).map(Tool::definition).collect()
}

pub fn call(ctx: &Ctx, tool: &Tool, args: &Value) -> Result<Value, String> {
    let access = ctx.settings.mcp_level();
    if access == McpAccess::Off {
        return Err("Localwi's AI tools are turned off. The person can turn them on in Localwi > Preferences > AI (MCP).".into());
    }
    if tool.level > access {
        return Err(format!(
            "{} needs the access level \"{}\" and Localwi is set to \"{}\". The person can change it in Localwi > Preferences > AI (MCP).",
            tool.name,
            tool.level.key(),
            access.key()
        ));
    }
    (tool.handler)(ctx, args)
}

// ---------------------------------------------------------------- helpers

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn int_arg(args: &Value, key: &str) -> Option<i64> {
    args.get(key).and_then(Value::as_i64)
}

pub fn kind_key(k: SiteKind) -> &'static str {
    match k {
        SiteKind::Static => "static",
        SiteKind::Php => "php",
        SiteKind::WordPress => "wordpress",
        SiteKind::Laravel => "laravel",
        SiteKind::NodeProxy => "node",
        SiteKind::Docker => "docker",
        SiteKind::Proxy => "proxy",
    }
}

pub fn service_by_key(key: &str) -> Option<ServiceKind> {
    ALL_SERVICES.into_iter().find(|k| k.def().key.eq_ignore_ascii_case(key.trim()))
}

pub fn find_site<'a>(ctx: &'a Ctx, wanted: &str) -> Result<&'a Site, String> {
    let w = wanted.trim().to_lowercase();
    ctx.sites
        .iter()
        .find(|s| s.name.to_lowercase() == w)
        .or_else(|| ctx.sites.iter().find(|s| s.host.trim().to_lowercase() == w || s.alias_list().contains(&w)))
        .ok_or_else(|| format!("No project \"{wanted}\". list_projects shows them."))
}

fn site_php(ctx: &Ctx, s: &Site) -> Option<String> {
    if !s.kind.uses_php() {
        return None;
    }
    services::site_php_extra(&ctx.settings, s).or_else(|| services::current_version(&ctx.settings, ServiceKind::Php)).map(|v| services::short_version(&v))
}

fn project_brief(ctx: &Ctx, s: &Site) -> Value {
    json!({
        "name": s.name,
        "type": kind_key(s.kind),
        "url": s.has_address().then(|| s.url(&ctx.settings)),
        "aliases": s.alias_list(),
        "folder": s.root,
        "php": site_php(ctx, s),
        "ssl": s.ssl_on(&ctx.settings),
        "enabled": s.enabled,
        "group": s.group,
    })
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

// ---------------------------------------------------------------- control tools

fn via_app(method: &str, params: Value) -> Result<Value, String> {
    crate::control::ensure_open()?;
    crate::control::request(method, params)
}

fn service_params(args: &Value) -> Result<Value, String> {
    let key = str_arg(args, "service").ok_or("Give `service`.")?;
    let k = service_by_key(key).ok_or_else(|| format!("Unknown service \"{key}\"."))?;
    Ok(json!({"service": k.def().key}))
}

fn start_service(_: &Ctx, args: &Value) -> Result<Value, String> {
    via_app("start_service", service_params(args)?)
}

fn stop_service(_: &Ctx, args: &Value) -> Result<Value, String> {
    via_app("stop_service", service_params(args)?)
}

fn restart_service(_: &Ctx, args: &Value) -> Result<Value, String> {
    via_app("restart_service", service_params(args)?)
}

fn reload_nginx(_: &Ctx, _: &Value) -> Result<Value, String> {
    via_app("reload_nginx", json!({}))
}

fn project_params(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let s = find_site(ctx, str_arg(args, "project").ok_or("Give `project`.")?)?;
    Ok(json!({"project": s.name}))
}

fn start_project(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    via_app("start_project", project_params(ctx, args)?)
}

fn stop_project(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    via_app("stop_project", project_params(ctx, args)?)
}

fn set_xdebug(_: &Ctx, args: &Value) -> Result<Value, String> {
    let on = args.get("on").and_then(Value::as_bool).ok_or("Give `on`: true or false.")?;
    via_app("set_xdebug", json!({"on": on}))
}

fn create_project(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    crate::control_app::new_site_from(&ctx.settings, &ctx.sites, args)?;
    via_app("create_project", args.clone())
}

fn update_project(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let s = find_site(ctx, str_arg(args, "project").ok_or("Give `project`.")?)?;
    let mut params = args.clone();
    params["project"] = json!(s.name);
    via_app("update_project", params)
}

fn connection_info(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let key = str_arg(args, "service").ok_or("Give `service`.")?;
    let k = service_by_key(key).ok_or_else(|| format!("Unknown service \"{key}\"."))?;
    let s = &ctx.settings;
    let port = s.services[&k].port;
    let host = "127.0.0.1";
    let v = match k {
        ServiceKind::MySql | ServiceKind::PostgreSql => {
            let (user, scheme, conn) = if k == ServiceKind::MySql { ("root", "mysql", "mysql") } else { ("postgres", "postgresql", "pgsql") };
            let p = services::db_password_for(s, k).unwrap_or_default();
            let auth = if p.is_empty() { user.to_string() } else { format!("{user}:{p}") };
            json!({
                "host": host,
                "port": port,
                "user": user,
                "password": p,
                "url": format!("{scheme}://{auth}@{host}:{port}"),
                "env": format!("DB_CONNECTION={conn}\nDB_HOST={host}\nDB_PORT={port}\nDB_DATABASE=\nDB_USERNAME={user}\nDB_PASSWORD={p}\n"),
            })
        }
        ServiceKind::MongoDb => json!({"host": host, "port": port, "url": format!("mongodb://{host}:{port}")}),
        ServiceKind::Redis => {
            json!({"host": host, "port": port, "url": format!("redis://{host}:{port}"), "env": format!("REDIS_HOST={host}\nREDIS_PORT={port}\nREDIS_PASSWORD=null\n")})
        }
        ServiceKind::Memcached => json!({"host": host, "port": port, "env": format!("MEMCACHED_HOST={host}\nMEMCACHED_PORT={port}\n")}),
        ServiceKind::Mailpit => json!({
            "smtp_host": host,
            "smtp_port": port,
            "web": format!("http://{host}:{}", services::MAILPIT_WEB_PORT),
            "env": format!("MAIL_MAILER=smtp\nMAIL_HOST={host}\nMAIL_PORT={port}\nMAIL_USERNAME=null\nMAIL_PASSWORD=null\nMAIL_ENCRYPTION=null\n"),
        }),
        ServiceKind::RustFs => {
            json!({"endpoint": format!("http://{host}:{port}"), "env": format!("AWS_ENDPOINT=http://{host}:{port}\nAWS_USE_PATH_STYLE_ENDPOINT=true\n")})
        }
        ServiceKind::Nginx | ServiceKind::Php => {
            return Err(format!("{} isn't something apps connect to; list_projects gives the project URLs.", k.def().name));
        }
    };
    Ok(json!({"service": k.def().key, "installed": services::current_version(s, k).is_some(), "connection": v}))
}

// ---------------------------------------------------------------- read tools

fn status(ctx: &Ctx, _: &Value) -> Result<Value, String> {
    let s = &ctx.settings;
    let services: Vec<Value> = ALL_SERVICES
        .iter()
        .map(|&k| {
            let def = k.def();
            let sv = &s.services[&k];
            json!({
                "service": def.key,
                "name": def.name,
                "version": services::current_version(s, k).map(|v| services::short_version(&v)),
                "port": sv.port,
                "ssl_port": (def.has_ssl && sv.ssl_enabled).then_some(sv.ssl_port),
                "port_in_use": services::port_open(sv.port),
                "hidden": s.hidden_services.iter().any(|h| h == def.key),
            })
        })
        .collect();
    let hosts = std::fs::read_to_string(crate::platform::hosts_file()).unwrap_or_default();
    let live = crate::control::request("status", json!({})).ok();
    Ok(json!({
        "localwi_open": live.is_some(),
        "live": live,
        "services": services,
        "projects": ctx.sites.len(),
        "hosts_file_up_to_date": hosts_up_to_date(&hosts, &ctx.sites),
        "local_ca_trusted": crate::certs::ca_trusted(),
        "xdebug_requests": s.xdebug,
        "xdebug_ide_port": s.xdebug_client_port,
        "ai_access": s.mcp_level().key(),
    }))
}

fn hosts_up_to_date(hosts: &str, list: &[Site]) -> bool {
    match sites::current_hosts_block(hosts) {
        Some(b) => b == sites::hosts_block(list),
        None => sites::hosts_lines(list).is_empty(),
    }
}

fn list_projects(ctx: &Ctx, _: &Value) -> Result<Value, String> {
    Ok(json!({"projects": ctx.sites.iter().map(|s| project_brief(ctx, s)).collect::<Vec<_>>()}))
}

fn get_project(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let s = find_site(ctx, str_arg(args, "project").ok_or("Give `project`.")?)?;
    let mut v = project_brief(ctx, s);
    let procfile = s.procfile_text().is_some();
    v["comment"] = json!(s.comment);
    v["env_names"] = json!(s.env_vars().into_iter().map(|(k, _)| k).collect::<Vec<_>>());
    v["processes"] = json!(s.run_list().into_iter().map(|(key, label, command)| json!({"key": key, "name": label, "command": command})).collect::<Vec<_>>());
    v["procfile"] = json!({"present": procfile, "allowed": procfile && s.use_procfile && s.procfile_allowed()});
    v["cron"] = json!(s.cron.iter().map(|c| json!({"schedule": c.schedule, "command": c.command, "enabled": c.enabled})).collect::<Vec<_>>());
    v["logs"] = json!(sites::log_files(s).iter().map(|p| file_name(p)).collect::<Vec<_>>());
    let root = Path::new(&s.root);
    if root.join(".git").exists() {
        if let Some(bin) = crate::git::git_bin(&ctx.settings.root) {
            let g = crate::git::status(&bin, root);
            v["git"] = json!({
                "branch": g.branch,
                "head": g.head,
                "upstream": g.upstream,
                "ahead": g.ahead,
                "behind": g.behind,
                "changed_files": g.changes.len(),
                "changes": g.changes.iter().take(50).map(|(st, p)| format!("{st} {p}")).collect::<Vec<_>>(),
                "error": g.error,
            });
        }
    }
    Ok(v)
}

fn log_choices(ctx: &Ctx, source: &str) -> Result<(String, Vec<PathBuf>), String> {
    if let Some(k) = service_by_key(source) {
        let files: Vec<PathBuf> = services::log_files(&ctx.settings, k).into_iter().filter(|p| p.is_file()).collect();
        return Ok((k.def().key.to_string(), files));
    }
    let s = find_site(ctx, source).map_err(|_| format!("\"{source}\" is neither a project nor a service. list_projects shows the projects."))?;
    Ok((s.name.clone(), sites::log_files(s)))
}

fn read_log(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let source = str_arg(args, "source").ok_or("Give `source`: a project name or a service.")?;
    let (who, files) = log_choices(ctx, source)?;
    let names: Vec<String> = files.iter().map(|p| file_name(p)).collect();
    if files.is_empty() {
        return Err(format!("{who} has no log files yet."));
    }
    let path = match str_arg(args, "file") {
        Some(f) => {
            let f = f.to_lowercase();
            files
                .iter()
                .find(|p| file_name(p).to_lowercase() == f)
                .or_else(|| files.iter().find(|p| file_name(p).to_lowercase().contains(&f)))
                .ok_or_else(|| format!("{who} has no log matching \"{f}\". Its logs: {}", names.join(", ")))?
        }
        None => &files[0],
    };
    let lines = int_arg(args, "lines").unwrap_or(100).clamp(1, 1000) as usize;
    let filter = str_arg(args, "contains");
    let text = services::tail(path, if filter.is_some() { 20_000 } else { lines })?;
    let kept = last_lines(&text, lines, filter);
    Ok(json!({"source": who, "file": path.display().to_string(), "files": names, "lines": kept.len(), "text": kept.join("\n")}))
}

fn last_lines<'a>(text: &'a str, n: usize, filter: Option<&str>) -> Vec<&'a str> {
    let f = filter.map(str::to_lowercase);
    let mut kept: Vec<&str> = text.lines().filter(|l| f.as_ref().is_none_or(|f| l.to_lowercase().contains(f))).collect();
    let from = kept.len().saturating_sub(n);
    kept.drain(..from);
    kept
}

fn recent_requests(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let s = find_site(ctx, str_arg(args, "project").ok_or("Give `project`.")?)?;
    if !s.has_address() {
        return Err(format!("{} has no address, so no requests.", s.name));
    }
    let log = sites::access_log(s);
    let text = services::tail(&log, 5000).map_err(|_| format!("{} has no requests yet ({} doesn't exist).", s.name, log.display()))?;
    let mut v = requests_from(&text, args);
    v["project"] = json!(s.name);
    Ok(v)
}

fn requests_from(text: &str, args: &Value) -> Value {
    let limit = int_arg(args, "limit").unwrap_or(30).clamp(1, 500) as usize;
    let min_status = int_arg(args, "min_status").unwrap_or(0);
    let slow = int_arg(args, "slow_ms").unwrap_or(0) as f32 / 1000.0;
    let all: Vec<sites::AccessLine> = text.lines().filter_map(sites::parse_access_line).collect();
    let errors = all.iter().filter(|r| r.status >= 500).count();
    let rows: Vec<Value> = all
        .iter()
        .rev()
        .filter(|r| i64::from(r.status) >= min_status && r.rt >= slow)
        .take(limit)
        .map(|r| {
            json!({
                "time": r.time,
                "method": r.method,
                "path": r.path,
                "status": r.status,
                "bytes": r.bytes,
                "ms": (r.rt * 1000.0).round() as u64,
                "app_ms": r.ut.map(|u| (u * 1000.0).round() as u64),
            })
        })
        .collect();
    json!({"read": all.len(), "server_errors": errors, "requests": rows})
}

fn list_php_versions(ctx: &Ctx, _: &Value) -> Result<Value, String> {
    let s = &ctx.settings;
    let active = services::current_version(s, ServiceKind::Php);
    let versions: Vec<Value> = services::versions(s, ServiceKind::Php)
        .into_iter()
        .map(|v| {
            let is_active = active.as_deref() == Some(v.as_str());
            let projects: Vec<&str> = ctx
                .sites
                .iter()
                .filter(|p| p.kind.uses_php())
                .filter(|p| match services::site_php_extra(s, p) {
                    Some(f) => f == v,
                    None => is_active,
                })
                .map(|p| p.name.as_str())
                .collect();
            json!({
                "folder": v,
                "version": services::short_version(&v),
                "active": is_active,
                "xdebug_installed": services::xdebug_path(s, &v).is_some(),
                "projects": projects,
            })
        })
        .collect();
    Ok(json!({"versions": versions, "xdebug_requests": s.xdebug}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> (Ctx, PathBuf, String) {
        let root = std::env::temp_dir().join(format!("localwi-mcp-tools-{}", std::process::id()));
        let _ = fs::create_dir_all(&root);
        let mut settings = Settings::from_ini(root.clone(), &Default::default());
        settings.mcp_access = McpAccess::Read;
        let name = format!("mcptest{}", std::process::id());
        let site =
            Site { name: name.clone(), host: format!("{name}.test"), aliases: "api".into(), root: root.display().to_string(), ..Site::new_default(&settings) };
        (Ctx { settings, sites: vec![site] }, root, name)
    }

    #[test]
    fn projects_are_found_by_name_address_or_alias() {
        let (ctx, _, name) = fixture();
        let r = list_projects(&ctx, &json!({})).unwrap();
        assert_eq!(r["projects"][0]["name"], name.as_str());
        assert_eq!(r["projects"][0]["url"], format!("http://{name}.test"));
        assert_eq!(r["projects"][0]["aliases"][0], format!("api.{name}.test"));
        assert!(find_site(&ctx, &format!("API.{name}.test")).is_ok());
        assert!(find_site(&ctx, "nope").unwrap_err().contains("list_projects"));
        let d = get_project(&ctx, &json!({"project": name})).unwrap();
        assert_eq!(d["type"], "php");
        assert!(d["env_names"].as_array().unwrap().is_empty());
    }

    #[test]
    fn log_lines_and_requests() {
        let log = "[x] PHP Notice: a\n[x] PHP Fatal error: boom in /app/index.php:3\n[x] PHP Notice: b\n";
        assert_eq!(last_lines(log, 10, Some("FATAL")), ["[x] PHP Fatal error: boom in /app/index.php:3"]);
        assert_eq!(last_lines(log, 2, None), ["[x] PHP Fatal error: boom in /app/index.php:3", "[x] PHP Notice: b"]);
        assert_eq!(last_lines(log, 1, Some("notice")), ["[x] PHP Notice: b"]);

        let access = "127.0.0.1 - [28/Nov/2026:10:00:00 -0300] \"GET / HTTP/1.1\" 200 512 rt=0.010 ut=0.008\n\
             127.0.0.1 - [28/Nov/2026:10:00:01 -0300] \"POST /checkout HTTP/1.1\" 500 90 rt=1.500 ut=1.490\n\
             127.0.0.1 - [28/Nov/2026:10:00:02 -0300] \"GET /app.css HTTP/1.1\" 404 0 rt=0.001 ut=-\n";
        let r = requests_from(access, &json!({}));
        assert_eq!(r["read"], 3);
        assert_eq!(r["server_errors"], 1);
        assert_eq!(r["requests"][0]["path"], "/app.css", "newest first");
        let r = requests_from(access, &json!({"min_status": 500}));
        assert_eq!(r["requests"].as_array().unwrap().len(), 1);
        assert_eq!(r["requests"][0]["ms"], 1500);
        assert_eq!(r["requests"][0]["app_ms"], 1490);
        let r = requests_from(access, &json!({"slow_ms": 1000, "limit": 5}));
        assert_eq!(r["requests"][0]["path"], "/checkout");
        assert_eq!(requests_from(access, &json!({"limit": 1}))["requests"].as_array().unwrap().len(), 1);
    }
}
