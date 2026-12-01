//! Security Audit page: Projects, Security updates, Updates and History.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use eframe::egui::{self, RichText};

use crate::modules::gitops::GitMode;
use crate::modules::security::scan::{self, Eco};
use crate::modules::security::update::{ItemStatus, RunRecord, Tools};
use crate::modules::security::upstream::Cache;
use crate::modules::security::{self as sec, Bump, Pick, ProjectAudit, Tab};
use crate::modules::ModuleKind;
use crate::pages::page_header;
use crate::services::{self, ServiceKind};
use crate::tools::{self, Tool};
use crate::{ui, App};

fn severity_color(rank: u8) -> egui::Color32 {
    match rank {
        3.. => ui::pal().danger,
        2 => ui::pal().warn,
        _ => ui::pal().text_muted,
    }
}

fn bump_color(b: Bump) -> egui::Color32 {
    match b {
        Bump::Major => ui::pal().danger,
        Bump::Minor => ui::pal().warn,
        Bump::Patch => ui::pal().ok,
    }
}

#[derive(Default)]
struct Acts {
    audit_all: bool,
    audit_one: Option<usize>,
    install_composer: bool,
    update: bool,
    update_projects: Vec<String>,
    rollback: Option<(String, String)>,
}

impl App {
    /// Projects with a Composer or npm manifest or lock file, minus those excluded in their settings.
    fn sec_projects(&self) -> Vec<usize> {
        self.sec_candidates().into_iter().filter(|i| self.msites[*i].in_module(ModuleKind::Security)).collect()
    }

    /// Including excluded ones.
    fn sec_candidates(&self) -> Vec<usize> {
        (0..self.msites.len()).filter(|i| !scan::detect(Path::new(&self.msites[*i].root)).is_empty()).collect()
    }

    fn sec_target(&self, i: usize) -> sec::Target {
        let s = &self.msites[i];
        sec::Target { name: s.name.clone(), root: PathBuf::from(&s.root) }
    }

    /// npm.cmd (npm on macOS): Localwi's bin\nodejs, else PATH.
    fn npm_cmd(&self) -> Option<PathBuf> {
        let name = if cfg!(windows) { "npm.cmd" } else { "npm" };
        let local = self.settings.root.join("bin").join("nodejs").join(name);
        if local.is_file() {
            return Some(local);
        }
        services::find_on_path(name)
    }

    /// Composer with the project's PHP, and npm, with the project's PATH.
    fn sec_tools(&self, i: usize) -> Tools {
        let site = &self.msites[i];
        let cgi = services::site_php_extra(&self.settings, site)
            .and_then(|f| services::php_dir(&self.settings, &f))
            .map(|d| d.join(ServiceKind::Php.def().exe))
            .or_else(|| services::exe_path(&self.settings, ServiceKind::Php));
        let php = cgi.map(|c| c.with_file_name(crate::platform::exe!("php"))).filter(|p| p.is_file());
        let phar = tools::path(&self.settings.root, Tool::Composer);
        let mut first = Vec::new();
        if let Some(git) = crate::git::git_bin(&self.settings.root).and_then(|g| g.parent().map(Path::to_path_buf)) {
            first.push(git);
        }
        if let Some(npm) = self.npm_cmd().and_then(|n| n.parent().map(Path::to_path_buf)) {
            first.push(npm);
        }
        let path = crate::platform::join_path_env(&first, &self.tool_path_for(Some(site)));
        Tools { composer: php.zip(phar), npm: self.npm_cmd(), path }
    }

    fn start_sec_audit(&mut self, list: Vec<usize>) {
        if self.screenshot.is_some() || list.is_empty() {
            return;
        }
        let targets: Vec<sec::Target> = list.into_iter().map(|i| self.sec_target(i)).collect();
        self.add_log(format!("Security audit started ({} project(s))", targets.len()));
        self.sec.audit(targets, self.ctx.clone());
    }

    /// The ticked packages, or (`all_in` not empty) everything those projects can update.
    fn start_sec_update(&mut self, all_in: &[String]) {
        self.msites = crate::sites::module_sites(&self.sites);
        if self.screenshot.is_some() {
            return;
        }
        let audits = self.sec.audits.lock().map(|m| m.clone()).unwrap_or_default();
        let cache = self.sec.cache.lock().map(|c| c.clone()).unwrap_or_default();
        let composer_ok = tools::path(&self.settings.root, Tool::Composer).is_some() && services::exe_path(&self.settings, ServiceKind::Php).is_some();
        let npm_ok = self.npm_cmd().is_some();
        let can_update = move |e: Eco| match e {
            Eco::Composer => composer_ok,
            Eco::Npm => npm_ok,
        };
        let mut jobs = Vec::new();
        let mut skipped: Vec<(String, String)> = Vec::new();
        let whole = !all_in.is_empty();
        for i in self.sec_projects() {
            let name = self.msites[i].name.clone();
            let asked = if whole { all_in.contains(&name) } else { self.sec.picks.iter().any(|p| p.0 == name) };
            if !asked {
                continue;
            }
            let Some(a) = audits.get(&name) else {
                skipped.push((name, crate::i18n::trs("not audited yet").into()));
                continue;
            };
            let items = if whole {
                sec::items_for_all(&name, a, &cache, self.sec.direct_only, self.sec.show_major, &can_update)
            } else {
                sec::items_for(&self.sec.picks, &name, a, &cache)
            };
            if items.is_empty() {
                let why =
                    if whole { crate::i18n::trs("nothing to update") } else { crate::i18n::trs("the selected updates are no longer offered; audit again") };
                skipped.push((name, why.into()));
                continue;
            }
            let target = self.sec_target(i);
            let mode = if crate::git::in_repo(&target.root) { self.sec.git_mode } else { GitMode::None };
            jobs.push(sec::Job { target, items, mode, tools: self.sec_tools(i) });
        }
        if jobs.is_empty() {
            if !skipped.is_empty() {
                let list: Vec<String> = skipped.iter().map(|(n, why)| format!("{n}: {}", crate::i18n::tr(why))).collect();
                self.notify_error(crate::trf!("Nothing was updated. {list}", list = list.join("; ")));
            }
            return;
        }
        let n: usize = jobs.iter().map(|j| j.items.len()).sum();
        self.add_log(format!("Package update started: {n} package(s) in {} project(s)", jobs.len()));
        for job in &jobs {
            for item in &job.items {
                self.sec.picks.remove(&(job.target.name.clone(), item.eco, item.name.clone()));
            }
        }
        let git = crate::git::git_bin(&self.settings.root);
        self.sec.update(jobs, skipped, git, self.sec.run_tests, self.ctx.clone());
    }

    fn start_sec_rollback(&mut self, project: &str, id: &str) {
        self.msites = crate::sites::module_sites(&self.sites);
        let Some(i) = (0..self.msites.len()).find(|i| self.msites[*i].name == project) else {
            return self.notify_error(crate::trf!("The project {project} no longer exists.", project));
        };
        self.add_log(format!("Package rollback of {project} ({id}) started"));
        let git = crate::git::git_bin(&self.settings.root);
        self.sec.rollback(self.sec_target(i), id, self.sec_tools(i), git, self.ctx.clone());
    }

    pub(crate) fn report_security_audit(&mut self) {
        let msg = self.sec.run.lock().ok().and_then(|mut r| r.finished.take());
        if let Some(m) = msg {
            self.add_log(m.clone());
            self.notify(m);
        }
    }

    pub(crate) fn page_security(&mut self, ui: &mut egui::Ui) {
        self.msites = crate::sites::module_sites(&self.sites);
        let running = self.sec.running();
        let candidates = self.sec_candidates();
        let projects: Vec<usize> = candidates.iter().copied().filter(|i| self.msites[*i].in_module(ModuleKind::Security)).collect();
        let left_out = candidates.len() - projects.len();
        // Picks of an excluded or removed project no longer count.
        {
            let sites = &self.msites;
            self.sec.picks.retain(|p| projects.iter().any(|i| sites[*i].name == p.0));
            self.sec.chosen.retain(|n| projects.iter().any(|i| &sites[*i].name == n));
        }
        // A filter whose project is gone resets to all projects.
        if self.sec.project_filter.as_ref().is_some_and(|p| !projects.iter().any(|i| &self.msites[*i].name == p)) {
            self.sec.project_filter = None;
        }
        let screen = (self.sec.tab, self.sec.project_filter.clone());
        let picked = self.sec.picks.len();
        let audits = self.sec.audits.lock().map(|m| m.clone()).unwrap_or_default();
        let cache = self.sec.cache.lock().map(|c| c.clone()).unwrap_or_default();
        let run = self.sec.run.lock().map(|r| r.clone()).unwrap_or_default();
        let runs = self.sec.runs.lock().map(|r| r.clone()).unwrap_or_default();
        let names: Vec<String> = projects.iter().map(|i| self.msites[*i].name.clone()).collect();
        // What updating needs, for the ecosystems in use.
        let used: HashSet<Eco> = names.iter().filter_map(|n| audits.get(n)).flat_map(|a| a.ecos.keys().copied()).collect();
        let composer_ok = tools::path(&self.settings.root, Tool::Composer).is_some() && services::exe_path(&self.settings, ServiceKind::Php).is_some();
        let npm_ok = self.npm_cmd().is_some();
        let can_update = |e: Eco| match e {
            Eco::Composer => composer_ok,
            Eco::Npm => npm_ok,
        };
        let composer_job = self.tool_jobs.lock().ok().and_then(|j| j.get(&Tool::Composer).cloned());
        let on_projects = self.sec.tab == Tab::Projects;
        let ticked = if on_projects { self.sec.chosen.len() } else { 0 };
        let mut acts = Acts::default();
        page_header(ui, "Security Audit", Some("Composer and NPM packages in every project: known vulnerabilities and newer releases."), |ui| {
            let audit_label = if running {
                "Working...".to_string()
            } else if let Some(name) = &self.sec.project_filter {
                crate::trf!("Audit {name}", name)
            } else if ticked > 0 {
                crate::trf!("Audit selected ({n})", n = ticked)
            } else {
                crate::i18n::trs("Audit all").to_string()
            };
            if let Some(cancel) = &run.cancel {
                cancel.button(ui);
            } else if ui::button(ui, &audit_label, ui::Kind::Primary, !running && !projects.is_empty())
                .on_hover_text(crate::i18n::tr("Audits the filtered project, the ticked ones, or all."))
                .clicked()
            {
                acts.audit_all = true;
            }
            if matches!(self.sec.tab, Tab::Security | Tab::Updates) {
                let label = if picked > 0 { crate::trf!("Update selected ({picked})", picked) } else { crate::i18n::tr("Update selected") };
                if ui::button(ui, &label, ui::Kind::Secondary, !running && picked > 0)
                    .on_hover_text(crate::i18n::tr("Updates the ticked packages one at a time, project by project, with Composer or npm."))
                    .clicked()
                {
                    acts.update = true;
                }
            }
        });

        ui::page_scroll(ui, "security", |ui| {
            let need_composer = used.contains(&Eco::Composer) && !composer_ok;
            let need_npm = used.contains(&Eco::Npm) && !npm_ok;
            if need_composer || need_npm {
                ui::card(ui, |ui| {
                    ui::section(ui, "Before updating");
                    ui.add_space(ui::S2);
                    ui.label(ui::muted("Audits only read the lock files; updating runs the package managers."));
                    if need_composer {
                        ui.horizontal(|ui| {
                            if services::exe_path(&self.settings, ServiceKind::Php).is_none() {
                                ui.label(RichText::new(crate::i18n::tr("PHP isn't installed: Composer runs with Localwi's PHP.")).color(ui::pal().warn));
                            } else {
                                ui.label(RichText::new(crate::i18n::tr("Composer isn't installed, so PHP packages can't be updated.")).color(ui::pal().warn));
                                match &composer_job {
                                    Some(tools::State::Working(m)) => {
                                        ui.label(ui::muted(m));
                                    }
                                    _ => {
                                        if ui::secondary(ui, "Install Composer").clicked() {
                                            acts.install_composer = true;
                                        }
                                    }
                                }
                            }
                        });
                    }
                    if need_npm {
                        ui.label(
                            RichText::new(crate::i18n::tr("npm wasn't found (Node.js isn't installed), so NPM packages can't be updated."))
                                .color(ui::pal().warn),
                        );
                    }
                });
                ui.add_space(ui::S4);
            }

            if !run.queue.is_empty() {
                if ui::work_queue(ui, &run.queue, |n| run.steps.get(n).cloned(), running) {
                    if let Ok(mut r) = self.sec.run.lock() {
                        r.queue.clear();
                    }
                }
                ui.add_space(ui::S4);
            } else if running {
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
                    ui.label(ui::muted("No project has Composer or NPM packages yet (composer.json or package.json in its folder)."));
                    if left_out > 0 {
                        ui.label(ui::small_muted(crate::trf!("{left_out} project(s) left out of this module (in the project's settings).", left_out)));
                    }
                });
                return;
            }

            self.sec_options(ui, &names);
            ui.add_space(ui::S3);

            let mut tab = self.sec.tab;
            ui::tab_bar(
                ui,
                &mut tab,
                &[(Tab::Projects, "Projects"), (Tab::Security, "Security updates"), (Tab::Updates, "Updates"), (Tab::History, "History")],
            );
            self.sec.tab = tab;
            match tab {
                Tab::Projects => self.sec_projects_tab(ui, &projects, &audits, &cache, &run, &runs, running, &can_update, &mut acts),
                Tab::Security => self.sec_vulns_tab(ui, &names, &audits, &cache, &can_update),
                Tab::Updates => self.sec_updates_tab(ui, &names, &audits, &cache, &can_update),
                Tab::History => self.sec_history_tab(ui, &runs, running),
            }
            if left_out > 0 && matches!(tab, Tab::Projects) {
                ui.add_space(ui::S2);
                ui.label(ui::small_muted(crate::trf!("{left_out} project(s) left out of this module (in the project's settings).", left_out)));
            }
        });

        self.sec_rollback_confirm(ui.ctx(), &runs, &mut acts);
        if screen != (self.sec.tab, self.sec.project_filter.clone()) {
            self.sec.picks.clear();
            self.sec.open_run = None;
        }

        if acts.install_composer {
            self.install_tool(Tool::Composer);
        }
        if acts.audit_all {
            let none = HashSet::new();
            self.start_sec_audit(crate::modules::audit_targets(
                projects.iter().map(|&i| (i, self.msites[i].name.as_str())),
                self.sec.project_filter.as_deref(),
                if on_projects { &self.sec.chosen } else { &none },
            ));
        }
        if let Some(i) = acts.audit_one {
            self.start_sec_audit(vec![i]);
        }
        if acts.update {
            self.start_sec_update(&[]);
        }
        if !acts.update_projects.is_empty() {
            self.start_sec_update(&acts.update_projects);
        }
        if let Some((p, id)) = acts.rollback {
            self.start_sec_rollback(&p, &id);
        }
    }

    fn sec_options(&mut self, ui: &mut egui::Ui, names: &[String]) {
        let sw = |ui: &mut egui::Ui, on: &mut bool, text: &str, tip: &str| {
            let resp = ui::toggle(ui, *on).on_hover_text(crate::i18n::tr(tip));
            if resp.clicked() {
                *on = !*on;
            }
            let name = crate::i18n::tr(text);
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *on, &name));
            ui.label(ui::muted(text)).on_hover_text(crate::i18n::tr(tip));
            ui.add_space(ui::S4);
        };
        ui.horizontal(|ui| {
            sw(
                ui,
                &mut self.sec.direct_only,
                crate::i18n::trs("Only the project's own packages"),
                crate::i18n::trs("Updates: only packages listed in composer.json or package.json, not their dependencies."),
            );
            sw(
                ui,
                &mut self.sec.show_major,
                crate::i18n::trs("Show major versions"),
                crate::i18n::trs("Updates: also new major versions, which can change how a package works."),
            );
        });
        ui.add_space(ui::S2);
        ui.horizontal(|ui| {
            sw(
                ui,
                &mut self.sec.run_tests,
                crate::i18n::trs("Run the tests after updating"),
                crate::i18n::trs("Runs composer test or npm test when the project has a test script, and keeps the result in History."),
            );
            ui.label(ui::muted("Git"));
            egui::ComboBox::from_id_salt("sec_git_mode")
                .selected_text(crate::i18n::tr(self.sec.git_mode.label()))
                .width(200.0)
                .show_ui(ui, |ui| {
                    for m in GitMode::ALL {
                        ui.selectable_value(&mut self.sec.git_mode, m, crate::i18n::tr(m.label()));
                    }
                })
                .response
                .on_hover_text(crate::i18n::tr("For projects in a git repository. Others are updated without commits."));
        });
        ui.add_space(ui::S2);
        // What the tabs list, and what "Update all in <project>" covers.
        ui.horizontal_wrapped(|ui| {
            let before = self.sec.project_filter.clone();
            ui::project_combo(ui, "sec_project", &mut self.sec.project_filter, names.iter().map(String::as_str));
            if before != self.sec.project_filter {
                self.sec.open_run = None;
            }
            if self.sec.tab != Tab::Security {
                return;
            }
            ui.add_space(ui::S4);
            ui.label(ui::muted("Severity"));
            egui::ComboBox::from_id_salt("sec_severity")
                .selected_text(crate::i18n::tr(self.sec.severity.label()))
                .width(160.0)
                .show_ui(ui, |ui| {
                    for s in sec::SeverityFilter::ALL {
                        ui.selectable_value(&mut self.sec.severity, s, crate::i18n::tr(s.label()));
                    }
                })
                .response
                .on_hover_text(crate::i18n::tr("Security updates: only vulnerabilities of this severity."));
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn sec_projects_tab(
        &mut self,
        ui: &mut egui::Ui,
        projects: &[usize],
        audits: &HashMap<String, ProjectAudit>,
        cache: &Cache,
        run: &sec::Run,
        runs: &[RunRecord],
        running: bool,
        can_update: &dyn Fn(Eco) -> bool,
        acts: &mut Acts,
    ) {
        let only = self.sec.project_filter.clone();
        let rows: Vec<usize> = projects.iter().copied().filter(|i| only.as_ref().is_none_or(|p| &self.msites[*i].name == p)).collect();
        let keys: Vec<String> = rows.iter().map(|i| self.msites[*i].name.clone()).collect();
        let ticked: Vec<String> = keys.iter().filter(|k| self.sec.chosen.contains(*k)).cloned().collect();
        let bulk: usize = ticked
            .iter()
            .filter_map(|p| audits.get(p).map(|a| sec::items_for_all(p, a, cache, self.sec.direct_only, self.sec.show_major, can_update).len()))
            .sum();
        ui.horizontal(|ui| {
            let n = ticked.len();
            ui.label(ui::muted(if n > 0 {
                crate::trf!("{n} project(s) selected: Audit and Update all work on these.", n)
            } else {
                crate::i18n::trs("Tick projects to audit or update only them.").to_string()
            }));
            if n > 0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = crate::trf!("Update all in {projects} project(s) ({n})", projects = n, n = bulk);
                    if ui::button(ui, &label, ui::Kind::Secondary, !running && bulk > 0)
                        .on_hover_text(crate::i18n::tr(
                            "Updates the ticked projects one by one: all security fixes, plus the updates the switches above allow.",
                        ))
                        .clicked()
                    {
                        acts.update_projects = ticked.clone();
                    }
                });
            }
        });
        ui.add_space(ui::S2);
        let head = ui::HeadPick::of(&self.sec.chosen, &keys, crate::i18n::trs("Select every project"));
        let toggled = ui::pick_table(
            ui,
            &[
                ui::col("", 0.4).min_w(44.0),
                ui::col("Project", 1.6),
                ui::col("Packages", 1.3),
                ui::col("Security", 1.8),
                ui::col("Updates", 0.8),
                ui::col("Audited", 1.2),
                ui::col("", 0.9),
            ],
            rows.len(),
            56.0,
            head,
            |ui, r, c| {
                let s = &self.msites[rows[r]];
                let a = audits.get(&s.name);
                match c {
                    0 => ui::pick_box(ui, &mut self.sec.chosen, &s.name, &s.name),
                    1 => ui::stacked(ui, |ui| {
                        ui.label(RichText::new(&s.name).family(ui::semibold()));
                        ui.add(egui::Label::new(ui::small_muted(&s.root)).truncate());
                    }),
                    2 => ui::stacked(ui, |ui| match a {
                        Some(a) => {
                            // One line per ecosystem; an unreadable lock file says so.
                            for (e, sc) in &a.ecos {
                                match &sc.error {
                                    Some(err) => {
                                        ui.add(
                                            egui::Label::new(RichText::new(format!("{}: {err}", e.label())).size(ui::T_SMALL).color(ui::pal().warn)).truncate(),
                                        );
                                    }
                                    None => {
                                        ui.label(format!("{} \u{b7} {}", e.label(), sc.packages.len()));
                                    }
                                }
                            }
                        }
                        None => {
                            let found: Vec<&str> = scan::detect(Path::new(&s.root)).iter().map(|e| e.label()).collect();
                            ui.label(ui::muted(found.join(" \u{b7} ")));
                        }
                    }),
                    3 => {
                        if let Some(step) = run.steps.get(&s.name) {
                            ui::busy_label(ui, step.clone());
                        } else if let Some(a) = a {
                            let v = sec::vulns(&s.name, a, cache);
                            let count = |rank: u8| v.iter().filter(|x| x.advisory.rank() == rank).count();
                            let line = |parts: &[(usize, &str)]| -> String {
                                parts.iter().filter(|(n, _)| *n > 0).map(|(n, l)| format!("{n} {l}")).collect::<Vec<_>>().join(" \u{b7} ")
                            };
                            let top = line(&[(count(4), "critical"), (count(3), "high")]);
                            let rest = line(&[
                                (count(2), crate::i18n::trs("moderate")),
                                (count(1), crate::i18n::trs("low")),
                                (count(0), crate::i18n::trs("not rated")),
                            ]);
                            ui::stacked(ui, |ui| {
                                if v.is_empty() {
                                    ui.label(RichText::new(crate::i18n::tr("No known vulnerabilities")).color(ui::pal().ok));
                                }
                                if !top.is_empty() {
                                    ui.label(RichText::new(&top).color(ui::pal().danger));
                                }
                                if !rest.is_empty() {
                                    ui.label(RichText::new(&rest).color(ui::pal().warn).size(if top.is_empty() { 14.0 } else { ui::T_SMALL }));
                                }
                            });
                        } else {
                            ui.label(ui::muted("-"));
                        }
                    }
                    4 => {
                        let n = a.map(|a| sec::updates(&s.name, a, cache, true).len()).unwrap_or(0);
                        ui.label(if n > 0 { RichText::new(n.to_string()).color(ui::pal().warn) } else { ui::muted("-") });
                    }
                    5 => ui::stacked(ui, |ui| match a.and_then(|a| a.at.split_once(' ').map(|(d, t)| (d.to_string(), t.to_string()))) {
                        Some((day, time)) => {
                            ui.label(day);
                            let failed = runs.iter().rev().find(|x| x.project == s.name).is_some_and(RunRecord::failed);
                            if failed {
                                ui.label(RichText::new(crate::trf!("{time} \u{b7} last update failed", time)).size(ui::T_SMALL).color(ui::pal().danger));
                            } else {
                                ui.label(ui::small_muted(time));
                            }
                        }
                        None => {
                            ui.label(ui::muted(crate::i18n::tr("Not yet")));
                        }
                    }),
                    _ => {
                        if ui::button(ui, "Audit", ui::Kind::Secondary, !running).clicked() {
                            acts.audit_one = Some(rows[r]);
                        }
                    }
                }
            },
        );
        if toggled {
            ui::toggle_all(&mut self.sec.chosen, &keys);
        }
    }

    fn sec_vulns_tab(&mut self, ui: &mut egui::Ui, names: &[String], audits: &HashMap<String, ProjectAudit>, cache: &Cache, can_update: &dyn Fn(Eco) -> bool) {
        if audits.is_empty() {
            ui::card(ui, |ui| {
                ui.label(ui::muted("Audit the projects to see their known vulnerabilities here."));
            });
            return;
        }
        let only = self.sec.project_filter.clone();
        let sev = self.sec.severity;
        let mut rows: Vec<sec::VulnRow> = names
            .iter()
            .filter(|n| only.as_ref().is_none_or(|p| p == *n))
            .filter_map(|n| audits.get(n).map(|a| sec::vulns(n, a, cache)))
            .flatten()
            .filter(|r| sev.matches(r.advisory.rank()))
            .collect();
        // Most severe first, across projects.
        rows.sort_by(|a, b| b.advisory.rank().cmp(&a.advisory.rank()).then(a.name.cmp(&b.name)).then(a.project.cmp(&b.project)));
        let mut keys: Vec<Pick> = rows.iter().filter(|r| r.fixed.is_some() && can_update(r.eco)).map(|r| (r.project.clone(), r.eco, r.name.clone())).collect();
        keys.sort();
        keys.dedup();
        ui::hidden_selection(ui, &self.sec.picks, &keys, |p| only.as_ref().is_none_or(|s| s == &p.0));
        ui.label(ui::muted(if rows.is_empty() {
            if only.is_none() && sev == sec::SeverityFilter::All {
                crate::i18n::trs("No installed package has a known vulnerability.").to_string()
            } else {
                crate::i18n::trs("Nothing matches this filter.").to_string()
            }
        } else {
            crate::trf!("{n} vulnerabilit(ies) in {packages} package(s) with a fix", n = rows.len(), packages = keys.len())
        }));
        ui.add_space(ui::S2);
        if rows.is_empty() {
            return;
        }
        let mut open: Option<String> = None;
        let head = ui::HeadPick::of(&self.sec.picks, &keys, crate::i18n::trs("Select every fix"));
        let toggled = ui::pick_table(
            ui,
            &[
                ui::col("", 0.4).min_w(44.0),
                ui::col("Package", 1.6),
                ui::col("Project", 1.0),
                ui::col("Installed", 0.9).min_w(84.0),
                ui::col("Vulnerability", 2.4),
                ui::col("Severity", 0.9).min_w(92.0),
                ui::col("Fixed in", 0.9).min_w(84.0),
                ui::col("", 0.8),
            ],
            rows.len(),
            56.0,
            head,
            |ui, r, c| {
                let row = &rows[r];
                match c {
                    0 => {
                        if row.fixed.is_some() && can_update(row.eco) {
                            let label = crate::trf!("{package} in {project}", package = row.name, project = row.project);
                            ui::pick_box(ui, &mut self.sec.picks, &(row.project.clone(), row.eco, row.name.clone()), &label);
                        }
                    }
                    1 => ui::stacked(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&row.name).family(ui::semibold())).truncate());
                        let mut note = row.eco.label().to_string();
                        if !row.direct {
                            note += " \u{b7} indirect";
                        }
                        if row.dev {
                            note += " \u{b7} dev";
                        }
                        ui.label(ui::small_muted(note));
                    }),
                    2 => {
                        ui::lines(ui, row.project.as_str(), 2);
                    }
                    3 => {
                        ui.label(&row.version);
                    }
                    4 => ui::stacked(ui, |ui| {
                        ui.add(egui::Label::new(&row.advisory.summary).truncate());
                        let mut ids = vec![row.advisory.id.clone()];
                        ids.extend(row.advisory.aliases.iter().take(1).cloned());
                        ui.label(ui::small_muted(ids.join(" \u{b7} ")));
                    }),
                    5 => {
                        ui.label(RichText::new(crate::i18n::tr(row.advisory.severity_label())).color(severity_color(row.advisory.rank())));
                    }
                    6 => {
                        ui.label(match &row.fixed {
                            Some(f) => RichText::new(f),
                            None => ui::muted("No fix yet"),
                        });
                    }
                    _ => {
                        // Opens the advisory in the browser, not a screen here.
                        let link = row.advisory.link();
                        if ui::secondary(ui, "Advisory").on_hover_text(&link).clicked() {
                            open = Some(link);
                        }
                    }
                }
            },
        );
        if toggled {
            ui::toggle_all(&mut self.sec.picks, &keys);
        }
        if let Some(u) = open {
            services::open_url(&u);
        }
    }

    fn sec_updates_tab(
        &mut self,
        ui: &mut egui::Ui,
        names: &[String],
        audits: &HashMap<String, ProjectAudit>,
        cache: &Cache,
        can_update: &dyn Fn(Eco) -> bool,
    ) {
        if audits.is_empty() {
            ui::card(ui, |ui| {
                ui.label(ui::muted("Audit the projects to see their package updates here."));
            });
            return;
        }
        let only = self.sec.project_filter.clone();
        let mut rows: Vec<sec::UpdateRow> = names
            .iter()
            .filter(|n| only.as_ref().is_none_or(|p| p == *n))
            .filter_map(|n| audits.get(n).map(|a| sec::updates(n, a, cache, self.sec.direct_only)))
            .flatten()
            .filter(|r| self.sec.show_major || r.bump != Bump::Major)
            .collect();
        rows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.project.cmp(&b.project)));
        let keys: Vec<Pick> = rows.iter().filter(|r| can_update(r.eco)).map(|r| (r.project.clone(), r.eco, r.name.clone())).collect();
        ui::hidden_selection(ui, &self.sec.picks, &keys, |p| only.as_ref().is_none_or(|s| s == &p.0));
        ui.label(ui::muted(if rows.is_empty() {
            if only.is_some() {
                crate::i18n::trs("Nothing matches this filter.").to_string()
            } else {
                crate::i18n::trs("Every package is up to date.").to_string()
            }
        } else {
            crate::trf!("{can} update(s) available", can = rows.len())
        }));
        ui.add_space(ui::S2);
        if rows.is_empty() {
            return;
        }
        let head = ui::HeadPick::of(&self.sec.picks, &keys, crate::i18n::trs("Select every update"));
        let toggled = ui::pick_table(
            ui,
            &[
                ui::col("", 0.4).min_w(44.0),
                ui::col("Package", 2.0),
                ui::col("Project", 1.4),
                ui::col("Installed", 1.0),
                ui::col("Latest", 1.0),
                ui::col("Update", 0.9),
                ui::col("Constraint", 1.0),
            ],
            rows.len(),
            52.0,
            head,
            |ui, r, c| {
                let row = &rows[r];
                match c {
                    0 => {
                        if can_update(row.eco) {
                            let label = crate::trf!("{package} in {project}", package = row.name, project = row.project);
                            ui::pick_box(ui, &mut self.sec.picks, &(row.project.clone(), row.eco, row.name.clone()), &label);
                        }
                    }
                    1 => {
                        ui::stacked(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(&row.name).family(ui::semibold())).truncate());
                            let mut note = row.eco.label().to_string();
                            if row.dev {
                                note += " \u{b7} dev";
                            }
                            if !row.direct {
                                note += " \u{b7} indirect";
                            }
                            ui.label(ui::small_muted(note));
                        });
                    }
                    2 => {
                        ui::lines(ui, row.project.as_str(), 2);
                    }
                    3 => {
                        ui.label(&row.current);
                    }
                    4 => {
                        ui.label(&row.latest);
                    }
                    5 => {
                        ui.label(RichText::new(crate::i18n::tr(row.bump.label())).color(bump_color(row.bump)));
                    }
                    _ => {
                        ui.label(ui::muted(row.constraint.clone().unwrap_or_else(|| "-".into())));
                    }
                }
            },
        );
        if toggled {
            ui::toggle_all(&mut self.sec.picks, &keys);
        }
        ui.add_space(ui::S2);
        ui.label(ui::small_muted(
            "Composer stays within the project's constraint and changes composer.json only when needed. npm writes the new version to package.json.",
        ));
    }

    fn sec_history_tab(&mut self, ui: &mut egui::Ui, runs: &[RunRecord], running: bool) {
        if runs.is_empty() {
            ui::card(ui, |ui| {
                ui.label(ui::muted("No updates yet. Tick packages under Security updates or Updates, and press Update selected."));
            });
            return;
        }
        let only = self.sec.project_filter.clone();
        let list: Vec<&RunRecord> = runs.iter().rev().filter(|r| only.as_ref().is_none_or(|p| p == &r.project)).take(100).collect();
        let mut open: Option<Option<(String, String)>> = None;
        ui::table(
            ui,
            &[ui::col("Project", 1.5), ui::col("When", 1.4), ui::col("Result", 2.3), ui::col("Git", 1.1), ui::col("", 1.6)],
            list.len(),
            56.0,
            |ui, r, c| {
                let run = list[r];
                match c {
                    0 => {
                        ui.label(RichText::new(&run.project).family(ui::semibold()));
                    }
                    1 => {
                        ui.label(&run.at);
                    }
                    2 => {
                        let summary = RichText::new(run.summary()).color(if run.failed() { ui::pal().danger } else { ui::pal().ok });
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
                            self.sec.confirm_rollback = Some((run.project.clone(), run.id.clone()));
                        }
                        let key = (run.project.clone(), run.id.clone());
                        let is_open = self.sec.open_run.as_ref() == Some(&key);
                        if ui::secondary(ui, if is_open { crate::i18n::trs("Hide") } else { crate::i18n::trs("Details") }).clicked() {
                            open = Some(if is_open { None } else { Some(key) });
                        }
                    }
                }
            },
        );
        if let Some(o) = open {
            self.sec.open_run = o;
        }
        let Some(run) = self.sec.open_run.as_ref().and_then(|(p, id)| runs.iter().find(|r| &r.project == p && &r.id == id)) else { return };
        ui.add_space(ui::S4);
        ui::card(ui, |ui| {
            ui::section(ui, &format!("{}  \u{b7}  {}", run.project, run.at));
            ui.add_space(ui::S2);
            ui::table(
                ui,
                &[ui::col("Package", 2.2), ui::col("Type", 0.9), ui::col("Version", 1.6), ui::col("Result", 1.1), ui::col("Commit", 1.0)],
                run.items.len(),
                40.0,
                |ui, r, c| {
                    let it = &run.items[r];
                    match c {
                        0 => {
                            ui.add(egui::Label::new(RichText::new(&it.item.name).family(ui::semibold())).truncate());
                        }
                        1 => {
                            ui.label(ui::muted(it.item.eco.label()));
                        }
                        2 => {
                            ui.label(format!("{} \u{2192} {}", it.item.from, it.now.clone().unwrap_or_else(|| it.item.to.clone())));
                        }
                        3 => {
                            let color = match it.status {
                                ItemStatus::Done => ui::pal().ok,
                                ItemStatus::Skipped => ui::pal().text_muted,
                                _ => ui::pal().danger,
                            };
                            ui.label(RichText::new(crate::i18n::tr(it.status.label())).color(color));
                        }
                        _ => {
                            ui.label(ui::muted(it.sha.as_deref().map(|s| s.chars().take(7).collect::<String>()).unwrap_or_else(|| "-".into())));
                        }
                    }
                },
            );
            for it in run.items.iter().filter(|i| i.error.is_some()) {
                ui.add_space(ui::S2);
                ui.label(RichText::new(format!("{}: {}", it.item.name, it.error.clone().unwrap_or_default())).color(ui::pal().danger).size(ui::T_SMALL));
            }
            let changed: Vec<&str> = run.items.iter().filter(|i| i.manifest_changed).map(|i| i.item.name.as_str()).collect();
            if !changed.is_empty() {
                ui.add_space(ui::S2);
                ui.label(ui::small_muted(crate::trf!("Changed the constraint in the manifest: {list}", list = changed.join(", "))));
            }
            if let Some(rb) = &run.rollback {
                ui.add_space(ui::S2);
                ui.label(ui::small_muted(crate::trf!("Rollback: {note}", note = rb.replace('\n', " "))));
            }
            if let Some(b) = run.backup.as_ref().filter(|b| b.is_dir()) {
                ui.add_space(ui::S2);
                if ui::secondary(ui, "Open backup folder").clicked() {
                    services::open_target(&b.display().to_string());
                }
            }
            let mut outputs: Vec<(String, &str)> =
                run.items.iter().filter(|i| !i.output.is_empty()).map(|i| (i.item.name.clone(), i.output.as_str())).collect();
            if let Some((ok, out)) = &run.tests {
                outputs.push((if *ok { crate::i18n::trs("Tests (passed)").into() } else { crate::i18n::trs("Tests (failed)").into() }, out.as_str()));
            }
            if !outputs.is_empty() {
                egui::CollapsingHeader::new(crate::i18n::tr("Output")).id_salt(("sec_out", &run.project, &run.id)).show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(260.0).id_salt(("sec_out_s", &run.project, &run.id)).show(ui, |ui| {
                        for (name, text) in outputs {
                            ui.label(RichText::new(name).family(ui::semibold()));
                            ui.add(egui::Label::new(RichText::new(text).monospace().size(ui::T_SMALL)).wrap());
                            ui.add_space(ui::S2);
                        }
                    });
                });
            }
        });
    }

    fn sec_rollback_confirm(&mut self, ctx: &egui::Context, runs: &[RunRecord], acts: &mut Acts) {
        let Some((project, id)) = self.sec.confirm_rollback.clone() else { return };
        let Some(r) = runs.iter().find(|r| r.project == project && r.id == id) else {
            self.sec.confirm_rollback = None;
            return;
        };
        let (mut yes, mut no) = (false, false);
        ui::modal(ctx, "confirm_sec_rollback").show(ctx, |ui| {
            ui.set_width(420.0);
            ui::section(ui, &crate::trf!("Roll back {project}?", project));
            ui.add_space(ui::S2);
            let commits = r.items.iter().filter(|i| i.sha.is_some()).count();
            let what = if commits > 0 {
                if r.pushed {
                    crate::trf!("Its {commits} update commit(s) are reverted and the revert is pushed", commits)
                } else {
                    crate::trf!("Its {commits} update commit(s) are reverted", commits)
                }
            } else {
                crate::i18n::trs("The manifests and lock files from before the update are put back").to_string()
            };
            ui.label(ui::muted(crate::trf!("{what}, then the packages are installed from the lock files again.", what)));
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
            acts.rollback = Some((project, id));
        }
        if yes || no {
            self.sec.confirm_rollback = None;
        }
    }
}
