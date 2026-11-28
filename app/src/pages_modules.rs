//! WordPress module page: Sites, Plugins, Themes, History, and a details view per site.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use eframe::egui::{self, RichText};

use crate::modules::wordpress::audit::{CompKind, SiteAudit};
use crate::modules::wordpress::update::{GitMode, ItemKind, ItemStatus, RunRecord};
use crate::modules::wordpress::upstream::Cache;
use crate::modules::wordpress::{self as wpm, status::Status, Tab};
use crate::modules::ModuleKind;
use crate::pages::page_header;
use crate::services::{self, ServiceKind};
use crate::sites::SiteKind;
use crate::tools::{self, Tool};
use crate::{ui, App};

type Pick = (String, ItemKind, String);

fn level_color(level: u8) -> egui::Color32 {
    match level {
        2 => ui::pal().danger,
        1 => ui::pal().warn,
        _ => ui::pal().text_muted,
    }
}

fn status_color(st: Status) -> egui::Color32 {
    match st {
        Status::UpToDate => ui::pal().ok,
        Status::OutdatedMinor => ui::pal().warn,
        Status::Unknown => ui::pal().text_muted,
        _ => ui::pal().danger,
    }
}

fn outdated(st: Status) -> bool {
    matches!(st, Status::OutdatedMinor | Status::OutdatedMajor)
}

/// "3 update(s) available", or "5 outdated · 3 can be updated here".
fn update_count(outdated: usize, can: usize) -> String {
    if outdated > can {
        crate::trf!("{outdated} outdated \u{b7} {can} can be updated here", outdated, can)
    } else {
        crate::trf!("{can} update(s) available", can)
    }
}

/// A disabled update checkbox, with the reason on hover.
fn locked_box(ui: &mut egui::Ui, files_only: bool) {
    let why = if files_only {
        crate::i18n::trs(
            "WP-CLI couldn't load this site (is its database running?), so it was read from its files. Start MySQL and audit again to update it here.",
        )
    } else {
        crate::i18n::trs("Can't be updated from here.")
    };
    ui.add_enabled(false, egui::Checkbox::new(&mut false, "")).on_disabled_hover_text(crate::i18n::tr(why));
}

/// Sites read from files only can't have updates ticked: say so, with the fix.
fn files_only_notice(ui: &mut egui::Ui, sites: usize, running: bool, need_mysql: bool, acts: &mut WpActs) {
    if sites == 0 {
        return;
    }
    ui::card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(crate::trf!(
                    "{sites} site(s) were read from files only (WP-CLI couldn't load them), so their updates can't be selected. Start MySQL and audit again.",
                    sites
                ))
                .color(ui::pal().warn),
            );
            if need_mysql && ui::secondary(ui, "Start MySQL").clicked() {
                acts.start_mysql = true;
            }
            if ui::button(ui, "Audit again", ui::Kind::Secondary, !running).clicked() {
                acts.audit_all = true;
            }
        });
    });
    ui.add_space(ui::S2);
}

/// One plugin or theme on one site.
struct CompRow {
    name: String,
    slug: String,
    site: String,
    version: String,
    latest: String,
    status: Status,
    vulns: usize,
    can_update: bool,
    /// Read from its files (no WP-CLI), so nothing can be updated.
    files_only: bool,
}

fn comp_rows(audits: &HashMap<String, SiteAudit>, cache: &Cache, sites: &[String], themes: bool, show_current: bool) -> Vec<CompRow> {
    let kind = if themes { ItemKind::Theme } else { ItemKind::Plugin };
    let mut rows = Vec::new();
    for site in sites {
        let Some(a) = audits.get(site) else { continue };
        let can: HashSet<(ItemKind, String)> = wpm::updatable(a, cache).into_iter().map(|i| (i.kind, i.slug)).collect();
        for c in a.components.iter().filter(|c| (c.kind == CompKind::Theme) == themes) {
            let (st, latest) = wpm::comp_status(c, cache);
            let vulns = wpm::comp_vulns(c, cache).len();
            if !show_current && !outdated(st) && st != Status::Closed && vulns == 0 {
                continue;
            }
            rows.push(CompRow {
                name: if c.name.is_empty() { c.slug.clone() } else { c.name.clone() },
                slug: c.slug.clone(),
                site: site.clone(),
                version: c.version.clone().unwrap_or_default(),
                latest: latest.unwrap_or_default(),
                status: st,
                vulns,
                can_update: can.contains(&(kind, c.slug.clone())),
                files_only: a.method != "wp-cli",
            });
        }
    }
    rows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.site.cmp(&b.site)));
    rows
}

#[derive(Default)]
struct WpActs {
    audit_all: bool,
    audit_one: Option<usize>,
    install_cli: bool,
    start_mysql: bool,
    update: bool,
    update_sites: Vec<String>,
    rollback: Option<(String, String)>,
}

impl App {
    /// WordPress projects and PHP/static ones holding WordPress, minus those excluded in their settings.
    fn wp_projects(&self) -> Vec<usize> {
        self.wp_candidates().into_iter().filter(|i| self.msites[*i].in_module(ModuleKind::WordPress)).collect()
    }

    /// Including excluded ones.
    fn wp_candidates(&self) -> Vec<usize> {
        (0..self.msites.len())
            .filter(|i| {
                let s = &self.msites[*i];
                s.kind == SiteKind::WordPress
                    || (matches!(s.kind, SiteKind::Php | SiteKind::Static) && Path::new(&s.root).join("wp-includes").join("version.php").is_file())
            })
            .collect()
    }

    fn wp_target(&mut self, i: usize) -> wpm::Target {
        let s = self.msites[i].clone();
        let web_up = self.is_running(s.webservice.kind());
        let web = (web_up && s.enabled && s.has_address()).then(|| {
            let https = s.url(&self.settings).starts_with("https://");
            let port = if https { s.https_port(&self.settings) } else { s.http_port(&self.settings) };
            (s.host.trim().to_string(), port, https, s.url_path.clone())
        });
        let site_url = (!s.url_path.is_empty() && s.has_address()).then(|| s.url(&self.settings));
        wpm::Target { name: s.name.clone(), root: s.root.clone().into(), web, site_url }
    }

    fn start_wp_audit(&mut self, list: Vec<usize>) {
        if self.screenshot.is_some() || list.is_empty() {
            return;
        }
        let targets: Vec<wpm::Target> = list.into_iter().map(|i| self.wp_target(i)).collect();
        let wp = match wpm::wpcli::Wp::new(&self.settings) {
            Ok(w) => Some(w),
            Err(e) => {
                self.notify_error(crate::trf!("{e} The audit reads the sites' files instead, without update or database information.", e));
                None
            }
        };
        self.add_log(format!("WordPress audit started ({} site(s))", targets.len()));
        self.wp.audit(targets, wp, self.wp.integrity, 3, self.ctx.clone());
    }

    /// What's ticked, or (`all_in` not empty) everything those sites can update.
    fn start_wp_update(&mut self, all_in: &[String]) {
        self.msites = crate::sites::module_sites(&self.sites);
        if self.screenshot.is_some() {
            return;
        }
        let wp = match wpm::wpcli::Wp::new(&self.settings) {
            Ok(w) => w,
            Err(e) => return self.notify_error(e),
        };
        let audits = self.wp.audits.lock().map(|m| m.clone()).unwrap_or_default();
        let cache = self.wp.cache.lock().map(|c| c.clone()).unwrap_or_default();
        let mut jobs = Vec::new();
        for i in self.wp_projects() {
            let name = self.msites[i].name.clone();
            let whole = !all_in.is_empty();
            let skip = if whole { !all_in.contains(&name) } else { self.wp.site_filter.as_ref().is_some_and(|o| o != &name) };
            if skip {
                continue;
            }
            let Some(a) = audits.get(&name) else { continue };
            let items: Vec<_> = match whole {
                true => wpm::updatable(a, &cache),
                false => wpm::updatable(a, &cache).into_iter().filter(|it| self.wp.picks.contains(&(name.clone(), it.kind, it.slug.clone()))).collect(),
            };
            if items.is_empty() {
                continue;
            }
            let target = self.wp_target(i);
            let mode = if crate::git::in_repo(&target.root) { self.wp.git_mode } else { GitMode::None };
            jobs.push(wpm::Job { target, items, mode });
        }
        if jobs.is_empty() {
            return;
        }
        let n: usize = jobs.iter().map(|j| j.items.len()).sum();
        self.add_log(format!("WordPress update started: {n} item(s) on {} site(s)", jobs.len()));
        for job in &jobs {
            for item in &job.items {
                self.wp.picks.remove(&(job.target.name.clone(), item.kind, item.slug.clone()));
            }
        }
        let git = crate::git::git_bin(&self.settings.root);
        self.wp.update(jobs, wp, git, self.wp.integrity, self.ctx.clone());
    }

    fn start_wp_rollback(&mut self, site: &str, id: &str) {
        self.msites = crate::sites::module_sites(&self.sites);
        let Some(i) = self.wp_projects().into_iter().find(|i| self.msites[*i].name == site) else {
            return self.notify_error(crate::trf!("The project {site} no longer exists.", site));
        };
        let wp = match wpm::wpcli::Wp::new(&self.settings) {
            Ok(w) => w,
            Err(e) => return self.notify_error(e),
        };
        let target = self.wp_target(i);
        self.add_log(format!("WordPress rollback of {site} ({id}) started"));
        let git = crate::git::git_bin(&self.settings.root);
        self.wp.rollback(target, id, wp, git, self.ctx.clone());
    }

    pub(crate) fn report_wp_audit(&mut self) {
        let msg = self.wp.run.lock().ok().and_then(|mut r| r.finished.take());
        if let Some(m) = msg {
            self.add_log(m.clone());
            self.notify(m);
        }
        // Once per session: keep `wp` working in terminals (wp.bat follows the PHP in use).
        if !self.wp.cli_setup_checked && self.screenshot.is_none() {
            self.wp.cli_setup_checked = true;
            if tools::path(&self.settings.root, Tool::WpCli).is_some() {
                self.setup_wp_command(false);
            }
        }
        let note = self.wp.cli_note.lock().ok().and_then(|mut n| n.take());
        match note {
            Some(Ok(m)) => {
                self.add_log(m.clone());
                self.notify(m);
            }
            Some(Err(e)) => self.notify_error(e),
            None => {}
        }
    }

    /// bin\wp-cli\wp.bat with Localwi's PHP, on the user's PATH for new terminals. `announce`:
    /// report even when PATH already had it.
    pub(crate) fn setup_wp_command(&mut self, announce: bool) {
        let dir = match wpm::wpcli::write_shim(&self.settings) {
            Ok(d) => d,
            Err(e) => {
                // No PHP yet: wp.bat is written when the module opens with PHP installed.
                if announce {
                    self.notify_error(crate::trf!("WP-CLI is installed, but the wp command isn't ready: {e}", e));
                }
                return;
            }
        };
        let note = self.wp.cli_note.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let msg = match services::add_to_user_path(&dir) {
                Ok(true) => Some(Ok(crate::trf!("WP-CLI is ready: {dir} was added to your PATH, so \"wp\" works in new terminals.", dir = dir.display()))),
                Ok(false) if announce => Some(Ok(crate::i18n::trs("WP-CLI is ready: \"wp\" works in new terminals.").to_string())),
                Ok(false) => None,
                Err(e) => Some(Err(crate::trf!("Couldn't add {dir} to your PATH: {e}", dir = dir.display(), e))),
            };
            if let (Some(m), Ok(mut n)) = (msg, note.lock()) {
                *n = Some(m);
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn page_wordpress(&mut self, ui: &mut egui::Ui) {
        self.msites = crate::sites::module_sites(&self.sites);
        let running = self.wp.running();
        let candidates = self.wp_candidates();
        let projects: Vec<usize> = candidates.iter().copied().filter(|i| self.msites[*i].in_module(ModuleKind::WordPress)).collect();
        let left_out = candidates.len() - projects.len();
        // Picks of an excluded or removed project no longer count.
        {
            let sites = &self.msites;
            self.wp.picks.retain(|p| projects.iter().any(|i| sites[*i].name == p.0));
            self.wp.chosen.retain(|n| projects.iter().any(|i| &sites[*i].name == n));
        }
        // A filter whose site is gone resets to all sites.
        if self.wp.site_filter.as_ref().is_some_and(|s| !projects.iter().any(|i| &self.msites[*i].name == s)) {
            self.wp.site_filter = None;
        }
        let picked = self.wp.picks.iter().filter(|p| self.wp.site_filter.as_ref().is_none_or(|s| *s == p.0)).count();
        let audits = self.wp.audits.lock().map(|m| m.clone()).unwrap_or_default();
        let cache = self.wp.cache.lock().map(|c| c.clone()).unwrap_or_default();
        let chosen = self.wp.site_filter.clone();
        let bulk = chosen.as_ref().and_then(|s| audits.get(s)).map(|a| wpm::updatable(a, &cache).len()).unwrap_or(0);
        // Sites ticked in the Sites tab, and everything they can update.
        let mut chosen_list: Vec<String> = self.wp.chosen.iter().cloned().collect();
        chosen_list.sort();
        let chosen_bulk: usize = chosen_list.iter().filter_map(|s| audits.get(s)).map(|a| wpm::updatable(a, &cache).len()).sum();
        let run = self.wp.run.lock().map(|r| r.clone()).unwrap_or_default();
        let mut acts = WpActs::default();
        page_header(ui, "WordPress", Some("Every WordPress project, audited and updated at once."), |ui| {
            let audit_label = if running {
                "Working...".to_string()
            } else if let Some(name) = &chosen {
                crate::trf!("Audit {name}", name)
            } else if chosen_list.is_empty() {
                crate::i18n::trs("Audit all").to_string()
            } else {
                crate::trf!("Audit selected ({n})", n = chosen_list.len())
            };
            if let Some(cancel) = &run.cancel {
                cancel.button(ui);
            } else if ui::button(ui, &audit_label, ui::Kind::Primary, !running && !projects.is_empty())
                .on_hover_text(crate::i18n::tr("Audits the filtered site, the checked ones, or all."))
                .clicked()
            {
                acts.audit_all = true;
            }
            let label = if picked > 0 { crate::trf!("Update selected ({picked})", picked) } else { crate::i18n::tr("Update selected") };
            if ui::button(ui, &label, ui::Kind::Secondary, !running && picked > 0)
                .on_hover_text(crate::i18n::tr("Updates core, plugins and themes one at a time, site by site."))
                .clicked()
            {
                acts.update = true;
            }
            if let Some(s) = &chosen {
                let label = crate::trf!("Update all in {s} ({bulk})", s, bulk);
                if ui::button(ui, &label, ui::Kind::Secondary, !running && bulk > 0)
                    .on_hover_text(crate::i18n::tr("Updates everything WP-CLI offers for this site: core, plugins and themes."))
                    .clicked()
                {
                    acts.update_sites = vec![s.clone()];
                }
            }
            if !chosen_list.is_empty() {
                let label = crate::trf!("Update all in {sites} site(s) ({n})", sites = chosen_list.len(), n = chosen_bulk);
                if ui::button(ui, &label, ui::Kind::Secondary, !running && chosen_bulk > 0)
                    .on_hover_text(crate::i18n::tr("Updates core, plugins and themes of the ticked sites, one site at a time."))
                    .clicked()
                {
                    acts.update_sites = chosen_list.clone();
                }
            }
        });

        let wp_cli = tools::path(&self.settings.root, Tool::WpCli).is_some();
        let php = services::exe_path(&self.settings, ServiceKind::Php).is_some();
        let mysql_up = self.is_running(ServiceKind::MySql);
        let mysql_installed = self.installed(ServiceKind::MySql);
        let web_up = self.is_running(ServiceKind::Nginx);
        let cli_job = self.tool_jobs.lock().ok().and_then(|j| j.get(&Tool::WpCli).cloned());
        // Opening the module installs WP-CLI, once per session (a failed download isn't retried).
        if !wp_cli && cli_job.is_none() && !self.wp.cli_auto_install && self.screenshot.is_none() {
            self.wp.cli_auto_install = true;
            self.install_tool(Tool::WpCli);
        }
        // PHP arrived after WP-CLI: the wp command can be made now.
        if wp_cli
            && php
            && self.screenshot.is_none()
            && !tools::dir(&self.settings.root, Tool::WpCli).join(if cfg!(windows) { "wp.bat" } else { "wp" }).is_file()
        {
            self.setup_wp_command(false);
        }

        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        let runs = self.wp.runs.lock().map(|r| r.clone()).unwrap_or_default();
        // A removed or renamed site closes its details.
        if self.wp.selected.as_ref().is_some_and(|s| !projects.iter().any(|i| &self.msites[*i].name == s)) {
            self.wp.selected = None;
        }

        ui::page_scroll(ui, "wordpress", |ui| {
            if !wp_cli || !php || (mysql_installed && !mysql_up) || !web_up {
                ui::card(ui, |ui| {
                    ui::section(ui, "Before auditing");
                    ui.add_space(ui::S2);
                    if !php {
                        ui.label(RichText::new(crate::i18n::tr("PHP isn't installed: WP-CLI runs with Localwi's PHP.")).color(ui::pal().warn));
                    }
                    if !wp_cli {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(crate::i18n::tr("WP-CLI isn't installed; without it only the files are read, and nothing can be updated."))
                                    .color(ui::pal().warn),
                            );
                            match &cli_job {
                                Some(tools::State::Working(m)) => {
                                    ui.label(ui::muted(m));
                                }
                                _ => {
                                    if ui::secondary(ui, "Install WP-CLI").clicked() {
                                        acts.install_cli = true;
                                    }
                                }
                            }
                        });
                    }
                    if mysql_installed && !mysql_up {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(crate::i18n::tr("MySQL isn't running: WP-CLI needs the sites' databases.")).color(ui::pal().warn));
                            if ui::secondary(ui, "Start MySQL").clicked() {
                                acts.start_mysql = true;
                            }
                        });
                    }
                    if !web_up {
                        ui.label(ui::muted("The webservice isn't running, so the \"does it answer\" check is skipped."));
                    }
                });
                ui.add_space(ui::S4);
            }

            if running {
                ui::card(ui, |ui| {
                    ui::section(ui, "Working");
                    let mut steps: Vec<(&String, &String)> = run.steps.iter().collect();
                    steps.sort();
                    for (n, s) in steps {
                        ui::busy_label(ui, format!("{n}: {s}..."));
                    }
                    if !run.phase.is_empty() {
                        ui::busy_label(ui, run.phase.clone());
                    }
                });
                ui.add_space(ui::S4);
            }

            if projects.is_empty() {
                ui::card(ui, |ui| {
                    ui.label(ui::muted("No WordPress projects yet. Add one with the WordPress template, or a PHP project holding WordPress."));
                    if left_out > 0 {
                        ui.label(ui::small_muted(crate::trf!("{left_out} project(s) left out of this module (in the project's settings).", left_out)));
                    }
                });
                return;
            }

            self.wp_options(ui);
            let before = self.wp.site_filter.clone();
            ui.horizontal_wrapped(|ui| {
                ui::project_combo(ui, "wp_project", &mut self.wp.site_filter, projects.iter().map(|i| self.msites[*i].name.as_str()));
                if self.wp.selected.is_none() && matches!(self.wp.tab, Tab::Core | Tab::Plugins | Tab::Themes) {
                    ui.label(ui::muted("Status"));
                    egui::ComboBox::from_id_salt("wp_status").selected_text(crate::i18n::tr(self.wp.status_filter.label())).show_ui(ui, |ui| {
                        for st in wpm::StatusFilter::ALL {
                            ui.selectable_value(&mut self.wp.status_filter, st, crate::i18n::tr(st.label()));
                        }
                    });
                }
            });
            if before != self.wp.site_filter {
                self.wp.selected = None;
                self.wp.open_run = None;
            }
            let projects: Vec<_> = projects.iter().copied().filter(|i| self.wp.site_filter.as_ref().is_none_or(|p| p == &self.msites[*i].name)).collect();
            ui.add_space(ui::S3);

            if let Some(site) = self.wp.selected.clone() {
                if let Some(i) = projects.iter().copied().find(|i| self.msites[*i].name == site) {
                    self.wp_site_view(ui, i, &audits, &cache, &today, running, &mut acts);
                    return;
                }
            }

            let mut tab = self.wp.tab;
            ui::tab_bar(
                ui,
                &mut tab,
                &[(Tab::Sites, "Sites"), (Tab::Core, "Core"), (Tab::Plugins, "Plugins"), (Tab::Themes, "Themes"), (Tab::History, "History")],
            );
            self.wp.tab = tab;
            let names: Vec<String> = projects.iter().map(|i| self.msites[*i].name.clone()).collect();
            let need_mysql = mysql_installed && !mysql_up;
            match tab {
                Tab::Sites => self.wp_sites_tab(ui, &projects, &audits, &cache, &run, &runs, &today, running, &mut acts),
                Tab::Core => self.wp_core_tab(ui, &names, &audits, &cache, running, need_mysql, &mut acts),
                Tab::Plugins => self.wp_comps_tab(ui, &names, &audits, &cache, false, running, need_mysql, &mut acts),
                Tab::Themes => self.wp_comps_tab(ui, &names, &audits, &cache, true, running, need_mysql, &mut acts),
                Tab::History => self.wp_history_tab(ui, &runs, running),
            }
            if left_out > 0 && matches!(tab, Tab::Sites) {
                ui.add_space(ui::S2);
                ui.label(ui::small_muted(crate::trf!("{left_out} project(s) left out of this module (in the project's settings).", left_out)));
            }
        });

        self.wp_rollback_confirm(ui.ctx(), &runs, &mut acts);

        if acts.install_cli {
            self.install_tool(Tool::WpCli);
        }
        if acts.start_mysql {
            self.start_service(ServiceKind::MySql);
        }
        if acts.audit_all {
            self.start_wp_audit(crate::modules::audit_targets(
                projects.iter().map(|&i| (i, self.msites[i].name.as_str())),
                self.wp.site_filter.as_deref(),
                &self.wp.chosen,
            ));
        }
        if let Some(i) = acts.audit_one {
            self.start_wp_audit(vec![i]);
        }
        if acts.update {
            self.start_wp_update(&[]);
        }
        if !acts.update_sites.is_empty() {
            self.start_wp_update(&acts.update_sites);
        }
        if let Some((site, id)) = acts.rollback {
            self.start_wp_rollback(&site, &id);
        }
    }

    fn wp_options(&mut self, ui: &mut egui::Ui) {
        let sw = |ui: &mut egui::Ui, on: &mut bool, text: &str, tip: &str| {
            if ui::toggle(ui, *on).on_hover_text(crate::i18n::tr(tip)).clicked() {
                *on = !*on;
            }
            ui.label(ui::muted(text)).on_hover_text(crate::i18n::tr(tip));
            ui.add_space(ui::S4);
        };
        // What is shown and audited, then how updates run.
        ui.horizontal(|ui| {
            sw(ui, &mut self.wp.show_current, crate::i18n::trs("Show up to date"), crate::i18n::trs("Also list the plugins and themes that need nothing."));
            sw(
                ui,
                &mut self.wp.integrity,
                crate::i18n::trs("Check file integrity"),
                crate::i18n::trs("Audits also compare the files with wordpress.org's checksums (slower)."),
            );
        });
        ui.add_space(ui::S2);
        ui.horizontal(|ui| {
            ui.label(ui::muted("Git"));
            egui::ComboBox::from_id_salt("wp_git_mode")
                .selected_text(crate::i18n::tr(self.wp.git_mode.label()))
                .width(200.0)
                .show_ui(ui, |ui| {
                    for m in GitMode::ALL {
                        ui.selectable_value(&mut self.wp.git_mode, m, crate::i18n::tr(m.label()));
                    }
                })
                .response
                .on_hover_text(crate::i18n::tr("For sites in a git repository. Others are updated without commits."));
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn wp_sites_tab(
        &mut self,
        ui: &mut egui::Ui,
        projects: &[usize],
        audits: &HashMap<String, SiteAudit>,
        cache: &Cache,
        run: &wpm::Run,
        runs: &[RunRecord],
        today: &str,
        running: bool,
        acts: &mut WpActs,
    ) {
        let rows: Vec<usize> = projects.to_vec();
        let mut open: Option<String> = None;
        let keys: Vec<String> = rows.iter().map(|i| self.msites[*i].name.clone()).collect();
        ui.horizontal(|ui| {
            let n = self.wp.chosen.len();
            ui.label(ui::muted(if n > 0 {
                crate::trf!("{n} site(s) selected: Audit and Update all work on these.", n)
            } else {
                crate::i18n::trs("Tick sites to audit or update only them.").to_string()
            }));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui::select_all(ui, &mut self.wp.chosen, &keys, crate::i18n::trs("Select every site"))
            });
        });
        ui.add_space(ui::S2);
        ui::table(
            ui,
            &[
                ui::col("", 0.4).min_w(44.0),
                ui::col("Site", 1.8),
                ui::col("Versions", 1.2),
                ui::col("Updates", 1.0),
                ui::col("Attention", 1.4),
                ui::col("Audited", 1.4),
                ui::col("", 1.2),
            ],
            rows.len(),
            56.0,
            |ui, r, c| {
                let s = &self.msites[rows[r]];
                let a = audits.get(&s.name);
                match c {
                    0 => ui::pick_box(ui, &mut self.wp.chosen, &s.name),
                    1 => ui::stacked(ui, |ui| {
                        ui.label(RichText::new(&s.name).family(ui::semibold()));
                        ui.label(ui::small_muted(format!("{}{}", s.host, s.url_path)));
                    }),
                    2 => ui::stacked(ui, |ui| {
                        let core = a.and_then(|a| a.core.clone()).unwrap_or_else(|| "-".into());
                        let short = if a.is_some_and(|a| a.classicpress) { "CP" } else { "WP" };
                        match a.and_then(|a| wpm::updatable(a, cache).into_iter().find(|i| i.kind == ItemKind::Core)).and_then(|i| i.to) {
                            Some(to) => ui.label(RichText::new(format!("{short} {core} \u{2192} {to}")).color(ui::pal().warn)),
                            None => ui.label(format!("{short} {core}")),
                        };
                        ui.label(ui::small_muted(format!("PHP {}", a.and_then(|a| a.php.clone()).unwrap_or_else(|| "-".into()))));
                    }),
                    3 => {
                        let n = a.map(|a| wpm::updatable(a, cache).len()).unwrap_or(0);
                        let picked = self.wp.picks.iter().filter(|p| p.0 == s.name).count();
                        ui::stacked(ui, |ui| {
                            ui.label(if n > 0 { RichText::new(n.to_string()).color(ui::pal().warn) } else { ui::muted("-") });
                            if picked > 0 {
                                ui.label(ui::small_muted(crate::trf!("{picked} selected", picked)));
                            }
                        });
                    }
                    4 => {
                        if let Some(step) = run.steps.get(&s.name) {
                            ui::busy_label(ui, step.clone());
                        } else if let Some(a) = a {
                            let found = wpm::findings(a, cache, today);
                            let crit = found.iter().filter(|f| wpm::level(f.weight) == 2).count();
                            let warn = found.iter().filter(|f| wpm::level(f.weight) == 1).count();
                            ui::stacked(ui, |ui| {
                                if crit + warn == 0 {
                                    ui.label(RichText::new(crate::i18n::tr("All good")).color(ui::pal().ok));
                                }
                                if crit > 0 {
                                    ui.label(RichText::new(crate::trf!("{crit} critical", crit)).color(ui::pal().danger));
                                }
                                if warn > 0 {
                                    ui.label(RichText::new(crate::trf!("{warn} warning(s)", warn)).color(ui::pal().warn).size(if crit > 0 {
                                        ui::T_SMALL
                                    } else {
                                        14.0
                                    }));
                                }
                            });
                        } else {
                            ui.label(ui::muted("-"));
                        }
                    }
                    5 => ui::stacked(ui, |ui| {
                        // "2026-11-17 17:58": the day, then the time.
                        match a.and_then(|a| a.at.split_once(' ').map(|(d, t)| (d.to_string(), t.to_string()))) {
                            Some((day, time)) => {
                                ui.label(day);
                                let mut note = time;
                                if a.is_some_and(|a| a.method != "wp-cli") {
                                    note += crate::i18n::trs(" \u{b7} files only");
                                }
                                let failed = runs
                                    .iter()
                                    .rev()
                                    .find(|r| r.site == s.name)
                                    .is_some_and(|r| r.broke_site() || r.error.is_some() || r.count(ItemStatus::Failed) > 0);
                                if failed {
                                    ui.label(RichText::new(crate::trf!("{note} \u{b7} last update failed", note)).size(ui::T_SMALL).color(ui::pal().danger));
                                } else {
                                    ui.label(ui::small_muted(note));
                                }
                            }
                            None => {
                                ui.label(ui::muted(crate::i18n::tr("Not yet")));
                            }
                        }
                    }),
                    _ => {
                        // Right-aligned: added right to left.
                        if ui::button(ui, "Audit", ui::Kind::Secondary, !running).clicked() {
                            acts.audit_one = Some(rows[r]);
                        }
                        if a.is_some() && ui::secondary(ui, "Details").clicked() {
                            open = Some(s.name.clone());
                        }
                    }
                }
            },
        );
        if open.is_some() {
            self.wp.site_filter.clone_from(&open);
            self.wp.selected = open;
        }
    }

    /// One site: updates, issues, plugins and themes.
    #[allow(clippy::too_many_arguments)]
    fn wp_site_view(&mut self, ui: &mut egui::Ui, i: usize, audits: &HashMap<String, SiteAudit>, cache: &Cache, today: &str, running: bool, acts: &mut WpActs) {
        let s = self.msites[i].clone();
        ui.horizontal(|ui| {
            if ui::secondary(ui, "\u{2190} All sites").clicked() {
                self.wp.selected = None;
                self.wp.site_filter = None;
            }
        });
        ui.add_space(ui::S2);
        ui.horizontal(|ui| {
            ui::title(ui, &s.name);
            ui.label(ui::muted(format!("{}{}", s.host, s.url_path)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::button(ui, "Audit", ui::Kind::Secondary, !running).clicked() {
                    acts.audit_one = Some(i);
                }
            });
        });
        let Some(a) = audits.get(&s.name) else {
            ui.label(ui::muted("Not audited yet."));
            return;
        };
        ui.label(ui::small_muted(crate::trf!(
            "{core} {version}  \u{b7}  PHP {php}  \u{b7}  audited {when} with {how}",
            core = wpm::core_name(a),
            version = a.core.clone().unwrap_or_else(|| "?".into()),
            php = a.php.clone().unwrap_or_else(|| "?".into()),
            when = a.at,
            how = if a.method == "wp-cli" { "WP-CLI" } else { crate::i18n::trs("the files only") }
        )));
        ui.add_space(ui::S4);

        let items = wpm::updatable(a, cache);
        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui::section(ui, "Updates");
                let keys: Vec<Pick> = items.iter().map(|it| (s.name.clone(), it.kind, it.slug.clone())).collect();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui::select_all(ui, &mut self.wp.picks, &keys, crate::i18n::trs("Select all"))
                });
            });
            ui.add_space(ui::S2);
            if items.is_empty() {
                ui.label(ui::muted(if a.method == "wp-cli" {
                    crate::i18n::trs("Everything is up to date.")
                } else {
                    crate::i18n::trs("Updates need WP-CLI to load the site (its database must be reachable).")
                }));
                return;
            }
            ui::table(
                ui,
                &[ui::col("", 0.4).min_w(44.0), ui::col("Item", 2.6), ui::col("Type", 1.0), ui::col("Installed", 1.1), ui::col("Available", 1.1)],
                items.len(),
                52.0,
                |ui, r, c| {
                    let it = &items[r];
                    match c {
                        0 => ui::pick_box(ui, &mut self.wp.picks, &(s.name.clone(), it.kind, it.slug.clone())),
                        1 => {
                            ui::lines(ui, RichText::new(it.display()).family(ui::semibold()), 2);
                        }
                        2 => {
                            ui.label(ui::muted(it.kind.label()));
                        }
                        3 => {
                            ui.label(it.from.clone().unwrap_or_default());
                        }
                        _ => {
                            ui.label(RichText::new(it.to.clone().unwrap_or_default()).color(ui::pal().warn));
                        }
                    }
                },
            );
        });
        ui.add_space(ui::S4);

        // Needs attention (updates are listed above).
        let found: Vec<wpm::Finding> =
            wpm::findings(a, cache, today).into_iter().filter(|f| !(matches!(f.area, "Core" | "Plugin" | "Theme") && f.text.contains('\u{2192}'))).collect();
        ui::card(ui, |ui| {
            ui::section(ui, "Needs attention");
            ui.add_space(ui::S2);
            if found.is_empty() {
                ui.label(RichText::new(crate::i18n::tr("Nothing needs attention.")).color(ui::pal().ok));
                return;
            }
            ui::table(ui, &[ui::col("Area", 1.1), ui::col("Item", 1.8), ui::col("Detail", 4.2), ui::col("", 0.7)], found.len(), 56.0, |ui, r, c| {
                let f = &found[r];
                match c {
                    0 => {
                        ui.label(RichText::new(f.area).color(level_color(wpm::level(f.weight))));
                    }
                    1 => {
                        ui::lines(ui, RichText::new(&f.subject).family(ui::semibold()), 2);
                    }
                    2 => {
                        ui::lines(ui, ui::muted(&f.text), 2);
                    }
                    _ => {
                        if let Some(l) = &f.link {
                            if ui::secondary(ui, "Read").on_hover_text(l).clicked() {
                                services::open_url(l);
                            }
                        }
                    }
                }
            });
        });
        ui.add_space(ui::S4);

        for themes in [false, true] {
            let list: Vec<&wpm::audit::Component> = a
                .components
                .iter()
                .filter(|c| (c.kind == CompKind::Theme) == themes)
                .filter(|c| {
                    let st = wpm::comp_status(c, cache).0;
                    self.wp.show_current || outdated(st) || st == Status::Closed || !wpm::comp_vulns(c, cache).is_empty()
                })
                .collect();
            let total = a.components.iter().filter(|c| (c.kind == CompKind::Theme) == themes).count();
            ui::card(ui, |ui| {
                ui::section(ui, &format!("{} ({total})", if themes { crate::i18n::tr("Themes") } else { crate::i18n::tr("Plugins") }));
                ui.add_space(ui::S2);
                if list.is_empty() {
                    ui.label(ui::muted("All up to date. Turn on \"Show up to date\" to list them."));
                    return;
                }
                ui::table(
                    ui,
                    &[ui::col("Name", 2.6), ui::col("Installed", 1.1), ui::col("Latest", 1.1), ui::col("Status", 1.5), ui::col("Vulns", 0.7)],
                    list.len(),
                    52.0,
                    |ui, r, col| {
                        let c = list[r];
                        let (st, latest) = wpm::comp_status(c, cache);
                        match col {
                            0 => {
                                let name = if c.name.is_empty() { c.slug.clone() } else { c.name.clone() };
                                let text =
                                    if c.active() { RichText::new(name).family(ui::semibold()) } else { ui::muted(crate::trf!("{name} (inactive)", name)) };
                                ui::lines(ui, text, 2);
                            }
                            1 => {
                                ui::lines(ui, c.version.clone().unwrap_or_default(), 2);
                            }
                            2 => {
                                ui.label(latest.unwrap_or_default());
                            }
                            3 => {
                                ui::lines(ui, RichText::new(st.label()).color(status_color(st)), 2);
                            }
                            _ => {
                                let n = wpm::comp_vulns(c, cache).len();
                                ui.label(if n > 0 { RichText::new(n.to_string()).color(ui::pal().danger) } else { ui::muted("0") });
                            }
                        }
                    },
                );
            });
            ui.add_space(ui::S4);
        }

        if let Some(h) = &a.health {
            let checks: Vec<String> = h.checks.iter().map(|(p, c, n)| if n.is_empty() { format!("{p} {c}") } else { format!("{p} {c} ({n})") }).collect();
            ui.label(ui::small_muted(crate::trf!("Health: {list}", list = checks.join(", "))));
        }
        if let Some(i) = &a.integrity {
            if !i.no_reference.is_empty() {
                ui.label(ui::small_muted(crate::trf!("No wordpress.org checksums for: {list}", list = i.no_reference.join(", "))));
            }
        }
    }

    /// Core of every site with an update (all with "Show up to date").
    #[allow(clippy::too_many_arguments)]
    fn wp_core_tab(
        &mut self,
        ui: &mut egui::Ui,
        sites: &[String],
        audits: &HashMap<String, SiteAudit>,
        cache: &Cache,
        running: bool,
        need_mysql: bool,
        acts: &mut WpActs,
    ) {
        if audits.is_empty() {
            ui::card(ui, |ui| {
                ui.label(ui::muted("Audit the sites to see their WordPress versions here."));
            });
            return;
        }
        struct Row {
            site: String,
            name: &'static str,
            version: String,
            latest: String,
            status: Status,
            vulns: usize,
            /// The core slug, when it can be updated from here.
            pick: Option<String>,
            files_only: bool,
        }
        let rows: Vec<Row> = sites
            .iter()
            .filter_map(|site| {
                let a = audits.get(site)?;
                let (st, latest) = wpm::core_status(a, cache);
                let vulns = wpm::core_vulns(a, cache).len();
                if !self.wp.status_filter.matches(st)
                    || (self.wp.status_filter == wpm::StatusFilter::All && !self.wp.show_current && !outdated(st) && vulns == 0)
                {
                    return None;
                }
                Some(Row {
                    site: site.clone(),
                    name: wpm::core_name(a),
                    version: a.core.clone().unwrap_or_default(),
                    latest: latest.unwrap_or_default(),
                    status: st,
                    vulns,
                    pick: wpm::updatable(a, cache).into_iter().find(|i| i.kind == ItemKind::Core).map(|i| i.slug),
                    files_only: a.method != "wp-cli",
                })
            })
            .collect();
        let keys: Vec<Pick> = rows.iter().filter_map(|r| r.pick.clone().map(|slug| (r.site.clone(), ItemKind::Core, slug))).collect();
        ui::hidden_selection(ui, &self.wp.picks, &keys, |p| self.wp.site_filter.as_ref().is_none_or(|s| s == &p.0));
        let outdated_n = rows.iter().filter(|r| outdated(r.status)).count();
        let locked = rows.iter().filter(|r| r.files_only && outdated(r.status)).count();
        files_only_notice(ui, locked, running, need_mysql, acts);
        ui.horizontal(|ui| {
            ui.label(ui::muted(if rows.is_empty() {
                crate::i18n::trs("No matching core versions.").to_string()
            } else {
                update_count(outdated_n, keys.len())
            }));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui::select_all(ui, &mut self.wp.picks, &keys, crate::i18n::trs("Select every update"))
            });
        });
        ui.add_space(ui::S2);
        if rows.is_empty() {
            return;
        }
        ui::table(
            ui,
            &[
                ui::col("", 0.4).min_w(44.0),
                ui::col("Site", 1.8),
                ui::col("Core", 1.2),
                ui::col("Installed", 1.0),
                ui::col("Latest", 1.0),
                ui::col("Status", 1.5),
                ui::col("Vulns", 0.7),
            ],
            rows.len(),
            52.0,
            |ui, r, c| {
                let row = &rows[r];
                match c {
                    0 => {
                        if let Some(slug) = &row.pick {
                            ui::pick_box(ui, &mut self.wp.picks, &(row.site.clone(), ItemKind::Core, slug.clone()));
                        } else if outdated(row.status) {
                            locked_box(ui, row.files_only);
                        }
                    }
                    1 => {
                        ui::lines(ui, RichText::new(&row.site).family(ui::semibold()), 2);
                    }
                    2 => {
                        ui.label(ui::muted(row.name));
                    }
                    3 => {
                        ui.label(&row.version);
                    }
                    4 => {
                        ui.label(&row.latest);
                    }
                    5 => {
                        ui::lines(ui, RichText::new(row.status.label()).color(status_color(row.status)), 2);
                    }
                    _ => {
                        ui.label(if row.vulns > 0 { RichText::new(row.vulns.to_string()).color(ui::pal().danger) } else { ui::muted("0") });
                    }
                }
            },
        );
    }

    /// Plugins (or themes) across sites, one row per site.
    #[allow(clippy::too_many_arguments)]
    fn wp_comps_tab(
        &mut self,
        ui: &mut egui::Ui,
        sites: &[String],
        audits: &HashMap<String, SiteAudit>,
        cache: &Cache,
        themes: bool,
        running: bool,
        need_mysql: bool,
        acts: &mut WpActs,
    ) {
        let kind = if themes { ItemKind::Theme } else { ItemKind::Plugin };
        let mut rows = comp_rows(audits, cache, sites, themes, self.wp.show_current || self.wp.status_filter != wpm::StatusFilter::All);
        rows.retain(|r| self.wp.status_filter.matches(r.status));
        if audits.is_empty() {
            ui::card(ui, |ui| {
                ui.label(ui::muted("Audit the sites to see their plugins and themes here."));
            });
            return;
        }
        let keys: Vec<Pick> = rows.iter().filter(|r| r.can_update).map(|r| (r.site.clone(), kind, r.slug.clone())).collect();
        ui::hidden_selection(ui, &self.wp.picks, &keys, |p| self.wp.site_filter.as_ref().is_none_or(|s| s == &p.0));
        let outdated_n = rows.iter().filter(|r| outdated(r.status)).count();
        let locked: HashSet<&str> = rows.iter().filter(|r| r.files_only && outdated(r.status)).map(|r| r.site.as_str()).collect();
        files_only_notice(ui, locked.len(), running, need_mysql, acts);
        ui.horizontal(|ui| {
            ui.label(ui::muted(if rows.is_empty() { crate::i18n::trs("No matching components.").to_string() } else { update_count(outdated_n, keys.len()) }));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui::select_all(ui, &mut self.wp.picks, &keys, crate::i18n::trs("Select every update"))
            });
        });
        ui.add_space(ui::S2);
        if rows.is_empty() {
            return;
        }
        ui::table(
            ui,
            &[
                ui::col("", 0.4).min_w(44.0),
                ui::col(if themes { crate::i18n::trs("Theme") } else { crate::i18n::trs("Plugin") }, 2.4),
                ui::col("Site", 1.8),
                ui::col("Installed", 1.0),
                ui::col("Latest", 1.0),
                ui::col("Status", 1.5),
                ui::col("Vulns", 0.7),
            ],
            rows.len(),
            52.0,
            |ui, r, c| {
                let row = &rows[r];
                // The name only on its first row.
                let first = r == 0 || rows[r - 1].slug != row.slug;
                match c {
                    0 => {
                        if row.can_update {
                            ui::pick_box(ui, &mut self.wp.picks, &(row.site.clone(), kind, row.slug.clone()));
                        } else if outdated(row.status) {
                            locked_box(ui, row.files_only);
                        }
                    }
                    1 => {
                        if first {
                            ui::lines(ui, RichText::new(&row.name).family(ui::semibold()), 2);
                        }
                    }
                    2 => {
                        ui::lines(ui, row.site.as_str(), 2);
                    }
                    3 => {
                        ui::lines(ui, row.version.as_str(), 2);
                    }
                    4 => {
                        ui.label(&row.latest);
                    }
                    5 => {
                        ui::lines(ui, RichText::new(row.status.label()).color(status_color(row.status)), 2);
                    }
                    _ => {
                        ui.label(if row.vulns > 0 { RichText::new(row.vulns.to_string()).color(ui::pal().danger) } else { ui::muted("0") });
                    }
                }
            },
        );
    }

    fn wp_history_tab(&mut self, ui: &mut egui::Ui, runs: &[RunRecord], running: bool) {
        if runs.is_empty() {
            ui::card(ui, |ui| {
                ui.label(ui::muted("No updates yet. Tick some in a site's details or under Core, Plugins or Themes, then press Update selected."));
            });
            return;
        }
        let list: Vec<&RunRecord> = runs.iter().rev().filter(|r| self.wp.site_filter.as_ref().is_none_or(|s| s == &r.site)).take(100).collect();
        let mut open: Option<Option<(String, String)>> = None;
        ui::table(
            ui,
            &[ui::col("Site", 1.5), ui::col("When", 1.5), ui::col("Result", 2.2), ui::col("Git", 1.1), ui::col("", 1.6)],
            list.len(),
            56.0,
            |ui, r, c| {
                let run = list[r];
                let bad = run.broke_site() || run.error.is_some() || run.count(ItemStatus::Failed) > 0;
                match c {
                    0 => {
                        ui.label(RichText::new(&run.site).family(ui::semibold()));
                    }
                    1 => {
                        ui.label(&run.at);
                    }
                    2 => {
                        let summary = RichText::new(run.summary()).color(if bad { ui::pal().danger } else { ui::pal().ok });
                        match &run.error {
                            Some(e) => ui::stacked(ui, |ui| {
                                ui.label(summary);
                                ui.add(egui::Label::new(RichText::new(e).size(ui::T_SMALL).color(ui::pal().danger)).truncate());
                            }),
                            None => {
                                ui.label(summary);
                            }
                        }
                    }
                    3 => {
                        ui.label(ui::muted(crate::i18n::tr(run.git_mode.short()))).on_hover_text(crate::i18n::tr(run.git_mode.label()));
                    }
                    _ => {
                        if run.can_roll_back() && ui::button(ui, "Roll back", ui::Kind::Secondary, !running).clicked() {
                            self.wp.confirm_rollback = Some((run.site.clone(), run.id.clone()));
                        }
                        let key = (run.site.clone(), run.id.clone());
                        let is_open = self.wp.open_run.as_ref() == Some(&key);
                        if ui::secondary(ui, if is_open { crate::i18n::trs("Hide") } else { crate::i18n::trs("Details") }).clicked() {
                            open = Some(if is_open { None } else { Some(key) });
                        }
                    }
                }
            },
        );
        if let Some(o) = open {
            self.wp.open_run = o;
        }
        let Some(run) = self.wp.open_run.as_ref().and_then(|(s, id)| runs.iter().find(|r| &r.site == s && &r.id == id)) else { return };
        ui.add_space(ui::S4);
        ui::card(ui, |ui| {
            ui::section(ui, &format!("{}  \u{b7}  {}", run.site, run.at));
            ui.add_space(ui::S2);
            ui::table(
                ui,
                &[ui::col("Item", 2.2), ui::col("Type", 1.0), ui::col("Version", 1.6), ui::col("Result", 1.1), ui::col("Commit", 1.0)],
                run.items.len(),
                40.0,
                |ui, r, c| {
                    let it = &run.items[r];
                    match c {
                        0 => {
                            ui.label(RichText::new(it.item.display()).family(ui::semibold()));
                        }
                        1 => {
                            ui.label(ui::muted(it.item.kind.label()));
                        }
                        2 => {
                            ui.label(format!(
                                "{} \u{2192} {}",
                                it.from.clone().unwrap_or_default(),
                                it.now.clone().or_else(|| it.item.to.clone()).unwrap_or_default()
                            ));
                        }
                        3 => {
                            let color = match it.status {
                                ItemStatus::Done => ui::pal().ok,
                                ItemStatus::Skipped => ui::pal().text_muted,
                                _ => ui::pal().danger,
                            };
                            ui.label(RichText::new(it.status.label()).color(color));
                        }
                        _ => {
                            ui.label(ui::muted(it.sha.as_deref().map(|s| s.chars().take(7).collect::<String>()).unwrap_or_else(|| "-".into())));
                        }
                    }
                },
            );
            for it in run.items.iter().filter(|i| i.error.is_some()) {
                ui.add_space(ui::S2);
                ui.label(RichText::new(format!("{}: {}", it.item.display(), it.error.clone().unwrap_or_default())).color(ui::pal().danger).size(ui::T_SMALL));
            }
            if let Some(h) = &run.health_after {
                let checks: Vec<String> = h.checks.iter().map(|(p, c, n)| if n.is_empty() { format!("{p} {c}") } else { format!("{p} {c} ({n})") }).collect();
                ui.add_space(ui::S2);
                ui.label(ui::small_muted(crate::trf!("After the update: {list}", list = checks.join(", "))));
            }
            if let Some(rb) = &run.rollback {
                ui.add_space(ui::S2);
                ui.label(ui::small_muted(crate::trf!("Rollback: {note}", note = rb.replace('\n', " "))));
            }
            if let Some(b) = run.backup.as_ref().filter(|b| b.is_dir()) {
                ui.add_space(ui::S2);
                if ui::secondary(ui, "Open backup folder").clicked() {
                    services::open_url(&b.display().to_string());
                }
            }
            let outputs: Vec<_> = run.items.iter().filter(|i| !i.output.is_empty()).collect();
            if !outputs.is_empty() {
                egui::CollapsingHeader::new(crate::i18n::tr("WP-CLI output")).id_salt(("wp_out", &run.site, &run.id)).show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(260.0).id_salt(("wp_out_s", &run.site, &run.id)).show(ui, |ui| {
                        for it in outputs {
                            ui.label(RichText::new(it.item.display()).family(ui::semibold()));
                            ui.add(egui::Label::new(RichText::new(&it.output).monospace().size(ui::T_SMALL)).wrap());
                            ui.add_space(ui::S2);
                        }
                    });
                });
            }
        });
    }

    fn wp_rollback_confirm(&mut self, ctx: &egui::Context, runs: &[RunRecord], acts: &mut WpActs) {
        let Some((site, id)) = self.wp.confirm_rollback.clone() else { return };
        let Some(r) = runs.iter().find(|r| r.site == site && r.id == id) else {
            self.wp.confirm_rollback = None;
            return;
        };
        let (mut yes, mut no) = (false, false);
        egui::Modal::new(egui::Id::new("confirm_wp_rollback")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui::section(ui, &crate::trf!("Roll back {site}?", site));
            ui.add_space(ui::S2);
            let commits = r.items.iter().filter(|i| i.sha.is_some()).count();
            let files = if commits > 0 {
                crate::trf!("Its {commits} update commit(s) are reverted", commits)
            } else {
                crate::i18n::tr("The updated plugins, themes and core files are put back")
            };
            ui.label(ui::muted(crate::trf!("{files}. The database stays as it is.", files)));
            ui.add_space(ui::S4);
            ui.horizontal(|ui| {
                if ui::danger(ui, "Roll back").clicked() {
                    yes = true;
                }
                if ui::secondary(ui, "Cancel").clicked() {
                    no = true;
                }
            });
        });
        if yes {
            acts.rollback = Some((site, id));
        }
        if yes || no {
            self.wp.confirm_rollback = None;
        }
    }
}
