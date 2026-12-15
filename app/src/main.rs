#![windows_subsystem = "windows"]

mod acl;
mod backup;
mod catalog;
mod certs;
mod control;
mod control_app;
mod cron;
mod docker;
mod git;
mod i18n;
mod icons;
mod instance;
mod markdown;
mod mcp;
mod modules;
mod pages;
mod pages_mcp;
mod pages_modules;
mod pages_php_ext;
mod pages_security;
mod pages_versions;
mod pages_xdebug;
mod platform;
mod procfile;
mod recovery;
mod selftest;
mod services;
mod settings;
mod shims;
mod sites;
mod tools;
mod tray;
mod tunnel;
mod ui;
#[cfg(windows)]
mod unprivileged;
mod updater;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Mutex};

/// None idle, Some(None) running, Some(Some(r)) done.
type BgJob<T> = Arc<Mutex<Option<Option<Result<T, String>>>>>;
/// (project, result) of a Fetch/Pull/Clone.
type GitResult = (String, Result<String, String>);
/// (service, version folder, result) of a version removal.
type RemoveResult = (ServiceKind, String, Result<String, String>);
type StopTask = (String, Box<dyn FnOnce() + Send>);

struct Shutdown {
    worker: std::thread::JoinHandle<()>,
    progress: Arc<Mutex<(usize, String)>>,
    total: usize,
}
use std::time::{Duration, Instant};

use eframe::egui;
use services::{ServiceKind, ALL_SERVICES, STOP_ORDER};
use settings::Settings;
use sites::{Site, SiteKind};
use tray::{Tray, TrayAction};

const APP_NAME: &str = "Localwi";

fn main() -> eframe::Result<()> {
    // macOS: an app opened from Finder has a short PATH; add Homebrew's, Nix's and ~/.local's.
    #[cfg(unix)]
    platform::prepare_env();
    let args: Vec<String> = std::env::args().collect();
    #[cfg(windows)]
    if let [_, flag, exe, ..] = args.as_slice() {
        if flag == unprivileged::ARG {
            std::process::exit(unprivileged::run(exe));
        }
    }
    // Started by the updater: wait for the old version to stop its services so their ports are free.
    if let Some(pid) = args.iter().position(|a| a == updater::AFTER_UPDATE).and_then(|i| args.get(i + 1)).and_then(|p| p.parse::<u32>().ok()) {
        updater::wait_for_exit(pid, std::time::Duration::from_secs(30));
        updater::wait_for_old_exe(std::time::Duration::from_secs(30));
    }
    // Elevated by the Hosts file page's Save: write the whole hosts file from <file>.
    if let Some(i) = args.iter().position(|a| a == "--write-hosts-file") {
        let code = match args.get(i + 1).map(std::fs::read_to_string) {
            Some(Ok(text)) if !sites::valid_hosts_file(&text) => 4,
            Some(Ok(text)) => {
                if std::fs::write(platform::hosts_file(), text).is_ok() {
                    0
                } else {
                    2
                }
            }
            _ => 3,
        };
        std::process::exit(code);
    }
    // Elevated by "Update hosts file": merge the block from <file> into the hosts file.
    if let Some(i) = args.iter().position(|a| a == "--write-hosts") {
        let code = match args.get(i + 1).map(std::fs::read_to_string) {
            Some(Ok(block)) if !sites::valid_hosts_block(&block) => 4,
            Some(Ok(block)) => {
                let path = platform::hosts_file();
                let existing = std::fs::read_to_string(&path).unwrap_or_default();
                if std::fs::write(&path, sites::merge_hosts(&existing, block.trim_end())).is_ok() {
                    0
                } else {
                    2
                }
            }
            _ => 3,
        };
        std::process::exit(code);
    }
    // CI: install, start, check and stop every service in a scratch folder, no window.
    // Started by an AI client: MCP on stdio, no window.
    if args.iter().any(|a| a == "--mcp") {
        std::process::exit(mcp::run());
    }
    if let Some(i) = args.iter().position(|a| a == "--selftest") {
        std::process::exit(selftest::run(&args[i + 1..]));
    }
    let screenshot = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1)).map(PathBuf::from);

    let _lock = if screenshot.is_some() {
        None
    } else {
        let wait = Duration::from_secs(if args.iter().any(|a| a == updater::AFTER_UPDATE) { 60 } else { 0 });
        match instance::acquire(wait) {
            Ok(Some(lock)) => Some(lock),
            Ok(None) => {
                if !args.iter().any(|a| a == "--background") && !instance::show_running(Duration::from_secs(5)) {
                    i18n::set(&Settings::load().language);
                    rfd::MessageDialog::new().set_title(APP_NAME).set_description(i18n::tr("Localwi is already open.")).show();
                }
                return Ok(());
            }
            // Never keep Localwi from opening because of the lock file itself.
            Err(e) => {
                eprintln!("instance lock: {e}");
                None
            }
        }
    };

    let icon = icons::egui_icon(tray::Status::Stopped);
    let mut viewport =
        egui::ViewportBuilder::default().with_title(APP_NAME).with_icon(Arc::new(icon)).with_inner_size([1320.0, 760.0]).with_min_inner_size([1120.0, 600.0]);
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
        // LOCALWI_WIDTH=<points>: a narrower window, to check horizontal scrolling.
        if let Some(w) = std::env::var("LOCALWI_WIDTH").ok().and_then(|v| v.parse::<f32>().ok()) {
            viewport = viewport.with_min_inner_size([w, 600.0]).with_inner_size([w, 760.0]);
        }
    }
    let options = eframe::NativeOptions { viewport, run_and_return: true, ..Default::default() };
    eframe::run_native(APP_NAME, options, Box::new(move |cc| Ok(Box::new(App::new(cc, screenshot)))))
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum Page {
    Overview,
    Service(ServiceKind),
    Procfile,
    Cron,
    SiteEdit,
    Hosts,
    Activity,
    Preferences,
    Module(modules::ModuleKind),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KillTarget {
    Service(ServiceKind),
    Project(usize),
}

#[derive(PartialEq, Clone, Copy)]
enum SvcTab {
    Versions,
    Config,
    Logs,
}

#[derive(PartialEq, Clone, Copy)]
enum PrefTab {
    General,
    Services,
    Folders,
    Tools,
    Ai,
    Updates,
}

/// A toast: bottom right, closes by itself or on click.
struct Toast {
    text: String,
    error: bool,
    /// Pushed forward while hovered.
    born: Instant,
}

/// The line being edited on the Procfile or Scheduled tasks page; `line` None adds one.
#[derive(Clone, Default)]
struct LineForm {
    line: Option<usize>,
    /// Procfile: program name. Scheduled tasks: schedule.
    a: String,
    /// Procfile: includes pwd=, env_file= and VAR= words.
    b: String,
    autorun: bool,
    error: Option<String>,
    initial: Option<String>,
}

struct SiteEditor {
    site: Site,
    editing: Option<usize>,
    host_auto: bool,
    customize: bool,
    conf_text: String,
    rewrite_text: String,
    prev_kind: SiteKind,
    port_text: String,
    ssl_port_text: String,
    app_port_text: String,
    /// Repository to clone into the projects folder.
    clone_url: String,
    error: Option<String>,
    back: Page,
    /// Hash of the last edit and its time: checked with Nginx once editing pauses.
    edit_key: u64,
    edited_at: Instant,
    check: Arc<Mutex<NginxCheck>>,
    initial: Option<String>,
}

/// Background `nginx -t` of the edited config.
#[derive(Clone, Debug, Default)]
struct NginxCheck {
    running: bool,
    for_key: u64,
    result: Option<Result<(), sites::NginxError>>,
}

/// A page change run once the open page's edits are saved or discarded.
type PageChange = Box<dyn FnOnce(&mut App)>;

struct ConfigEditor {
    kind: ServiceKind,
    path: Option<PathBuf>,
    text: String,
    saved: String,
    message: Option<String>,
}

struct LogView {
    path: PathBuf,
    text: String,
}

struct ImportState {
    staged: backup::Staged,
    conflicts: backup::Conflicts,
    with_prefs: bool,
    with_files: bool,
}

struct App {
    settings: Settings,
    sites: Vec<Site>,
    /// sites::module_sites(), rebuilt when a module page draws or starts work.
    msites: Vec<Site>,
    children: HashMap<ServiceKind, recovery::ManagedChild>,
    /// "project::key" for projects, "localwi::name" for the install's Procfile.
    apps: HashMap<String, Child>,
    scheduler: cron::Scheduler,
    catalog: catalog::Shared,
    control: Option<control::Channel>,
    installs: catalog::Installs,
    installs_reported: HashSet<String>,
    /// Waiting for the confirmation dialog.
    confirm_remove: Option<(ServiceKind, String)>,
    confirm_remove_tool: Option<tools::Tool>,
    removing: HashSet<(ServiceKind, String)>,
    remove_jobs: Arc<Mutex<Vec<RemoveResult>>>,
    updater: updater::Shared,
    localwi_procs: (Vec<procfile::Proc>, Vec<String>),
    failed: HashMap<ServiceKind, String>,
    probe_ports: Arc<Mutex<Vec<(ServiceKind, u16)>>>,
    probe_result: Arc<Mutex<HashMap<ServiceKind, bool>>>,
    toasts: Vec<Toast>,
    log: Vec<String>,
    page: Page,
    closed_groups: HashSet<&'static str>,
    flyout: Option<(&'static str, egui::Rect, Instant)>,
    /// Collapsed folders in the projects column (lowercase).
    closed_folders: HashSet<String>,
    /// (name, new name typed)
    folder_rename: Option<(String, String)>,
    svc_tab: SvcTab,
    config: Option<ConfigEditor>,
    log_view: Option<LogView>,
    project_log: Option<(String, LogView)>,
    /// Reload every 2 s (tail), and the path filter.
    log_follow: bool,
    log_filter: String,
    log_pinned: bool,
    /// The main window's current icon, reused by the windows opened beside it.
    window_icon: Arc<egui::IconData>,
    import: Option<ImportState>,
    port_edit: HashMap<ServiceKind, (String, String)>,
    site_filter: String,
    confirm_delete: Option<usize>,
    confirm_kill: Option<KillTarget>,
    leave_to: Option<PageChange>,
    leave_saving: bool,
    save_request: bool,
    /// Whether Windows trusts the local CA; checked when the webservice page shows.
    ca_trusted: Option<bool>,
    /// Waiting for the Windows dialog: None idle, Some(None) waiting, Some(Some(r)) done.
    trust_job: BgJob<()>,
    /// Same states, for the elevated hosts file update.
    hosts_job: BgJob<()>,
    xdebug_job: BgJob<String>,
    xdebug_installing: String,
    php_ext_job: BgJob<String>,
    php_ext_installing: (String, String),
    php_ext_folder: Option<String>,
    /// None while reading.
    docker_ps: docker::Shared,
    docker_read: bool,
    /// Read in the background.
    git: git::Watcher,
    git_jobs: Arc<Mutex<Vec<GitResult>>>,
    /// None idle, Some(None) running, Some(Some(r)) done.
    clone_job: BgJob<PathBuf>,
    /// cloudflared, MinGit, WP-CLI.
    tool_jobs: tools::Jobs,
    tool_checks: Arc<Mutex<tools::ReleaseChecks>>,
    tunnels: HashMap<String, tunnel::Tunnel>,
    tunnels_checked: Instant,
    wp: modules::wordpress::Module,
    sec: modules::security::Module,
    /// Last hosts block Windows was asked to write, so it isn't asked twice.
    hosts_asked: Option<String>,
    /// Last guard_upstreams check.
    upstreams_checked: Instant,
    /// php-cgi for each extra PHP version projects use, by folder.
    php_extra: HashMap<String, recovery::ManagedChild>,
    /// Keyed by port and the PHP version spawned.
    php_workers: HashMap<u16, (String, recovery::ManagedChild)>,
    worker_retried: HashSet<u16>,
    worker_failed: HashSet<u16>,
    active_php_folder: Option<String>,
    /// Versions that failed or stopped on their own: not restarted until PHP or the projects
    /// are started or saved again.
    php_extra_failed: HashSet<String>,
    /// Shown as a toast.
    shims_note: Arc<Mutex<Option<Result<String, String>>>>,
    /// (pid, program)
    kill_plan: Vec<(u32, String)>,
    prefs: Option<Settings>,
    prefs_error: Option<String>,
    pref_tab: PrefTab,
    /// (text being edited, text as read)
    hosts_edit: Option<Result<(String, String), String>>,
    procfile_form: Option<LineForm>,
    cron_form: Option<LineForm>,
    editor: Option<SiteEditor>,
    screenshot: Option<PathBuf>,
    frame: u32,
    shot_requested: bool,
    first_frame: bool,
    tray: Option<Tray>,
    hwnd: Option<isize>,
    quitting: bool,
    shutdown: Option<Shutdown>,
    told_about_tray: bool,
    /// What the tray, window icon and side menu logo show.
    shown_status: Option<tray::Status>,
    /// "auto", "light" or "dark"; empty before the first frame.
    shown_theme: String,
    ctx: egui::Context,
}

fn window_hwnd(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let h = cc.window_handle().ok()?;
    match h.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
        _ => None,
    }
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>) -> Self {
        ui::install(&cc.egui_ctx);

        let settings = Settings::load();
        let mcp_on = settings.mcp_enabled;
        i18n::write_base();
        i18n::set(&settings.language);
        // LOCALWI_LANG=<code>: screenshots in another language, to check a translation.
        if screenshot.is_some() {
            if let Ok(l) = std::env::var("LOCALWI_LANG") {
                i18n::set(&l);
            }
        }
        let mut log = if screenshot.is_none() { recovery::recover() } else { Vec::new() };
        let probe_ports = Arc::new(Mutex::new(Self::ports_of(&settings)));
        let probe_result = Arc::new(Mutex::new(HashMap::new()));
        {
            let ports = probe_ports.clone();
            let result = probe_result.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || loop {
                let list = ports.lock().map(|l| l.clone()).unwrap_or_default();
                let mut found = HashMap::new();
                // One read of the listening ports for all services (Windows); no connections, so nothing
                // shows up in the servers' logs.
                #[cfg(windows)]
                {
                    let open = services::listening_ports();
                    for (k, p) in list {
                        found.insert(k, open.contains(&p));
                    }
                }
                #[cfg(not(windows))]
                for (k, p) in list {
                    found.insert(k, services::port_open(p));
                }
                if let Ok(mut r) = result.lock() {
                    *r = found;
                }
                ctx.request_repaint();
                std::thread::sleep(Duration::from_millis(1500));
            });
        }
        let hwnd = window_hwnd(cc);
        if screenshot.is_none() {
            if let Err(e) = instance::publish(hwnd) {
                log.push(format!("Opening Localwi again won't show this window: {e}"));
            }
        }
        let tray = if screenshot.is_none() {
            let installed: Vec<(ServiceKind, String)> = ALL_SERVICES
                .iter()
                .copied()
                .filter(|k| services::exe_path(&settings, *k).is_some() && !settings.is_hidden(*k))
                .map(|k| (k, k.def().name.to_string()))
                .collect();
            match Tray::create(&cc.egui_ctx, hwnd, APP_NAME, &installed) {
                Ok(t) => Some(t),
                Err(e) => {
                    log.push(format!("No tray icon: {e}"));
                    None
                }
            }
        } else {
            None
        };
        let git_watch = git::Watcher::start(settings.root.clone(), cc.egui_ctx.clone());
        let mut app = App {
            settings,
            sites: sites::load(),
            msites: Vec::new(),
            children: HashMap::new(),
            apps: HashMap::new(),
            scheduler: cron::start(cc.egui_ctx.clone()),
            catalog: if screenshot.is_some() { catalog::fixed() } else { catalog::start(cc.egui_ctx.clone()) },
            control: if screenshot.is_some() || !mcp_on { None } else { control::start(cc.egui_ctx.clone()) },
            installs: Arc::new(Mutex::new(HashMap::new())),
            installs_reported: HashSet::new(),
            confirm_remove: None,
            confirm_remove_tool: None,
            removing: HashSet::new(),
            remove_jobs: Default::default(),
            updater: updater::new(),
            localwi_procs: (Vec::new(), Vec::new()),
            failed: HashMap::new(),
            probe_ports,
            probe_result,
            toasts: Vec::new(),
            log,
            page: Page::Overview,
            closed_groups: HashSet::new(),
            flyout: None,
            closed_folders: HashSet::new(),
            folder_rename: None,
            svc_tab: SvcTab::Versions,
            config: None,
            log_view: None,
            project_log: None,
            log_follow: false,
            log_filter: String::new(),
            log_pinned: false,
            window_icon: Arc::new(icons::egui_icon(tray::Status::Stopped)),
            import: None,
            port_edit: HashMap::new(),
            site_filter: String::new(),
            confirm_delete: None,
            confirm_kill: None,
            leave_to: None,
            leave_saving: false,
            save_request: false,
            ca_trusted: None,
            trust_job: Default::default(),
            hosts_job: Default::default(),
            xdebug_job: Default::default(),
            xdebug_installing: String::new(),
            php_ext_job: Default::default(),
            php_ext_installing: Default::default(),
            php_ext_folder: None,
            docker_ps: Default::default(),
            docker_read: false,
            git: git_watch,
            git_jobs: Default::default(),
            clone_job: Default::default(),
            tool_jobs: Default::default(),
            tool_checks: Default::default(),
            tunnels: HashMap::new(),
            tunnels_checked: Instant::now(),
            wp: modules::wordpress::Module::load(),
            sec: modules::security::Module::load(),
            hosts_asked: None,
            upstreams_checked: Instant::now(),
            php_extra: HashMap::new(),
            php_workers: HashMap::new(),
            worker_retried: HashSet::new(),
            worker_failed: HashSet::new(),
            active_php_folder: None,
            php_extra_failed: HashSet::new(),
            shims_note: Arc::new(Mutex::new(None)),
            kill_plan: Vec::new(),
            prefs: None,
            prefs_error: None,
            pref_tab: PrefTab::General,
            hosts_edit: None,
            procfile_form: None,
            cron_form: None,
            editor: None,
            screenshot,
            frame: 0,
            shot_requested: false,
            first_frame: true,
            tray,
            hwnd,
            quitting: false,
            shutdown: None,
            told_about_tray: false,
            shown_status: None,
            shown_theme: String::new(),
            ctx: cc.egui_ctx.clone(),
        };
        app.add_log(format!("{APP_NAME} started. Install folder: {}", app.settings.root.display()));
        app.sync_shims(false);
        app.reload_localwi_procfile();
        app.rebuild_cron();
        app.watch_git();
        // Screenshots: LOCALWI_DEMO=1 shows sample projects (never saved).
        if app.screenshot.is_some() && std::env::var_os("LOCALWI_DEMO").is_some() {
            // A plain path, not the build folder's.
            let root = String::from(r"C:\www");
            let mk = |name: &str, kind: SiteKind, host: &str| {
                let mut s = Site::new_default(&app.settings);
                s.name = name.into();
                s.kind = kind;
                s.host = host.into();
                s.root = format!("{root}\\{name}");
                s
            };
            let mut shop = mk("shop", SiteKind::Laravel, "shop.local");
            shop.processes.push(sites::ProcEntry { name: "queue".into(), command: "php artisan queue:work".into() });
            shop.cron.push(sites::CronTask { schedule: "* * * * *".into(), command: "php artisan schedule:run".into(), enabled: true });
            let mut blog = mk("blog", SiteKind::WordPress, "blog.local");
            blog.aliases = "www.blog.local".into();
            let mut api = mk("api", SiteKind::NodeProxy, "api.local");
            api.command = "npm run dev".into();
            let mut docs = mk("docs", SiteKind::Static, "docs.local");
            docs.enabled = false;
            app.sites = vec![api, blog, docs, shop];
        }
        // Screenshots: LOCALWI_NOTICE=<text> shows a toast.
        if app.screenshot.is_some() {
            if let Ok(t) = std::env::var("LOCALWI_NOTICE") {
                app.toasts.push(Toast { text: t, error: false, born: Instant::now() });
            }
            match std::env::var("LOCALWI_SIDEBAR").as_deref() {
                Ok("collapsed") => app.settings.sidebar_collapsed = true,
                Ok("expanded") => app.settings.sidebar_collapsed = false,
                _ => {}
            }
            // LOCALWI_TAB=versions|config|logs picks a service page's tab (tools: Preferences tab).
            match std::env::var("LOCALWI_TAB").as_deref() {
                Ok("versions") => app.svc_tab = SvcTab::Versions,
                Ok("config") => app.svc_tab = SvcTab::Config,
                Ok("logs") => app.svc_tab = SvcTab::Logs,
                Ok("tools") => app.pref_tab = PrefTab::Tools,
                Ok("ai") => app.pref_tab = PrefTab::Ai,
                Ok("updates") => app.pref_tab = PrefTab::Updates,
                _ => {}
            }
        }
        // Screenshots: LOCALWI_PAGE=addsite|addproject|adddocker|edit:<name>|procfile|cron|hosts|activity|preferences|logs:<name>|<service key>
        if let Ok(p) = std::env::var("LOCALWI_PAGE") {
            match p.as_str() {
                "addsite" => app.open_editor(None, None),
                "addproject" => app.open_editor(None, Some(SiteKind::NodeProxy)),
                "adddocker" => app.open_editor(None, Some(SiteKind::Docker)),
                "addproxy" => app.open_editor(None, Some(SiteKind::Proxy)),
                p if p.starts_with("edit:") => {
                    if let Some(i) = app.sites.iter().position(|s| s.name == p[5..]) {
                        app.open_editor(Some(i), None);
                    }
                }
                p if p.starts_with("logs:") => {
                    if let Some(i) = app.sites.iter().position(|s| s.name == p[5..]) {
                        app.open_project_log(i);
                    }
                }
                "sites" | "projects" => app.page = Page::Overview,
                "procfile" => app.page = Page::Procfile,
                "cron" => app.page = Page::Cron,
                "hosts" => app.page = Page::Hosts,
                "activity" => app.page = Page::Activity,
                "preferences" => app.open_prefs(None),
                "wordpress" => app.page = Page::Module(modules::ModuleKind::WordPress),
                p if p == "security" || p.starts_with("security:") => {
                    use modules::security::Tab;
                    app.page = Page::Module(modules::ModuleKind::Security);
                    app.sec.tab = match p.strip_prefix("security:") {
                        Some("vulns") => Tab::Security,
                        Some("updates") => Tab::Updates,
                        Some("history") => Tab::History,
                        _ => Tab::Projects,
                    };
                }
                p if p.starts_with("wordpress:") => {
                    // wordpress:plugins|themes|history, wordpress:history:<site>:<run id>, or a site's details.
                    let rest = &p["wordpress:".len()..];
                    use modules::wordpress::Tab;
                    match rest.split_once(':').map_or((rest, ""), |(a, b)| (a, b)) {
                        ("core", _) => app.wp.tab = Tab::Core,
                        ("plugins", _) => app.wp.tab = Tab::Plugins,
                        ("themes", _) => app.wp.tab = Tab::Themes,
                        ("history", open) => {
                            app.wp.tab = Tab::History;
                            app.wp.open_run = open.split_once(':').map(|(s, id)| (s.to_string(), id.to_string()));
                        }
                        _ => app.wp.selected = Some(rest.to_string()),
                    }
                    if std::env::var("LOCALWI_WP_ALL").is_ok() {
                        app.wp.show_current = true;
                    }
                    app.page = Page::Module(modules::ModuleKind::WordPress);
                }
                other => {
                    if let Some(k) = ALL_SERVICES.iter().copied().find(|k| k.def().key == other) {
                        app.page = Page::Service(k);
                    }
                }
            }
        }
        app
    }

    fn ports_of(s: &Settings) -> Vec<(ServiceKind, u16)> {
        ALL_SERVICES.iter().map(|k| (*k, s.services[k].port)).collect()
    }

    fn add_log(&mut self, msg: impl Into<String>) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        // Time of day is enough; the log is per session.
        let secs = now % 86400;
        let stamp = format!("{:02}:{:02}:{:02} UTC", secs / 3600, (secs / 60) % 60, secs % 60);
        self.log.push(format!("{stamp}  {}", msg.into()));
        if self.log.len() > 1000 {
            self.log.remove(0);
        }
    }

    fn notify(&mut self, msg: impl Into<String>) {
        self.push_toast(i18n::tr(&msg.into()), false);
    }

    fn notify_error(&mut self, msg: impl Into<String>) {
        self.push_toast(i18n::tr(&msg.into()), true);
    }

    fn push_toast(&mut self, text: String, error: bool) {
        self.add_log(text.clone());
        // A repeated message (button pressed twice) shows once, as the newest.
        self.toasts.retain(|t| t.text != text);
        self.toasts.push(Toast { text, error, born: Instant::now() });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        self.ctx.request_repaint();
    }

    // ------------------------------------------------------------ service state

    fn own_pid(&mut self, kind: ServiceKind) -> Option<u32> {
        let alive = matches!(self.children.get_mut(&kind)?.try_wait(), Ok(None));
        if alive {
            self.children.get(&kind).map(|c| c.id())
        } else {
            self.children.remove(&kind);
            self.failed.insert(kind, crate::trf!("{name} stopped unexpectedly. Its Logs tab shows why.", name = kind.def().name));
            None
        }
    }

    /// Present in the install folder (bin\<service>\<version>)?
    fn installed(&self, kind: ServiceKind) -> bool {
        services::exe_path(&self.settings, kind).is_some()
    }

    fn installed_services(&self) -> Vec<ServiceKind> {
        ALL_SERVICES.iter().copied().filter(|k| self.installed(*k)).collect()
    }

    fn port_busy(&self, kind: ServiceKind) -> bool {
        self.probe_result.lock().ok().and_then(|r| r.get(&kind).copied()).unwrap_or(false)
    }

    fn is_running(&mut self, kind: ServiceKind) -> bool {
        self.own_pid(kind).is_some() || self.port_busy(kind)
    }

    fn health(&mut self, kind: ServiceKind) -> ui::Health {
        if self.own_pid(kind).is_some() {
            ui::Health::On
        } else if self.port_busy(kind) {
            ui::Health::Other
        } else if self.failed.contains_key(&kind) {
            ui::Health::Failed
        } else {
            ui::Health::Off
        }
    }

    /// Forgets the process once it ended.
    fn proc_alive(&mut self, key: &str) -> Option<u32> {
        let alive = matches!(self.apps.get_mut(key)?.try_wait(), Ok(None));
        if alive {
            self.apps.get(key).map(|c| c.id())
        } else {
            self.apps.remove(key);
            self.add_log(format!("Process {key} ended. Its log shows why."));
            None
        }
    }

    /// (key, pid)
    fn project_procs(&mut self, name: &str) -> Vec<(String, u32)> {
        let prefix = format!("{name}::");
        let keys: Vec<String> = self.apps.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
        let mut out = Vec::new();
        for k in keys {
            if let Some(pid) = self.proc_alive(&k) {
                out.push((k[prefix.len()..].to_string(), pid));
            }
        }
        out
    }

    fn project_running(&mut self, name: &str) -> bool {
        !self.project_procs(name).is_empty()
    }

    fn any_running(&mut self) -> bool {
        let keys: Vec<String> = self.apps.keys().cloned().collect();
        ALL_SERVICES.iter().any(|k| self.is_running(*k)) || keys.iter().any(|k| self.proc_alive(k).is_some())
    }

    fn running_count(&mut self) -> (usize, usize) {
        let enabled: Vec<ServiceKind> =
            ALL_SERVICES.iter().copied().filter(|k| self.settings.services[k].enabled && !self.settings.is_hidden(*k) && self.installed(*k)).collect();
        let up = enabled.iter().filter(|k| self.is_running(**k)).count();
        (up, enabled.len())
    }

    /// Red: a service failed. Yellow: a service Localwi started isn't answering yet, or only some
    /// Start all services run. Green: all run. Grey: nothing runs.
    fn tray_status(&mut self) -> (tray::Status, String) {
        let (up, total) = self.running_count();
        let names: Vec<String> = self.sites.iter().map(|s| s.name.clone()).collect();
        let apps_up = names.iter().filter(|n| self.project_running(n)).count();
        let failed = ALL_SERVICES.iter().any(|k| self.failed.contains_key(k) && !self.port_busy(*k));
        let starting = ALL_SERVICES.iter().any(|k| self.children.contains_key(k) && !self.port_busy(*k));
        let mut text = crate::trf!("{up} of {total} services running", up, total);
        if apps_up > 0 {
            text += &crate::trf!(", {apps_up} projects", apps_up);
        }
        let status = if failed {
            tray::Status::Error
        } else if starting {
            tray::Status::Starting
        } else if up == 0 && apps_up == 0 {
            tray::Status::Stopped
        } else if up >= total {
            tray::Status::Running
        } else {
            tray::Status::Starting
        };
        (status, text)
    }

    /// Show the status in the tray, the window/taskbar icon and the side menu.
    fn update_status(&mut self, ctx: &egui::Context) {
        let (status, text) = self.tray_status();
        if self.shown_status != Some(status) {
            self.shown_status = Some(status);
            self.window_icon = Arc::new(icons::egui_icon(status));
            ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(self.window_icon.clone())));
            if let Some(h) = self.hwnd {
                icons::set_taskbar_icon(h, status);
            }
        }
        if let Some(t) = &mut self.tray {
            t.set_status(status, &text, APP_NAME);
        }
    }

    /// Write Nginx's config and reload Nginx if we run it.
    fn apply_sites(&mut self, announce: bool) {
        if self.screenshot.is_some() {
            return;
        }
        if let Err(e) = sites::save(&self.sites) {
            self.notify_error(crate::trf!("Couldn't save the projects: {e}", e));
            return;
        }
        self.rebuild_cron();
        self.watch_git();
        // New or changed addresses go into the hosts file: directly when running as administrator,
        // otherwise Windows asks once (if cancelled, not again until the addresses change).
        let waiting = matches!(self.hosts_job.lock().map(|g| g.clone()), Ok(Some(None)));
        if !waiting && !self.hosts_up_to_date() {
            let block = self.hosts_text();
            // No addresses and no old block: don't ask Windows.
            let existing = std::fs::read_to_string(platform::hosts_file()).unwrap_or_default();
            let has_lines = block.lines().count() > 2;
            if (has_lines || sites::current_hosts_block(&existing).is_some()) && self.hosts_asked.as_deref() != Some(block.as_str()) {
                self.hosts_asked = Some(block);
                self.update_hosts(false);
            }
        }
        self.prepare_php_versions();
        self.php_extra_failed.clear();
        self.sync_php_versions();
        // Replaced only by a config Nginx accepts.
        match sites::apply_nginx(&self.settings, &self.sites) {
            Ok(n) => {
                if self.own_pid(ServiceKind::Nginx).is_some() {
                    match services::nginx_signal(&self.settings, "reload") {
                        Ok(()) => {
                            if announce {
                                self.notify(crate::trf!("Saved. Webservice (Nginx) reloaded with {n} addresses.", n));
                            }
                        }
                        Err(e) => self.notify_error(crate::trf!("Saved, but the webservice (Nginx) wasn't reloaded:\n{e}", e)),
                    }
                } else if announce {
                    self.notify(crate::trf!("Saved. {n} addresses will be served when the webservice starts.", n));
                }
            }
            Err(e) => self.notify_error(crate::trf!(
                "Not applied: the webservice (Nginx) refused the new config, so it keeps the previous one.\n{why}",
                why = e.describe()
            )),
        }
    }

    /// Import the zip: projects (merged) and, if chosen, preferences, the install's Procfile and
    /// its cron table.
    fn import_backup(&mut self, state: ImportState) {
        match backup::plan(&state.staged, &self.sites, state.conflicts, state.with_prefs, state.with_files) {
            Err(e) => self.notify_error(crate::trf!("Not imported: {e}", e)),
            Ok(plan) => {
                let mut notes = vec![crate::trf!("Imported: {what}.", what = plan.summary())];
                if !plan.missing_folders.is_empty() {
                    notes.push(crate::trf!("Folders not on this computer: {folders}.", folders = plan.missing_folders.join(", ")));
                }
                self.sites = plan.sites;
                if let Some(ini) = plan.ini {
                    let mut d = Settings::from_ini(self.settings.root.clone(), &ini);
                    // Kept from this computer: PHP version ports and PATH choices.
                    d.php_ports = self.settings.php_ports.clone();
                    for (k, sv) in d.services.iter_mut() {
                        sv.path_version = self.settings.services[k].path_version.clone();
                    }
                    let startup_changed = d.run_at_startup != self.settings.run_at_startup;
                    if d.language != self.settings.language {
                        crate::i18n::set(&d.language);
                    }
                    d.sidebar_collapsed = self.settings.sidebar_collapsed;
                    self.settings = d;
                    self.sync_control();
                    if startup_changed && self.screenshot.is_none() {
                        self.set_run_at_startup(self.settings.run_at_startup);
                    }
                    self.save_settings();
                    self.prefs = None;
                    notes.push(crate::i18n::trs("Preferences taken.").into());
                }
                if let Some(text) = plan.procfile {
                    let p = crate::procfile::localwi_procfile(&self.settings.root);
                    match std::fs::write(&p, text) {
                        Ok(()) => {
                            self.reload_localwi_procfile();
                            notes.push(crate::i18n::trs("Procfile taken.").into());
                        }
                        Err(e) => notes.push(crate::trf!("The Procfile couldn't be written: {e}", e)),
                    }
                }
                if let Some(text) = plan.cronical {
                    let p = crate::cron::cronical_file(&self.settings.root);
                    if let Some(dir) = p.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    match std::fs::write(&p, text) {
                        Ok(()) => notes.push(crate::i18n::trs("Cron table taken.").into()),
                        Err(e) => notes.push(crate::trf!("The cron table couldn't be written: {e}", e)),
                    }
                }
                self.apply_sites(false);
                self.notify(notes.join("\n"));
            }
        }
    }

    fn start_service(&mut self, kind: ServiceKind) {
        if self.own_pid(kind).is_some() {
            return;
        }
        let name = kind.def().name;
        if self.port_busy(kind) {
            let port = self.settings.services[&kind].port;
            if acl::port_listener_is_mine(port) {
                self.notify(crate::trf!("{name} is already running in another program (port {port} is in use).", name, port));
            } else {
                self.notify_error(crate::trf!(
                    "Port {port} ({name}) is taken by a program of another account or a system service. Stop it or give {name} another port.",
                    port,
                    name
                ));
            }
            return;
        }
        if kind == ServiceKind::Nginx {
            // Nginx sends PHP requests (cookies, form data) to the PHP port: never to someone else's program.
            let php = self.settings.services[&ServiceKind::Php].port;
            if self.own_pid(ServiceKind::Php).is_none() && self.port_busy(ServiceKind::Php) && !acl::port_listener_is_mine(php) {
                self.notify_error(crate::trf!(
                    "PHP port {php} is held by another account's program or a system service, so Nginx wasn't started. Give PHP another port.",
                    php
                ));
                return;
            }
            self.prepare_php_versions();
            if let Some(port) = self.foreign_php_port() {
                self.notify_error(crate::trf!("Nginx wasn't started: PHP port {port} is in use by another program.", port));
                return;
            }
            if let Err(e) = sites::apply_nginx(&self.settings, &self.sites) {
                // The projects' config is refused: start with the last working one, if any.
                if services::nginx_test(&self.settings).is_ok() {
                    self.notify_error(crate::trf!(
                        "The webservice (Nginx) refused the projects' current config, so it starts with the previous one. Fix it: {why}",
                        why = e.describe()
                    ));
                } else {
                    let msg = e.describe();
                    self.failed.insert(kind, msg.clone());
                    self.notify_error(crate::trf!("The webservice (Nginx) refused the config, so it wasn't started:\n{msg}", msg));
                    return;
                }
            }
        }
        // Extensions load from PHP's own ext folder, the usual ones on.
        if kind == ServiceKind::Php {
            if let Some(dir) = services::exe_path(&self.settings, kind).and_then(|e| e.parent().map(Path::to_path_buf)) {
                match services::ensure_php_ini(&dir) {
                    Ok(Some(note)) => self.notify(note),
                    Ok(None) => {}
                    Err(e) => self.notify_error(crate::trf!("PHP: {e}", e)),
                }
            }
        }
        // Database with no data folder (install failed, or deleted): create it or say why it can't
        // start. Speed settings go in after, once its config files exist.
        if let Some(missing) = services::missing_data_dir(&self.settings, kind) {
            let dir = services::version_dir(&self.settings, kind);
            let folder = services::current_version(&self.settings, kind).unwrap_or_default();
            let version = services::version_token(&folder).unwrap_or("").to_string();
            let made = match &dir {
                Some(d) => catalog::init_data(kind, d, &folder, &version, &self.settings.data_dir, self.settings.protect_databases),
                None => Err(crate::i18n::trs("it isn't installed").into()),
            };
            match made {
                Ok(note) if services::missing_data_dir(&self.settings, kind).is_none() => {
                    self.add_log(format!("{}:{note}", services::display_name(&self.settings, kind)));
                }
                Ok(_) => {}
                Err(e) => {
                    let msg = crate::trf!(
                        "{name} wasn't started: its data folder {folder} doesn't exist and couldn't be created ({e}).",
                        name = services::display_name(&self.settings, kind),
                        folder = missing.display(),
                        e
                    );
                    self.failed.insert(kind, msg.clone());
                    self.notify_error(msg);
                    return;
                }
            }
        }
        match services::ensure_performance_config(&self.settings, kind) {
            Ok(Some(note)) => self.add_log(note),
            Ok(None) => {}
            Err(e) => self.add_log(format!("Settings for speed weren't added: {e}")),
        }
        match services::start(&self.settings, kind) {
            Ok(child) => {
                self.add_log(format!("{name} started (PID {})", child.id()));
                self.failed.remove(&kind);
                self.children.insert(kind, child);
                if kind == ServiceKind::Php {
                    self.active_php_folder = services::current_version(&self.settings, kind);
                    self.worker_retried.clear();
                    // The extra PHP versions projects use start with it.
                    self.prepare_php_versions();
                    self.php_extra_failed.clear();
                    self.sync_php_versions();
                }
            }
            Err(e) => {
                self.failed.insert(kind, e.clone());
                self.notify_error(e);
            }
        }
    }

    /// Nginx forwards requests (cookies, form data) to the PHP port and NodeProxy ports. If one
    /// of those ports is free and another account's program takes it, stop Nginx.
    fn guard_upstreams(&mut self) {
        if self.upstreams_checked.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.upstreams_checked = Instant::now();
        self.sync_php_versions();
        if self.own_pid(ServiceKind::Nginx).is_none() {
            return;
        }
        let mut taken = self.foreign_php_port().map(|p| crate::trf!("the PHP worker port {p}", p));
        if taken.is_none() {
            let nodes: Vec<(String, u16)> =
                self.sites.iter().filter(|s| s.enabled && s.kind == SiteKind::NodeProxy).map(|s| (s.name.clone(), s.app_port)).collect();
            for (name, port) in nodes {
                if self.proc_alive(&format!("{name}::main")).is_none() && services::port_open(port) && !acl::port_listener_is_mine(port) {
                    taken = Some(crate::trf!("port {port} of \"{name}\"", port, name));
                    break;
                }
            }
        }
        if let Some(what) = taken {
            self.stop_service(ServiceKind::Nginx);
            self.notify_error(crate::trf!("Nginx was stopped: {what} is held by another program, and Nginx would have sent your sites' requests to it.", what));
        }
    }

    fn stop_service(&mut self, kind: ServiceKind) {
        let mut child = self.children.remove(&kind);
        let def = kind.def();
        if child.is_none() && self.port_busy(kind) {
            // Running under another program: end it by program name.
            #[cfg(windows)]
            {
                let mut c = crate::services::system_cmd("taskkill");
                c.args(["/f", "/im", def.exe]);
                services::hide_window(&mut c);
                let _ = c.status();
            }
            #[cfg(not(windows))]
            for pid in services::pids_by_image(def.exe) {
                if acl::process_is_mine(pid) == Some(true) {
                    services::kill_pid(pid);
                }
            }
        }
        services::stop(&self.settings, kind, child.as_deref_mut());
        self.failed.remove(&kind);
        if let Ok(mut r) = self.probe_result.lock() {
            r.insert(kind, false);
        }
        self.add_log(format!("{} stopped", def.name));
        if kind == ServiceKind::Php {
            self.stop_php_versions();
        }
    }

    /// Write the PATH shims (bin\shims) and keep that folder on the user's PATH while any is on.
    /// `changed`: the person changed a choice, so report it.
    fn sync_shims(&mut self, changed: bool) {
        if self.screenshot.is_some() {
            return;
        }
        let on = match shims::sync(&self.settings) {
            Ok(on) => on,
            Err(e) => {
                self.notify_error(crate::trf!("Couldn't write the command line shims: {e}", e));
                return;
            }
        };
        if !on && !changed {
            return;
        }
        let dir = shims::dir(&self.settings);
        let note = self.shims_note.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let msg = if on {
                match services::add_to_user_path_first(&dir) {
                    Ok(true) => Some(Ok(crate::trf!("{dir} was added to your PATH. Open a new terminal to use the commands: windows and tabs already open, Windows Terminal included, keep the old PATH.", dir = dir.display()))),
                    Ok(false) if changed => Some(Ok(crate::i18n::trs("Command line updated: new terminals use it.").to_string())),
                    Ok(false) => None,
                    Err(e) => Some(Err(crate::trf!("Couldn't add {dir} to your PATH: {e}", dir = dir.display(), e))),
                }
            } else {
                match services::remove_from_user_path(&dir) {
                    Ok(true) => Some(Ok(crate::trf!("{dir} was taken off your PATH.", dir = dir.display()))),
                    Ok(false) => Some(Ok(crate::i18n::trs("Command line updated: new terminals use it.").to_string())),
                    Err(e) => Some(Err(crate::trf!("Couldn't take {dir} off your PATH: {e}", dir = dir.display(), e))),
                }
            };
            if let (Some(m), Ok(mut n)) = (msg, note.lock()) {
                *n = Some(m);
                ctx.request_repaint();
            }
        });
    }

    fn report_shims(&mut self) {
        let note = self.shims_note.lock().ok().and_then(|mut n| n.take());
        match note {
            Some(Ok(m)) => self.notify(m),
            Some(Err(e)) => self.notify_error(e),
            None => {}
        }
    }

    /// Ports for the PHP versions projects use (saved in settings), before Nginx's config is written.
    fn prepare_php_versions(&mut self) {
        let need = services::php_extra_versions(&self.settings, &self.sites);
        let reserved: Vec<_> = self.sites.iter().filter(|s| s.kind == SiteKind::NodeProxy).map(|s| s.app_port).collect();
        #[cfg(windows)]
        let reserved = {
            let mut reserved = reserved;
            let ours: HashSet<_> = self.php_workers.values().map(|(_, c)| c.id()).chain(self.php_extra.values().map(|c| c.id())).collect();
            reserved.extend(services::tcp_listeners().into_iter().filter(|(_, pid)| !ours.contains(pid)).map(|(p, _)| p));
            reserved
        };
        let old_ports = self.settings.php_ports.clone();
        if services::assign_php_ports(&mut self.settings, &need, &reserved) {
            self.php_extra.retain(|folder, child| {
                if old_ports.get(folder) == self.settings.php_ports.get(folder) {
                    return true;
                }
                services::kill_tree(child);
                false
            });
            self.save_settings();
        }
    }

    /// While PHP runs, start php-cgi for each extra version in use and stop unused ones.
    fn sync_php_versions(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        let need = if self.own_pid(ServiceKind::Php).is_some() { services::php_extra_versions(&self.settings, &self.sites) } else { Default::default() };
        let running: Vec<String> = self.php_extra.keys().cloned().collect();
        for f in running {
            let wanted_port = self.settings.php_ports.get(&f).copied();
            if !need.contains(&f) || wanted_port.is_none() {
                if let Some(mut c) = self.php_extra.remove(&f) {
                    services::kill_tree(&mut c);
                    self.add_log(crate::trf!("PHP {version} stopped", version = services::short_version(&f)));
                }
            }
        }
        for f in &need {
            let f = f.clone();
            let short = services::short_version(&f);
            if let Some(c) = self.php_extra.get_mut(&f) {
                if matches!(c.try_wait(), Ok(None)) {
                    continue;
                }
                self.php_extra.remove(&f);
                self.php_extra_failed.insert(f.clone());
                self.notify_error(crate::trf!(
                    "PHP {short} stopped unexpectedly (projects set to it get errors). Its log: {log}",
                    short,
                    log = services::php_extra_log(&f).display()
                ));
                continue;
            }
            if self.php_extra_failed.contains(&f) {
                continue;
            }
            let Some(&port) = self.settings.php_ports.get(&f) else { continue };
            if services::port_open(port) {
                self.php_extra_failed.insert(f.clone());
                self.notify_error(crate::trf!("PHP {short} wasn't started: its port {port} is in use by another program.", short, port));
                continue;
            }
            if let Some(dir) = services::php_dir(&self.settings, &f) {
                match services::ensure_php_ini(&dir) {
                    Ok(Some(note)) => self.add_log(format!("PHP {short}: {note}")),
                    Ok(None) => {}
                    Err(e) => self.add_log(format!("PHP {short}: {e}")),
                }
            }
            match services::start_php_version(&self.settings, &f, port) {
                Ok(c) => {
                    self.add_log(format!("PHP {short} started on port {port} (PID {})", c.id()));
                    self.php_extra.insert(f, c);
                }
                Err(e) => {
                    self.php_extra_failed.insert(f);
                    self.notify_error(e);
                }
            }
        }
        let mut wanted = HashMap::new();
        if self.children.contains_key(&ServiceKind::Php) {
            if let Some(active) = &self.active_php_folder {
                wanted.extend(services::php_worker_ports(&self.settings, None).into_iter().skip(1).map(|p| (p, active.clone())));
            }
            for f in need.iter().filter(|f| self.php_extra.contains_key(*f)) {
                wanted.extend(services::php_worker_ports(&self.settings, Some(f)).into_iter().skip(1).map(|p| (p, f.clone())));
            }
        }
        let xdebug = self.xdebug_pools();
        wanted.extend(xdebug.iter().map(|(p, f)| (*p, f.clone())));
        let mut died = Vec::new();
        self.php_workers.retain(|p, (folder, child)| {
            if wanted.get(p) != Some(folder) {
                services::kill_tree(child);
                return false;
            }
            if matches!(child.try_wait(), Ok(None)) {
                return true;
            }
            died.push(*p);
            false
        });
        for p in died {
            if self.worker_retried.insert(p) {
                self.add_log(format!("PHP worker on port {p} stopped; restarting once."));
            } else {
                self.worker_failed.insert(p);
                self.notify_error(crate::trf!("PHP worker on port {p} stopped again. Restart PHP after checking its log.", p));
            }
        }
        self.worker_retried.retain(|p| wanted.contains_key(p));
        self.worker_failed.retain(|p| wanted.contains_key(p));
        for (p, f) in wanted {
            if self.php_workers.contains_key(&p) || self.worker_failed.contains(&p) {
                continue;
            }
            let started = if xdebug.contains_key(&p) {
                services::start_php_xdebug(&self.settings, &f, p).inspect(|c| {
                    self.add_log(crate::trf!(
                        "PHP {version} with Xdebug started on port {p} (PID {pid})",
                        version = services::short_version(&f),
                        p,
                        pid = c.id()
                    ))
                })
            } else {
                services::start_worker(&self.settings, &f, p)
            };
            match started {
                Ok(child) => {
                    self.php_workers.insert(p, (f, child));
                }
                Err(e) => {
                    self.worker_failed.insert(p);
                    self.notify_error(e);
                }
            }
        }
    }

    fn xdebug_pools(&self) -> HashMap<u16, String> {
        let mut out = HashMap::new();
        if !self.settings.xdebug || !self.children.contains_key(&ServiceKind::Php) {
            return out;
        }
        if let (Some(active), Some(p)) = (&self.active_php_folder, services::xdebug_port(&self.settings, None)) {
            out.insert(p, active.clone());
        }
        for f in self.php_extra.keys() {
            if let Some(p) = services::xdebug_port(&self.settings, Some(f)) {
                out.insert(p, f.clone());
            }
        }
        out
    }

    fn foreign_php_port(&self) -> Option<u16> {
        for p in self.xdebug_pools().into_keys() {
            if !self.php_workers.contains_key(&p) && services::port_open(p) {
                return Some(p);
            }
        }
        let extra = services::php_extra_versions(&self.settings, &self.sites);
        for f in std::iter::once(None).chain(extra.iter().map(|f| Some(f.as_str()))) {
            for (i, p) in services::php_worker_ports(&self.settings, f).into_iter().enumerate() {
                if i > 0 {
                    // Auxiliary ports are private to the pool, even for the same account.
                    if !self.php_workers.contains_key(&p) && services::port_open(p) {
                        return Some(p);
                    }
                } else if !f.map_or(self.children.contains_key(&ServiceKind::Php), |f| self.php_extra.contains_key(f))
                    && services::port_open(p)
                    && !acl::port_listener_is_mine(p)
                {
                    return Some(p);
                }
            }
        }
        None
    }

    fn stop_php_versions(&mut self) {
        for (_, (_, mut child)) in self.php_workers.drain() {
            services::kill_tree(&mut child);
        }
        self.worker_retried.clear();
        self.worker_failed.clear();
        self.active_php_folder = None;
        let stopped: Vec<String> = self
            .php_extra
            .drain()
            .map(|(f, mut c)| {
                services::kill_tree(&mut c);
                crate::trf!("PHP {version} stopped", version = services::short_version(&f))
            })
            .collect();
        for l in stopped {
            self.add_log(l);
        }
    }

    fn restart_service(&mut self, kind: ServiceKind) {
        if self.is_running(kind) {
            self.stop_service(kind);
            std::thread::sleep(Duration::from_millis(400));
        }
        self.start_service(kind);
    }

    /// Everything Kill would end: Localwi's own process, anything running the service's program,
    /// and whatever listens on its ports. (pid, program)
    fn kill_plan_for(&mut self, target: KillTarget) -> Vec<(u32, String)> {
        let mut pids: Vec<u32> = Vec::new();
        match target {
            KillTarget::Service(kind) => {
                if let Some(p) = self.own_pid(kind) {
                    pids.push(p);
                }
                pids.extend(services::pids_by_image(kind.def().exe));
                let sv = self.settings.services[&kind].clone();
                pids.extend(services::port_owners(sv.port));
                if kind.def().has_ssl && sv.ssl_enabled {
                    pids.extend(services::port_owners(sv.ssl_port));
                }
            }
            KillTarget::Project(i) => {
                if let Some(s) = self.sites.get(i).cloned() {
                    pids.extend(self.project_procs(&s.name).into_iter().map(|(_, p)| p));
                    if s.kind == SiteKind::NodeProxy {
                        pids.extend(services::port_owners(s.app_port));
                    }
                }
            }
        }
        let own = std::process::id();
        let mut out = Vec::new();
        for p in pids {
            if p != own && !out.iter().any(|(q, _)| *q == p) {
                out.push((p, services::process_name(p)));
            }
        }
        out
    }

    fn ask_kill(&mut self, target: KillTarget) {
        self.kill_plan = self.kill_plan_for(target);
        self.confirm_kill = Some(target);
    }

    fn kill(&mut self, target: KillTarget) {
        match target {
            KillTarget::Service(kind) => {
                if let Some(mut c) = self.children.remove(&kind) {
                    services::kill_tree(&mut c);
                }
                if kind == ServiceKind::Php {
                    self.stop_php_versions();
                }
                if let Ok(mut r) = self.probe_result.lock() {
                    r.insert(kind, false);
                }
                self.failed.remove(&kind);
            }
            KillTarget::Project(i) => {
                if let Some(name) = self.sites.get(i).map(|s| s.name.clone()) {
                    self.stop_project(&name);
                }
            }
        }
        let plan = std::mem::take(&mut self.kill_plan);
        let mut ended = Vec::new();
        for (pid, name) in &plan {
            if services::kill_pid(*pid) {
                ended.push(format!("{} ({pid})", if name.is_empty() { "process" } else { name }));
            }
        }
        let what = match target {
            KillTarget::Service(k) => services::display_name(&self.settings, k),
            KillTarget::Project(i) => self.sites.get(i).map(|s| s.name.clone()).unwrap_or_default(),
        };
        if ended.is_empty() {
            self.notify(crate::trf!("{what}: nothing was left running.", what));
        } else {
            self.notify(crate::trf!("{what} killed: {list}", what, list = ended.join(", ")));
        }
    }

    fn toggle_service(&mut self, kind: ServiceKind) {
        if self.is_running(kind) {
            self.stop_service(kind)
        } else {
            self.start_service(kind)
        }
    }

    /// Start the project's Node command, Procfile and extra processes. `only_auto`: Start all,
    /// which skips "by hand" processes.
    fn start_project(&mut self, idx: usize, only_auto: bool) {
        let Some(site) = self.sites.get(idx).cloned() else { return };
        if site.use_procfile && site.procfile_text().is_some() && !site.procfile_allowed() {
            self.notify_error(crate::trf!(
                "\"{name}\": its Procfile changed since you allowed it, so its lines weren't started. Check them in the project's settings.",
                name = site.name
            ));
        }
        let list = site.run_list();
        if list.is_empty() {
            self.notify(crate::trf!("\"{name}\" has nothing to run. Add a process or turn on its Procfile.", name = site.name));
            return;
        }
        for (key, _, _) in list {
            if !only_auto || site.starts_with_all(&key) {
                self.start_project_proc(idx, &key);
            }
        }
    }

    /// `key`: main, procfile-<name> or proc<i>.
    fn start_project_proc(&mut self, idx: usize, key: &str) {
        let Some(site) = self.sites.get(idx).cloned() else { return };
        let Some((_, label, command)) = site.run_list().into_iter().find(|(k, _, _)| k == key) else { return };
        let full = format!("{}::{key}", site.name);
        if self.proc_alive(&full).is_some() {
            return;
        }
        if key == "main" && site.kind == SiteKind::NodeProxy && services::port_open(site.app_port) {
            self.notify_error(crate::trf!("Port {port} is already in use, so \"{name}\" wasn't started.", port = site.app_port, name = site.name));
            return;
        }
        let mut env = self.php_env_for(Some(&site));
        env.extend(site.env_vars());
        if site.kind == SiteKind::NodeProxy {
            env.insert(0, ("PORT".into(), site.app_port.to_string()));
            env.insert(1, ("HOST".into(), "127.0.0.1".into()));
        }
        let log = sites::log_file(&site, key);
        match procfile::run(&command, Path::new(&site.root), &env, &self.tool_path_for(Some(&site)), &log) {
            Ok(c) => {
                self.add_log(format!("{} · {label} started (PID {})", site.name, c.id()));
                self.apps.insert(full, c);
            }
            Err(e) => self.notify_error(e),
        }
    }

    fn stop_project_proc(&mut self, name: &str, key: &str) {
        if let Some(mut c) = self.apps.remove(&format!("{name}::{key}")) {
            services::kill_tree(&mut c);
            self.add_log(format!("{name} · {key} stopped"));
            if key == "main" {
                self.compose_stop(name);
            }
        }
    }

    /// Ending `docker compose up` leaves the containers running: stop them too.
    fn compose_stop(&mut self, name: &str) {
        if let Some(s) = self.sites.iter().find(|s| s.name == name && s.kind == SiteKind::Docker && s.docker.compose) {
            docker::compose_stop(Path::new(&s.root), &s.docker);
            self.add_log(format!("{name} · docker compose stop"));
        }
    }

    fn stop_project(&mut self, name: &str) {
        let prefix = format!("{name}::");
        let keys: Vec<String> = self.apps.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
        for k in &keys {
            if let Some(mut c) = self.apps.remove(k) {
                services::kill_tree(&mut c);
            }
        }
        if !keys.is_empty() {
            self.add_log(format!("Project \"{name}\" stopped"));
        }
        if keys.iter().any(|k| k.ends_with("::main")) {
            self.compose_stop(name);
        }
    }

    // ------------------------------------------------------------ the install's Procfile and cron

    fn cronical_text(&self) -> String {
        std::fs::read_to_string(cron::cronical_file(&self.settings.root)).unwrap_or_default()
    }

    fn reload_localwi_procfile(&mut self) {
        let text = std::fs::read_to_string(procfile::localwi_procfile(&self.settings.root)).unwrap_or_default();
        self.localwi_procs = procfile::parse_localwi(&text, &self.settings.root);
    }

    fn localwi_key(name: &str) -> String {
        format!("localwi::{name}")
    }

    fn start_localwi_proc(&mut self, p: &procfile::Proc) {
        let key = Self::localwi_key(&p.name);
        if self.proc_alive(&key).is_some() {
            return;
        }
        let cwd = p.cwd.clone().unwrap_or_else(|| self.settings.root.clone());
        let safe: String = p.name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        let log = settings::app_data_dir().join("logs").join(format!("procfile-{safe}.log"));
        let mut env = self.php_env_for(None);
        env.extend(p.env.iter().cloned());
        match procfile::run(&p.command, &cwd, &env, &self.tool_path(), &log) {
            Ok(c) => {
                self.add_log(format!("Procfile · {} started (PID {})", p.name, c.id()));
                self.apps.insert(key, c);
            }
            Err(e) => self.notify_error(e),
        }
    }

    fn stop_localwi_proc(&mut self, name: &str) {
        if let Some(mut c) = self.apps.remove(&Self::localwi_key(name)) {
            services::kill_tree(&mut c);
            self.add_log(format!("Procfile · {name} stopped"));
        }
    }

    /// Give the scheduler every project's tasks, plus the install's cronical.dat when on.
    fn rebuild_cron(&mut self) {
        let mut jobs = Vec::new();
        for s in &self.sites {
            for (i, t) in s.cron.iter().enumerate() {
                if !t.enabled || t.command.trim().is_empty() {
                    continue;
                }
                jobs.push(cron::Job {
                    id: format!("project:{}:{i}", s.name),
                    owner: s.name.clone(),
                    schedule: t.schedule.clone(),
                    command: t.command.clone(),
                    cwd: PathBuf::from(&s.root),
                    env: self.php_env_for(Some(s)).into_iter().chain(s.env_vars()).collect(),
                    path_first: services::site_php_extra(&self.settings, s)
                        .and_then(|f| services::php_dir(&self.settings, &f))
                        .map(|d| services::php_path_dir(&d).display().to_string())
                        .unwrap_or_default(),
                    log: sites::cron_log(s),
                    skip_if_cronical: false,
                });
            }
        }
        if self.settings.localwi_cron {
            let text = self.cronical_text();
            for (i, (sched, cmd)) in cron::parse_cronical(&text).into_iter().enumerate() {
                jobs.push(cron::Job {
                    id: format!("localwi:{i}"),
                    owner: "cronical.dat".into(),
                    schedule: sched,
                    command: cmd,
                    cwd: self.settings.root.clone(),
                    env: self.php_env_for(None),
                    path_first: String::new(),
                    log: settings::app_data_dir().join("logs").join("cron-localwi.log"),
                    skip_if_cronical: true,
                });
            }
        }
        if self.screenshot.is_some() {
            // Screenshots never run anything.
            jobs.clear();
        }
        cron::set_jobs(&self.scheduler, jobs, self.tool_path());
    }

    fn cron_jobs(&self) -> (Vec<cron::Job>, std::collections::HashMap<String, cron::JobStatus>, bool) {
        match self.scheduler.lock() {
            Ok(g) => (g.jobs.clone(), g.status.clone(), g.cronical_running),
            Err(_) => (Vec::new(), Default::default(), false),
        }
    }

    fn start_all(&mut self) {
        let mut started = 0;
        // PHP before Nginx: Nginx forwards to the PHP port from its first request, so Localwi
        // must hold that port first.
        let mut order: Vec<ServiceKind> = ALL_SERVICES.to_vec();
        if let (Some(n), Some(p)) = (order.iter().position(|k| *k == ServiceKind::Nginx), order.iter().position(|k| *k == ServiceKind::Php)) {
            if p > n {
                let php = order.remove(p);
                order.insert(n, php);
            }
        }
        for k in order {
            if self.settings.services[&k].enabled && !self.settings.is_hidden(k) && self.installed(k) && !self.is_running(k) {
                self.start_service(k);
                started += 1;
            }
        }
        for i in 0..self.sites.len() {
            let s = &self.sites[i];
            if s.enabled && s.auto_start && s.run_list().iter().any(|(k, _, _)| s.starts_with_all(k)) {
                self.start_project(i, true);
                started += 1;
            }
        }
        let autorun: Vec<_> = self.localwi_procs.0.iter().filter(|p| p.autorun).cloned().collect();
        {
            for p in autorun {
                self.start_localwi_proc(&p);
                started += 1;
            }
        }
        if started == 0 {
            self.notify("Nothing to start. Turn on \"Start with Start all\" on a service's page.");
        }
    }

    fn stop_all(&mut self) {
        let keys: Vec<String> = self.apps.keys().cloned().collect();
        for k in keys {
            if let Some(mut c) = self.apps.remove(&k) {
                services::kill_tree(&mut c);
                if let Some(name) = k.strip_suffix("::main") {
                    self.compose_stop(name);
                }
            }
        }
        let shared: Vec<String> = self.tunnels.keys().cloned().collect();
        for n in shared {
            self.stop_tunnel(&n);
        }
        for k in STOP_ORDER {
            if self.is_running(k) {
                self.stop_service(k);
            }
        }
        self.notify("All services and projects stopped.");
    }

    fn reload_nginx(&mut self) {
        if !self.is_running(ServiceKind::Nginx) {
            self.notify("The webservice isn't running, so there's nothing to reload.");
            return;
        }
        if self.own_pid(ServiceKind::Nginx).is_none() {
            self.notify("The webservice is running in another program; reload it there.");
            return;
        }
        self.apply_sites(true);
    }

    fn save_settings(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        if let Err(e) = self.settings.save() {
            self.notify_error(crate::trf!("Couldn't save settings: {e}", e));
        }
        if let Ok(mut p) = self.probe_ports.lock() {
            *p = Self::ports_of(&self.settings);
        }
    }

    // ------------------------------------------------------------ actions

    fn web_url(&self) -> String {
        let port = self.settings.services[&ServiceKind::Nginx].port;
        if port == 80 {
            "http://localhost".into()
        } else {
            format!("http://localhost:{port}")
        }
    }

    fn open_web(&mut self) {
        if !self.is_running(ServiceKind::Nginx) {
            self.notify("Start the webservice first, then open localhost.");
            return;
        }
        let u = self.web_url();
        services::open_url(&u);
    }

    fn tool_path(&self) -> String {
        self.tool_path_for(None)
    }

    fn php_env_for(&self, site: Option<&Site>) -> Vec<(String, String)> {
        let dir = site
            .and_then(|s| services::site_php_extra(&self.settings, s))
            .and_then(|f| services::php_dir(&self.settings, &f))
            .or_else(|| services::exe_path(&self.settings, ServiceKind::Php).and_then(|e| e.parent().map(Path::to_path_buf)));
        dir.map(|d| services::php_openssl_env(&d).into_iter().map(|(k, v)| (k.to_string(), v.display().to_string())).collect()).unwrap_or_default()
    }

    /// PATH for a project's commands: its PHP version first, when set.
    fn tool_path_for(&self, site: Option<&Site>) -> String {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(d) = site.and_then(|s| services::site_php_extra(&self.settings, s)).and_then(|f| services::php_dir(&self.settings, &f)) {
            dirs.push(services::php_path_dir(&d));
            dirs.push(d);
        }
        for k in [ServiceKind::Php, ServiceKind::MySql, ServiceKind::Redis] {
            if let Some(e) = services::exe_path(&self.settings, k) {
                if let Some(d) = e.parent() {
                    if k == ServiceKind::Php && !cfg!(windows) {
                        dirs.push(services::php_path_dir(d));
                    }
                    dirs.push(d.to_path_buf());
                }
            }
        }
        let bin = self.settings.root.join("bin");
        let git_cmd = if cfg!(windows) { bin.join("git").join("cmd") } else { bin.join("git").join("bin") };
        for d in [bin.join("composer"), git_cmd, bin.join("nodejs"), bin.join("wp-cli")] {
            if d.is_dir() {
                dirs.push(d);
            }
        }
        platform::join_path_env(&dirs, &std::env::var("PATH").unwrap_or_default())
    }

    /// Open a Windows console in `dir`, optionally running a command.
    #[cfg(not(windows))]
    fn open_terminal_at(&mut self, dir: &Path, command: Option<&str>) {
        let site = self.sites.iter().find(|s| Path::new(&s.root) == dir);
        let path = self.tool_path_for(site);
        if let Err(e) = platform::open_terminal(dir, &path, command) {
            self.notify_error(crate::trf!("Couldn't open a terminal: {e}", e));
        }
    }

    #[cfg(windows)]
    fn open_terminal_at(&mut self, dir: &Path, command: Option<&str>) {
        let mut c = crate::services::system_cmd("cmd");
        let site = self.sites.iter().find(|s| Path::new(&s.root) == dir);
        c.current_dir(dir).env("PATH", self.tool_path_for(site));
        c.envs(self.php_env_for(site));
        // Commands typed here don't resolve from the project folder before PATH either.
        c.env("NoDefaultCurrentDirectoryInExePath", "1");
        // Full path to cmd.exe: it looks in the current folder first, and a project may hold a cmd.bat.
        c.args(["/C", "start", ""]).arg(crate::services::system_exe("cmd")).arg("/K");
        if let Some(cmd) = command {
            c.arg(cmd);
        }
        if let Err(e) = c.spawn() {
            self.notify_error(crate::trf!("Couldn't open a terminal: {e}", e));
        }
    }

    fn open_root(&mut self) {
        let d = self.settings.document_root.clone();
        if !d.is_dir() {
            let _ = std::fs::create_dir_all(&d);
        }
        services::open_target(&d.display().to_string());
    }

    #[cfg(not(windows))]
    fn set_run_at_startup(&mut self, on: bool) {
        if let Err(e) = platform::set_run_at_login(on) {
            self.notify_error(crate::trf!("Couldn't change opening at sign-in: {e}", e));
        }
    }

    #[cfg(windows)]
    fn set_run_at_startup(&mut self, on: bool) {
        let exe = std::env::current_exe().unwrap_or_default();
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let mut c = crate::services::system_cmd("reg");
        if on {
            c.args(["add", key, "/v", APP_NAME, "/t", "REG_SZ", "/f", "/d"]).arg(format!("\"{}\"", exe.display()));
        } else {
            c.args(["delete", key, "/v", APP_NAME, "/f"]);
        }
        services::hide_window(&mut c);
        let _ = c.output();
    }

    /// Between "# Added by Localwi" and "# End of Localwi".
    fn hosts_text(&self) -> String {
        sites::hosts_block(&self.sites)
    }

    fn hosts_up_to_date(&self) -> bool {
        let existing = std::fs::read_to_string(platform::hosts_file()).unwrap_or_default();
        sites::current_hosts_block(&existing).as_deref() == Some(self.hosts_text().as_str())
    }

    /// Write the block directly when running as administrator; otherwise relaunch elevated
    /// for just that and Windows asks. `quiet`: direct try only, no prompt.
    fn update_hosts(&mut self, quiet: bool) {
        if self.hosts_up_to_date() {
            if !quiet {
                self.notify("The hosts file is already up to date.");
            }
            return;
        }
        let path = platform::hosts_file();
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        let block = self.hosts_text();
        if std::fs::write(&path, sites::merge_hosts(&existing, &block)).is_ok() {
            self.notify("Hosts file updated.");
            return;
        }
        if quiet {
            return;
        }
        self.write_hosts_elevated("--write-hosts", &block);
    }

    fn save_hosts_file(&mut self, text: &str) {
        if !sites::valid_hosts_file(text) {
            self.notify_error("The hosts file wasn't saved: it is too big or holds characters a text file can't.");
            return;
        }
        if std::fs::write(platform::hosts_file(), text).is_ok() {
            self.hosts_edit = None;
            self.notify("Hosts file saved.");
            return;
        }
        self.write_hosts_elevated("--write-hosts-file", text);
    }

    /// Relaunch localwi.exe elevated (Windows asks) to write the hosts file from a file in
    /// Localwi's folder. `mode`: --write-hosts (the block) or --write-hosts-file (whole file).
    fn write_hosts_elevated(&mut self, mode: &'static str, text: &str) {
        let dir = settings::app_data_dir();
        let _ = std::fs::create_dir_all(&dir);
        let tmp = dir.join(if mode == "--write-hosts" { "hosts-block.tmp" } else { "hosts-file.tmp" });
        if let Err(e) = std::fs::write(&tmp, text) {
            self.notify_error(crate::trf!("Couldn't prepare the hosts lines: {e}", e));
            return;
        }
        #[cfg(not(windows))]
        {
            let job = self.hosts_job.clone();
            let ctx = self.ctx.clone();
            if let Ok(mut g) = job.lock() {
                *g = Some(None);
            }
            std::thread::spawn(move || {
                let r = platform::run_self_as_admin(&[mode, &tmp.display().to_string()]);
                let _ = std::fs::remove_file(&tmp);
                if let Ok(mut g) = job.lock() {
                    *g = Some(Some(r));
                }
                ctx.request_repaint();
            });
        }
        #[cfg(windows)]
        {
            let Ok(exe) = std::env::current_exe() else { return };
            let q = |p: &std::path::Path| format!("'{}'", p.display().to_string().replace('\'', "''"));
            let script = format!(
            "try {{ $p = Start-Process -FilePath {} -ArgumentList @('{mode}', '\"{}\"') -Verb RunAs -WindowStyle Hidden -Wait -PassThru; exit $p.ExitCode }} catch {{ exit 1 }}",
            q(&exe),
            tmp.display().to_string().replace('\'', "''")
        );
            let job = self.hosts_job.clone();
            let ctx = self.ctx.clone();
            if let Ok(mut g) = job.lock() {
                *g = Some(None);
            }
            std::thread::spawn(move || {
                let mut c = crate::services::system_cmd("powershell");
                c.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
                services::hide_window(&mut c);
                let r = match c.status() {
                    Ok(s) if s.success() => Ok(()),
                    Ok(s) if s.code() == Some(1) => Err(crate::i18n::trs("Windows didn't allow it (cancelled?).").to_string()),
                    Ok(s) => Err(crate::trf!("the hosts file couldn't be written (code {code}).", code = format!("{:?}", s.code()))),
                    Err(e) => Err(e.to_string()),
                };
                let _ = std::fs::remove_file(&tmp);
                if let Ok(mut g) = job.lock() {
                    *g = Some(Some(r));
                }
                ctx.request_repaint();
            });
        }
    }

    /// macOS: opens read-only in the text editor; the Hosts file page saves it with the password.
    #[cfg(not(windows))]
    fn open_hosts_as_admin(&mut self) {
        services::edit_file(&platform::hosts_file());
    }

    /// Notepad as administrator on the hosts file (Windows asks first).
    #[cfg(windows)]
    fn open_hosts_as_admin(&mut self) {
        let f = platform::hosts_file().display().to_string().replace('\'', "''");
        let n = services::system_exe("notepad").display().to_string().replace('\'', "''");
        let mut c = crate::services::system_cmd("powershell");
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("try {{ Start-Process -FilePath '{n}' -ArgumentList @('\"{f}\"') -Verb RunAs }} catch {{ exit 1 }}"),
        ]);
        services::hide_window(&mut c);
        if let Err(e) = c.spawn() {
            self.notify_error(crate::trf!("Couldn't open the editor: {e}", e));
        }
    }

    /// Report how an elevated hosts file update ended, on any page.
    fn report_hosts_job(&mut self) {
        let done = self.hosts_job.lock().ok().and_then(|mut g| if matches!(*g, Some(Some(_))) { g.take().flatten() } else { None });
        match done {
            Some(Ok(())) => {
                // Refresh the Hosts file page unless it has unsaved edits.
                if !matches!(&self.hosts_edit, Some(Ok((t, s))) if t != s) {
                    self.hosts_edit = None;
                }
                self.notify("Hosts file updated.");
            }
            Some(Err(e)) => self.notify_error(crate::trf!("The hosts file wasn't updated: {e} Tools > Hosts file can try again.", e)),
            None => {}
        }
    }

    /// The project form, after asking about unsaved edits on the open page.
    fn open_editor(&mut self, idx: Option<usize>, kind: Option<SiteKind>) {
        self.leave(move |a| a.open_editor_now(idx, kind));
    }

    fn open_editor_now(&mut self, idx: Option<usize>, kind: Option<SiteKind>) {
        let mut site = match idx {
            Some(i) => self.sites[i].clone(),
            None => Site::new_default(&self.settings),
        };
        if let Some(k) = kind {
            if idx.is_none() {
                site.kind = k;
            }
        }
        let back = match self.page {
            Page::SiteEdit => self.editor.as_ref().map(|e| e.back).unwrap_or(Page::Overview),
            p => p,
        };
        let customize = site.custom_conf.is_some();
        let conf_text = site.conf(&self.settings);
        let rewrite_text = site.rewrite_text();
        self.editor = Some(SiteEditor {
            host_auto: idx.is_none(),
            prev_kind: site.kind,
            port_text: if site.custom_ports { site.port.to_string() } else { "80".into() },
            ssl_port_text: if site.custom_ports { site.ssl_port.to_string() } else { "443".into() },
            app_port_text: site.app_port.to_string(),
            clone_url: String::new(),
            site,
            editing: idx,
            customize,
            conf_text,
            rewrite_text,
            error: None,
            back,
            edit_key: 0,
            edited_at: Instant::now(),
            check: Default::default(),
            initial: None,
        });
        self.docker_read = false;
        self.git.refresh();
        self.page = Page::SiteEdit;
    }

    fn watch_git(&mut self) {
        let list = self.sites.iter().map(|s| (s.name.clone(), PathBuf::from(&s.root))).collect();
        self.git.set_targets(list);
    }

    /// Fetch or pull in the background.
    fn git_action(&mut self, idx: usize, pull: bool) {
        let Some(site) = self.sites.get(idx) else { return };
        let Some(bin) = git::git_bin(&self.settings.root) else {
            self.notify_error("Git isn't installed (git not found).");
            return;
        };
        let (name, root) = (site.name.clone(), PathBuf::from(&site.root));
        self.add_log(format!("{name} · git {}", if pull { "pull --ff-only" } else { "fetch" }));
        let jobs = self.git_jobs.clone();
        let watcher = self.git.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let r = if pull { git::pull(&bin, &root) } else { git::fetch(&bin, &root) };
            if let Ok(mut j) = jobs.lock() {
                j.push((name, r));
            }
            watcher.refresh();
            ctx.request_repaint();
        });
    }

    fn start_clone(&mut self, url: String, folder: String) {
        let Some(bin) = git::git_bin(&self.settings.root) else {
            self.notify_error("Git isn't installed (git not found).");
            return;
        };
        let dest = self.settings.document_root.join(&folder);
        self.add_log(format!("git clone {url} {}", dest.display()));
        if let Ok(mut j) = self.clone_job.lock() {
            *j = Some(None);
        }
        let job = self.clone_job.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let r = git::clone(&bin, &url, &dest).map(|_| dest);
            if let Ok(mut j) = job.lock() {
                *j = Some(Some(r));
            }
            ctx.request_repaint();
        });
    }

    fn report_git_jobs(&mut self) {
        let done: Vec<(String, Result<String, String>)> = self.git_jobs.lock().map(|mut j| std::mem::take(&mut *j)).unwrap_or_default();
        for (name, r) in done {
            match r {
                Ok(msg) => self.notify(format!("{name}: {msg}")),
                Err(e) => self.notify_error(format!("{name}: {e}")),
            }
        }
    }

    fn install_tool(&mut self, t: tools::Tool) {
        if self.screenshot.is_some() {
            return;
        }
        self.add_log(format!("Installing {}", t.name()));
        tools::install(t, self.settings.root.clone(), self.tool_jobs.clone(), self.ctx.clone());
    }

    fn report_tool_jobs(&mut self) {
        let done: Vec<(tools::Tool, tools::State)> = match self.tool_jobs.lock() {
            Ok(mut j) => {
                let keys: Vec<tools::Tool> = j.iter().filter(|(_, s)| !matches!(s, tools::State::Working(_))).map(|(k, _)| *k).collect();
                keys.into_iter().filter_map(|k| j.remove(&k).map(|s| (k, s))).collect()
            }
            Err(_) => Vec::new(),
        };
        for (t, st) in done {
            match st {
                tools::State::Done(m) => {
                    self.notify(m);
                    if t == tools::Tool::MinGit {
                        self.git.refresh();
                    }
                    if t == tools::Tool::WpCli {
                        self.setup_wp_command(true);
                    }
                }
                tools::State::Failed(e) => self.notify_error(e),
                tools::State::Working(_) => {}
            }
        }
    }

    /// Cloudflare Quick Tunnel.
    fn share_project(&mut self, idx: usize) {
        let Some(site) = self.sites.get(idx).cloned() else { return };
        if self.tunnels.contains_key(&site.name) {
            return;
        }
        let Some(exe) = tools::path(&self.settings.root, tools::Tool::Cloudflared) else {
            self.notify_error("Sharing needs cloudflared. Install it with \"Install cloudflared\" (or in Preferences > Tools).");
            return;
        };
        if !site.enabled || !site.has_address() {
            self.notify_error(crate::trf!("\"{name}\" has no address the webservice serves, so there's nothing to share.", name = site.name));
            return;
        }
        if !self.is_running(site.webservice.kind()) {
            self.notify_error("Start the webservice (Nginx) first: the tunnel sends visitors to it.");
            return;
        }
        let log = settings::app_data_dir().join("logs").join(format!("tunnel-{}.log", site.name));
        match tunnel::start(&exe, site.host.trim(), site.http_port(&self.settings), &log) {
            Ok(child) => {
                self.add_log(format!("{} · sharing (cloudflared PID {})", site.name, child.id()));
                self.tunnels.insert(site.name.clone(), tunnel::Tunnel { child, log, url: None, mu_plugin: None, local_url: site.url(&self.settings) });
                self.notify(crate::trf!("Opening a public address for \"{name}\"...", name = site.name));
            }
            Err(e) => self.notify_error(e),
        }
    }

    fn stop_tunnel(&mut self, name: &str) {
        if let Some(mut t) = self.tunnels.remove(name) {
            services::kill_tree(&mut t.child);
            if let Some(p) = &t.mu_plugin {
                tunnel::remove_mu_plugin(p);
            }
            self.add_log(format!("{name} · sharing stopped"));
        }
    }

    /// Read each tunnel's public address and notice the ones that ended.
    fn poll_tunnels(&mut self) {
        if self.tunnels.is_empty() || self.tunnels_checked.elapsed() < Duration::from_millis(700) {
            return;
        }
        self.tunnels_checked = Instant::now();
        let names: Vec<String> = self.tunnels.keys().cloned().collect();
        for name in names {
            let root = self.sites.iter().find(|s| s.name == name).map(|s| PathBuf::from(&s.root));
            let Some(t) = self.tunnels.get_mut(&name) else { continue };
            let text = std::fs::read_to_string(&t.log).unwrap_or_default();
            if let Ok(Some(_)) = t.child.try_wait() {
                let why = tunnel::last_error(&text).unwrap_or_else(|| crate::i18n::trs("cloudflared ended.").into());
                self.stop_tunnel(&name);
                self.notify_error(crate::trf!("Sharing \"{name}\" stopped: {why}", name, why));
                continue;
            }
            if t.url.is_none() {
                if let Some(url) = tunnel::find_url(&text) {
                    t.url = Some(url.clone());
                    if let Some(r) = root {
                        t.mu_plugin = tunnel::write_mu_plugin(&r, &t.local_url, &url);
                    }
                    self.ctx.copy_text(url.clone());
                    self.add_log(format!("{name} · public at {url}"));
                    self.notify(crate::trf!("\"{name}\" is public at {url} (copied). Anyone with the address can open it.", name, url));
                }
            }
        }
        self.ctx.request_repaint_after(Duration::from_millis(800));
    }

    fn close_editor(&mut self) {
        let back = self.editor.as_ref().map(|e| e.back).unwrap_or(Page::Overview);
        self.editor = None;
        self.page = if back == Page::SiteEdit { Page::Overview } else { back };
    }

    /// The theme being picked while Preferences is open, else the saved one. Screenshots:
    /// LOCALWI_THEME=light|dark.
    fn theme_choice(&self) -> String {
        if self.screenshot.is_some() {
            if let Ok(t) = std::env::var("LOCALWI_THEME") {
                return t;
            }
        }
        match &self.prefs {
            Some(d) if self.page == Page::Preferences => d.theme.clone(),
            _ => self.settings.theme.clone(),
        }
    }

    /// Preferences, after asking about unsaved edits on the open page. `tab`: the tab to show.
    fn open_prefs(&mut self, tab: Option<PrefTab>) {
        self.leave(move |a| {
            a.prefs = Some(a.settings.clone());
            a.prefs_error = None;
            a.page = Page::Preferences;
            if let Some(t) = tab {
                a.pref_tab = t;
            }
        });
    }

    fn quit(&mut self, ctx: &egui::Context) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        tray::show_window(self.hwnd);
        let tasks = self.take_stop_tasks();
        let total = tasks.len();
        if total == 0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let progress = Arc::new(Mutex::new((1, tasks[0].0.clone())));
        let status = progress.clone();
        let repaint = ctx.clone();
        let worker = std::thread::spawn(move || {
            for (i, (name, stop)) in tasks.into_iter().enumerate() {
                if let Ok(mut p) = status.lock() {
                    *p = (i + 1, name);
                }
                repaint.request_repaint();
                stop();
            }
            repaint.request_repaint();
        });
        self.shutdown = Some(Shutdown { worker, progress, total });
        ctx.request_repaint();
    }

    fn install_package(&mut self, pkg: catalog::Package) {
        if self.screenshot.is_some() {
            return;
        }
        self.add_log(format!("Installing {} {} from {}", pkg.name, pkg.version, pkg.url));
        self.installs_reported.remove(&pkg.url);
        catalog::install(
            pkg,
            self.settings.root.clone(),
            self.settings.data_dir.clone(),
            self.settings.protect_databases,
            self.installs.clone(),
            self.ctx.clone(),
        );
    }

    fn report_installs(&mut self) {
        let done: Vec<(String, catalog::InstallState)> = match self.installs.lock() {
            Ok(g) => g.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            Err(_) => return,
        };
        for (url, st) in done {
            if self.installs_reported.contains(&url) {
                continue;
            }
            match st {
                catalog::InstallState::Done(m) => {
                    self.installs_reported.insert(url);
                    self.config = None;
                    self.notify(m);
                    // A service following its newest version on PATH.
                    self.sync_shims(false);
                }
                catalog::InstallState::Failed(m) => {
                    self.installs_reported.insert(url);
                    self.notify_error(m);
                }
                _ => {}
            }
        }
    }

    /// Running from this version folder, started by Localwi? For PHP, also as an extra version.
    fn runs_from(&mut self, kind: ServiceKind, folder: &str) -> bool {
        let active = services::current_version(&self.settings, kind).as_deref() == Some(folder);
        (active && self.own_pid(kind).is_some())
            || (kind == ServiceKind::Php && (self.php_extra.contains_key(folder) || self.php_workers.values().any(|(f, _)| f == folder)))
    }

    /// What runs from it is stopped and not restarted; the data folder is never touched
    /// (see catalog::remove_blocking).
    fn remove_version(&mut self, kind: ServiceKind, folder: String) {
        if self.screenshot.is_some() || self.removing.contains(&(kind, folder.clone())) {
            return;
        }
        let name = services::display_name(&self.settings, kind);
        let active = services::current_version(&self.settings, kind).as_deref() == Some(folder.as_str());
        if active && self.own_pid(kind).is_some() {
            self.stop_service(kind);
            self.notify(crate::trf!("{name} was stopped to remove {folder}.", name, folder));
        } else if active && self.port_busy(kind) {
            // Not started by this Localwi: leave it alone.
            self.notify_error(crate::trf!("{name} is running outside Localwi. Stop it first, then remove {folder}.", name, folder));
            return;
        } else if kind == ServiceKind::Php {
            if let Some(mut c) = self.php_extra.remove(&folder) {
                services::kill_tree(&mut c);
                self.add_log(crate::trf!("PHP {version} stopped", version = services::short_version(&folder)));
            }
            self.php_workers.retain(|_, (f, child)| {
                if *f != folder {
                    return true;
                }
                services::kill_tree(child);
                false
            });
        }
        self.add_log(format!("Removing {folder}"));
        self.removing.insert((kind, folder.clone()));
        let (root, data, jobs, ctx) = (self.settings.root.clone(), self.settings.data_dir.clone(), self.remove_jobs.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = catalog::remove_blocking(kind, &root, &data, &folder);
            if let Ok(mut j) = jobs.lock() {
                j.push((kind, folder, r));
            }
            ctx.request_repaint();
        });
    }

    /// Report a finished removal once.
    fn report_removals(&mut self) {
        let done: Vec<RemoveResult> = self.remove_jobs.lock().map(|mut j| std::mem::take(&mut *j)).unwrap_or_default();
        for (kind, folder, r) in done {
            self.removing.remove(&(kind, folder.clone()));
            let gone = std::fs::symlink_metadata(self.settings.root.join("bin").join(kind.def().key).join(&folder)).is_err();
            if gone {
                if let Some(sv) = self.settings.services.get_mut(&kind) {
                    // The newest remaining version becomes active and goes on PATH.
                    if sv.version == folder {
                        sv.version.clear();
                    }
                    if sv.path_version == folder {
                        sv.path_version = shims::ACTIVE.to_string();
                    }
                }
                if kind == ServiceKind::Php {
                    let workers = format!("{folder}:");
                    self.settings.php_ports.retain(|k, _| *k != folder && !k.starts_with(&workers));
                    self.php_extra_failed.remove(&folder);
                }
                let urls: Vec<String> = self
                    .catalog
                    .lock()
                    .map(|g| g.packages.iter().filter(|p| p.kind() == Some(kind) && p.folder == folder).map(|p| p.url.clone()).collect())
                    .unwrap_or_default();
                if let Ok(mut g) = self.installs.lock() {
                    for u in &urls {
                        g.remove(u);
                    }
                }
                for u in &urls {
                    self.installs_reported.remove(u);
                }
                self.save_settings();
                self.config = None;
                if kind == ServiceKind::Php {
                    // Projects set to it go back to the active PHP version.
                    self.apply_sites(false);
                }
                self.sync_shims(false);
            }
            match r {
                Ok(m) => {
                    self.add_log(m.clone());
                    self.notify(m);
                }
                Err(e) => self.notify_error(e),
            }
        }
    }

    /// Refused while something uses it.
    fn remove_tool(&mut self, t: tools::Tool) {
        if self.screenshot.is_some() {
            return;
        }
        let installing = self.tool_jobs.lock().is_ok_and(|j| matches!(j.get(&t), Some(tools::State::Working(_))));
        let in_use = match t {
            tools::Tool::Cloudflared => !self.tunnels.is_empty(),
            tools::Tool::WpCli => self.wp.running(),
            tools::Tool::Composer => self.sec.running(),
            tools::Tool::MinGit => false,
        };
        if installing || in_use {
            self.notify_error(crate::trf!("{name} is in use. Stop what uses it (a shared project, an audit, an update) and try again.", name = t.name()));
            return;
        }
        match tools::remove(t, &self.settings.root) {
            Ok(m) => {
                self.add_log(m.clone());
                self.notify(m);
                if t == tools::Tool::MinGit {
                    self.git.refresh();
                }
            }
            Err(e) => self.notify_error(e),
        }
    }

    fn handle_tray(&mut self, ctx: &egui::Context) {
        let actions: Vec<TrayAction> = match &self.tray {
            Some(t) => t.actions.try_iter().collect(),
            None => return,
        };
        for a in actions {
            if self.quitting {
                break;
            }
            match a {
                TrayAction::Show => {}
                TrayAction::StartAll => self.start_all(),
                TrayAction::StopAll => self.stop_all(),
                TrayAction::ReloadNginx => self.reload_nginx(),
                TrayAction::Web => self.open_web(),
                TrayAction::Terminal => {
                    let d = self.settings.document_root.clone();
                    self.open_terminal_at(&d, None);
                }
                TrayAction::Root => self.open_root(),
                TrayAction::AddSite => self.open_editor(None, None),
                TrayAction::Preferences => self.open_prefs(None),
                TrayAction::Exit => self.quit(ctx),
                TrayAction::Toggle(k) => self.toggle_service(k),
            }
        }
        let states: Vec<(ServiceKind, bool)> = self
            .installed_services()
            .into_iter()
            .filter(|k| !self.settings.is_hidden(*k))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|k| (k, self.is_running(k)))
            .collect();
        if let Some(t) = &mut self.tray {
            t.set_services(&states);
        }
    }
}

fn parse_port(v: &str) -> Result<u16, String> {
    match v.trim().parse::<u32>() {
        Ok(n) if services::port_is_valid(n) => Ok(n as u16),
        _ => Err(crate::trf!("The value: {value} is invalid. Port range is from 2 - 65535!", value = v.trim())),
    }
}

impl eframe::App for App {
    /// Screenshots: LOCALWI_HOVER="x,y" moves the pointer there, to check cursors.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.screenshot.is_none() {
            return;
        }
        if let Some((x, y)) = std::env::var("LOCALWI_HOVER").ok().and_then(|v| {
            let (a, b) = v.split_once(',')?;
            Some((a.trim().parse::<f32>().ok()?, b.trim().parse::<f32>().ok()?))
        }) {
            raw.events.push(egui::Event::PointerMoved(egui::pos2(x, y)));
            // LOCALWI_WHEEL=<points per frame> scrolls under the pointer.
            if let Some(dy) = std::env::var("LOCALWI_WHEEL").ok().and_then(|v| v.parse::<f32>().ok()) {
                raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -dy), modifiers: Default::default() });
            }
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let theme = self.theme_choice();
        if theme != self.shown_theme {
            ui::apply_theme(ctx, &theme);
            self.shown_theme = theme;
        }
        // When following the system, switch palette with the system theme.
        ui::sync(ctx);
        let close = ctx.input(|i| i.viewport().close_requested());
        if close && self.tray.is_none() && !self.quitting {
            self.quit(ctx);
        }
        if let Some(shutdown) = &self.shutdown {
            if shutdown.worker.is_finished() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                if close {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.35);
                        ui::section(ui, "Stopping processes before exit");
                        if let Ok((i, name)) = shutdown.progress.lock().as_deref() {
                            ui.label(format!("{i}/{} · {name}", shutdown.total));
                        }
                        ui::spinner(ui);
                    });
                });
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            return;
        }
        if self.quitting {
            return;
        }
        self.frame += 1;
        if self.first_frame {
            self.first_frame = false;
            if self.screenshot.is_none() {
                if self.settings.run_minimized || std::env::args().any(|a| a == "--background") {
                    if self.tray.is_some() {
                        tray::hide_window(self.hwnd);
                    } else {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                }
                if self.settings.auto_start {
                    self.start_all();
                }
            }
        }

        // Closing hides to the tray; Quit (side menu or tray) quits.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.tray.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            tray::hide_window(self.hwnd);
            if !self.told_about_tray {
                self.told_about_tray = true;
                self.add_log(format!("{APP_NAME} keeps running in the tray (the menu bar on macOS). Its icon has the quick menu."));
            }
        }
        self.handle_tray(ctx);
        if self.quitting {
            return;
        }
        self.update_status(ctx);
        if self.screenshot.is_none() {
            updater::tick(&self.updater, ctx, self.settings.update_check);
        }
        self.report_installs();
        self.report_removals();
        self.report_hosts_job();
        self.report_xdebug_job();
        self.report_php_ext_job();
        self.handle_control();
        self.report_git_jobs();
        self.report_tool_jobs();
        self.report_wp_audit();
        self.report_security_audit();
        self.report_shims();
        self.poll_tunnels();
        if self.screenshot.is_none() {
            self.guard_upstreams();
        }

        // Screenshots: draw ~120 frames, save the picture, quit.
        if let Some(path) = self.screenshot.clone() {
            ctx.request_repaint();
            if self.frame >= 120 && !self.shot_requested {
                self.shot_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
            let shot = ctx.input(|i| {
                i.raw.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(img) = shot {
                let [w, h] = img.size;
                let mut buf = Vec::with_capacity(w * h * 4);
                for p in &img.pixels {
                    let [r, g, b, _] = p.to_array();
                    buf.extend_from_slice(&[r, g, b, 255]);
                }
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = image::save_buffer(&path, &buf, w as u32, h as u32, image::ColorType::Rgba8);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else {
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::B))) {
            self.toggle_sidebar();
        }
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Q))) {
            self.quit(ctx);
            return;
        }
        egui::SidePanel::left("sidebar")
            .exact_width(if self.settings.sidebar_collapsed { 56.0 } else { 244.0 })
            .resizable(false)
            .frame(
                egui::Frame::default()
                    .fill(ui::pal().sidebar)
                    // No frame stroke: the panel's separator is its right border.
                    .inner_margin(if self.settings.sidebar_collapsed {
                        egui::Margin { left: 8, right: 8, top: 14, bottom: 12 }
                    } else {
                        egui::Margin { left: 12, right: 12, top: 14, bottom: 12 }
                    }),
            )
            .show(ctx, |ui| self.sidebar(ui));

        egui::SidePanel::left("projects")
            .exact_width(280.0)
            .resizable(false)
            .frame(
                egui::Frame::default()
                    .fill(ui::pal().bg)
                    // No frame stroke: the panel's separator is its right border.
                    .inner_margin(egui::Margin { left: 12, right: 12, top: 16, bottom: 12 }),
            )
            .show(ctx, |ui| self.projects_column(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(ui::pal().bg).inner_margin(egui::Margin { left: 32, right: 32, top: 24, bottom: 16 }))
            .show(ctx, |ui| {
                ui::page_frame(ui, |ui| match self.page {
                    Page::Overview => self.page_overview(ui),
                    Page::Service(k) => self.page_service(ui, k),
                    Page::Procfile => self.page_procfile(ui),
                    Page::Cron => self.page_cron(ui),
                    Page::SiteEdit => self.page_site_edit(ui),
                    Page::Hosts => self.page_hosts(ui, ctx),
                    Page::Activity => self.page_activity(ui),
                    Page::Preferences => self.page_preferences(ui),
                    Page::Module(modules::ModuleKind::WordPress) => self.page_wordpress(ui),
                    Page::Module(modules::ModuleKind::Security) => self.page_security(ui),
                })
            });

        self.delete_confirm(ctx);
        self.kill_confirm(ctx);
        self.remove_confirm(ctx);
        self.leave_confirm(ctx);
        self.project_log_window(ctx);
        self.import_window(ctx);
        self.toasts_area(ctx);
        ui::pointer_on_clickables(ctx);
        if let (Some(path), true) = (&self.screenshot, std::env::var("LOCALWI_HOVER").is_ok()) {
            let _ = std::fs::write(path.with_extension("cursor.txt"), format!("{:?}", ctx.output(|o| o.cursor_icon)));
        }
    }
}

impl App {
    fn take_stop_tasks(&mut self) -> Vec<StopTask> {
        let mut tasks: Vec<StopTask> = Vec::new();
        for (name, mut t) in self.tunnels.drain() {
            tasks.push((
                format!("Tunnel: {name}"),
                Box::new(move || {
                    services::kill_tree(&mut t.child);
                    if let Some(p) = &t.mu_plugin {
                        tunnel::remove_mu_plugin(p);
                    }
                }),
            ));
        }
        for (k, mut c) in self.apps.drain() {
            let compose =
                k.strip_suffix("::main").and_then(|name| self.sites.iter().find(|s| s.name == name && s.kind == SiteKind::Docker && s.docker.compose)).cloned();
            tasks.push((
                k,
                Box::new(move || {
                    services::kill_tree(&mut c);
                    if let Some(s) = compose {
                        docker::compose_stop(Path::new(&s.root), &s.docker);
                    }
                }),
            ));
        }
        for (port, (folder, mut child)) in self.php_workers.drain() {
            tasks.push((format!("PHP {folder} :{port}"), Box::new(move || services::kill_tree(&mut child))));
        }
        for (folder, mut child) in self.php_extra.drain() {
            tasks.push((format!("PHP {folder}"), Box::new(move || services::kill_tree(&mut child))));
        }
        for &k in STOP_ORDER.iter() {
            if let Some(mut child) = self.children.remove(&k) {
                let settings = self.settings.clone();
                tasks.push((
                    k.def().name.into(),
                    Box::new(move || {
                        services::stop(&settings, k, Some(&mut child));
                    }),
                ));
            }
        }
        tasks
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.control = None;
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.worker.join();
        }
        for (_, stop) in self.take_stop_tasks() {
            stop();
        }
    }
}
