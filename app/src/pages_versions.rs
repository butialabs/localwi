//! Versions tab (install from the catalog) and app updates.

use eframe::egui::{self, RichText};

use crate::catalog::{InstallState, Package};
use crate::services::{self, ServiceKind};
use crate::ui;
use crate::updater::{self, State};
use crate::App;

impl App {
    fn packages_for(&self, kind: ServiceKind) -> Vec<Package> {
        self.catalog.lock().map(|g| g.packages.iter().filter(|p| p.kind() == Some(kind) && p.usable()).cloned().collect()).unwrap_or_default()
    }

    fn package_installed(&self, kind: ServiceKind, pkg: &Package) -> bool {
        self.settings.root.join("bin").join(kind.def().key).join(&pkg.folder).is_dir()
    }

    /// Version, folder, state, action.
    fn packages_table(&mut self, ui: &mut egui::Ui, kind: ServiceKind, pkgs: &[Package]) {
        enum Act {
            Install(Package),
            Use(Package),
        }
        let current = services::current_version(&self.settings, kind);
        let states: Vec<(Option<InstallState>, bool)> =
            pkgs.iter().map(|p| (self.installs.lock().ok().and_then(|g| g.get(&p.url).cloned()), self.package_installed(kind, p))).collect();
        let mut act: Option<Act> = None;
        ui::table(ui, &[ui::col("Version", 2.0), ui::col("Folder", 3.0), ui::col("Status", 3.0), ui::col("", 1.6)], pkgs.len(), ui::ROW_H, |ui, r, c| {
            let p = &pkgs[r];
            let (state, installed) = &states[r];
            let busy = matches!(state, Some(InstallState::Downloading { .. } | InstallState::Building | InstallState::Unpacking | InstallState::Preparing));
            match c {
                0 => {
                    let name = format!("{} {}", p.name, p.version);
                    ui.add(egui::Label::new(RichText::new(&name).family(ui::semibold())).truncate());
                }
                1 => {
                    let text = if p.emulated { crate::trf!("{folder}  (x64, runs emulated)", folder = p.folder) } else { p.folder.clone() };
                    ui.add(egui::Label::new(ui::muted(text)).truncate()).on_hover_text(crate::trf!(
                        "{platform} download: {url}",
                        platform = p.platform,
                        url = p.url
                    ));
                }
                2 => match state {
                    Some(InstallState::Downloading { file, total }) => {
                        let got = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
                        let text = match total {
                            Some(t) if *t > 0 => crate::trf!("Downloading {pct}% of {mb} MB", pct = (got * 100 / t).min(100), mb = t / 1_048_576),
                            _ => crate::trf!("Downloading {mb} MB", mb = got / 1_048_576),
                        };
                        ui::busy_label(ui, text);
                    }
                    Some(InstallState::Building) => {
                        ui::busy_label(ui, "Downloading with Nix");
                    }
                    Some(InstallState::Unpacking) => {
                        ui::busy_label(ui, "Unpacking");
                    }
                    Some(InstallState::Preparing) => {
                        ui::busy_label(ui, "Setting up");
                    }
                    Some(InstallState::Failed(e)) if !installed => {
                        ui.add(egui::Label::new(RichText::new(crate::trf!("Failed: {e}", e)).color(ui::pal().danger)).truncate());
                    }
                    _ if *installed && current.as_deref() == Some(p.folder.as_str()) => {
                        ui::dot(ui, ui::Health::On);
                        ui.label(RichText::new(crate::i18n::tr("Installed · in use")).color(ui::pal().ok));
                    }
                    _ if *installed => {
                        ui.label(ui::muted("Installed"));
                    }
                    _ => {
                        ui.label(ui::muted("Not installed"));
                    }
                },
                _ => {
                    if busy {
                    } else if *installed {
                        if current.as_deref() != Some(p.folder.as_str()) && ui::secondary(ui, "Use it").clicked() {
                            act = Some(Act::Use(p.clone()));
                        }
                    } else {
                        let label = if matches!(state, Some(InstallState::Failed(_))) { crate::i18n::trs("Try again") } else { crate::i18n::trs("Install") };
                        if ui::primary(ui, label).clicked() {
                            act = Some(Act::Install(p.clone()));
                        }
                    }
                }
            }
        });
        match act {
            Some(Act::Install(p)) => self.install_package(p),
            Some(Act::Use(p)) => {
                self.settings.services.get_mut(&kind).unwrap().version = p.folder.clone();
                self.save_settings();
                self.config = None;
                self.notify(crate::trf!("{name} will use {version} next time it starts.", name = p.name, version = p.version));
            }
            None => {}
        }
    }

    /// "Available to install" in the Versions tab.
    pub(crate) fn versions_install_list(&mut self, ui: &mut egui::Ui, kind: ServiceKind) {
        let pkgs: Vec<Package> = self
            .packages_for(kind)
            .into_iter()
            .filter(|p| !self.package_installed(kind, p) || self.installs.lock().map(|g| g.contains_key(&p.url)).unwrap_or(false))
            .collect();
        ui.add_space(ui::S4);
        ui.horizontal(|ui| {
            ui::section(ui, "Available to install");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (syncing, text, err) = self
                    .catalog
                    .lock()
                    .map(|g| {
                        let text = match (g.synced, g.source) {
                            (Some(t), _) => crate::trf!("List updated {when} (weekly)", when = t.format("%Y-%m-%d %H:%M")),
                            (None, crate::catalog::Source::Saved) => crate::i18n::trs("List from the last update").to_string(),
                            (None, _) => crate::i18n::trs("Built-in list").to_string(),
                        };
                        (g.syncing, text, g.error.clone())
                    })
                    .unwrap_or((false, String::new(), None));
                if syncing {
                    ui::spinner(ui);
                } else if ui::secondary(ui, "Check for new versions")
                    .on_hover_text(crate::i18n::tr("Read the version lists from GitHub now (they are also read once a week)"))
                    .clicked()
                {
                    crate::catalog::request_sync(&self.catalog);
                }
                let r = ui.label(ui::small_muted(text));
                if let Some(e) = err {
                    r.on_hover_text(crate::trf!("Last sync failed: {e}", e));
                }
            });
        });
        ui.add_space(ui::S2);
        // macOS: versions come from Nix, installed once by the person (administrator password, /nix volume).
        if pkgs.iter().any(|p| p.nix) && crate::platform::nix_exe().is_none() {
            ui::card(ui, |ui| {
                ui.label(RichText::new(crate::i18n::tr("Nix is needed to install these versions")).family(ui::semibold()));
                ui.label(ui::muted(
                    "On macOS the services are installed with Nix. Install it once: paste this in Terminal, answer its questions, then reopen Localwi.",
                ));
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(crate::platform::NIX_INSTALL).monospace()).truncate());
                    if ui::secondary(ui, "Copy").clicked() {
                        ui.ctx().copy_text(crate::platform::NIX_INSTALL.to_string());
                        self.notify("Copied. Paste it in Terminal.");
                    }
                    if ui::secondary(ui, "About Nix").clicked() {
                        services::open_url("https://determinate.systems/nix/");
                    }
                });
            });
            ui.add_space(ui::S2);
        }
        if pkgs.is_empty() {
            let listed_here = self.catalog.lock().map(|g| g.packages.iter().any(|p| p.kind() == Some(kind))).unwrap_or(false);
            ui.label(ui::muted(if listed_here {
                crate::i18n::trs("Every listed version is installed.").to_string()
            } else {
                crate::trf!("The version list has no download for this computer ({platform}) yet.", platform = crate::catalog::platform())
            }));
            return;
        }
        self.packages_table(ui, kind, &pkgs);
    }

    /// The Updates card at the top of Preferences.
    pub(crate) fn updates_card(&mut self, ui: &mut egui::Ui) {
        let state = self.updater.lock().map(|g| g.state.clone()).unwrap_or(State::Idle);
        let mut check = false;
        let mut install = false;
        let mut restart = false;
        let mut auto = self.settings.update_check;
        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui::section(ui, "Updates");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match &state {
                    State::Available { .. } => {
                        if ui::primary(ui, "Download and install").clicked() {
                            install = true;
                        }
                    }
                    State::Ready => {
                        if ui::primary(ui, "Restart now").clicked() {
                            restart = true;
                        }
                    }
                    State::Checking | State::Downloading => {
                        ui::spinner(ui);
                    }
                    _ => {
                        if ui::secondary(ui, "Check now").clicked() {
                            check = true;
                        }
                    }
                });
            });
            ui.add_space(ui::S2);
            ui.label(crate::trf!("You have Localwi {version}.", version = updater::CURRENT));
            let (text, color) = match &state {
                State::Idle => (crate::i18n::trs("Not checked yet.").to_string(), ui::pal().text_muted),
                State::Checking => (crate::i18n::trs("Checking GitHub...").to_string(), ui::pal().text_muted),
                State::UpToDate => (crate::i18n::trs("This is the latest version.").to_string(), ui::pal().ok),
                State::Available { version, .. } => (crate::trf!("Version {version} is available.", version), ui::pal().accent_text),
                State::Downloading => (crate::i18n::trs("Downloading the new version...").to_string(), ui::pal().text_muted),
                State::Ready => (crate::i18n::trs("The new version is in place. Restart Localwi to use it.").to_string(), ui::pal().ok),
                State::Failed(e) => (crate::trf!("Update failed: {e}", e), ui::pal().danger),
            };
            ui.label(RichText::new(text).color(color));
            if let State::Available { notes, page, .. } = &state {
                if !notes.trim().is_empty() {
                    egui::Frame::default().fill(ui::pal().surface_alt).corner_radius(8.0).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                            ui.label(RichText::new(notes).size(ui::T_SMALL));
                        });
                    });
                }
                if ui::secondary(ui, "Open the release page").clicked() {
                    services::open_url(page);
                }
            }
            ui.add_space(ui::S2);
            ui.horizontal(|ui| {
                if ui::toggle(ui, auto).clicked() {
                    auto = !auto;
                }
                ui.label(ui::muted(crate::trf!("Check github.com/{repo} for new versions at start and every 6 hours", repo = updater::REPO)));
            });
        });
        if auto != self.settings.update_check {
            self.settings.update_check = auto;
            if let Some(d) = &mut self.prefs {
                d.update_check = auto;
            }
            self.save_settings();
        }
        if check {
            updater::check(&self.updater, &self.ctx);
        }
        ui.add_space(ui::S4);
        let history = self.updater.lock().map(|g| g.history.clone()).unwrap_or_default();
        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui::section(ui, "Changelog");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if matches!(history, updater::History::Loaded(_) | updater::History::Failed(_)) && ui::secondary(ui, "Refresh").clicked() {
                        updater::load_history(&self.updater, &self.ctx);
                    }
                });
            });
            match history {
                updater::History::Idle => updater::load_history(&self.updater, &self.ctx),
                updater::History::Loading => {
                    ui.label(ui::muted("Loading release notes..."));
                }
                updater::History::Failed(e) => {
                    ui.label(ui::muted(crate::trf!("Couldn't load the changelog: {e}", e)));
                }
                updater::History::Loaded(notes) => {
                    if notes.is_empty() {
                        ui.label(ui::muted("No stable releases published yet."));
                    }
                    for (i, note) in notes.iter().enumerate() {
                        egui::CollapsingHeader::new(format!("{}   {}", note.tag, note.date.get(..10).unwrap_or(&note.date))).default_open(i == 0).show(
                            ui,
                            |ui| {
                                if note.body.trim().is_empty() {
                                    ui.label(ui::muted("No release notes."));
                                } else {
                                    ui.label(&note.body);
                                }
                                if ui::secondary(ui, "Open the release page").clicked() {
                                    services::open_url(&note.page);
                                }
                            },
                        );
                    }
                }
            }
        });
        if install {
            updater::download_and_swap(&self.updater, &self.ctx);
        }
        if restart {
            updater::relaunch(&self.updater);
            let ctx = self.ctx.clone();
            self.quit(&ctx);
        }
        ui.add_space(ui::S4);
    }
}
