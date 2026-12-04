//! Extensions card on the PHP page

use eframe::egui::{self, RichText};

use crate::services::{self, PhpExt, ServiceKind};
use crate::{ui, App};

enum Action {
    Toggle(String, bool),
    Install(String, String, bool),
}

const EXT_ROW_H: f32 = 34.0;

fn ext_row(ui: &mut egui::Ui, e: &PhpExt, busy: bool, action: &mut Option<Action>, right: impl FnOnce(&mut egui::Ui) -> Option<Action>) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), EXT_ROW_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_height(EXT_ROW_H);
        if e.installed {
            if ui.add_enabled_ui(!busy, |ui| ui::toggle(ui, e.on)).inner.clicked() {
                *action = Some(Action::Toggle(e.name.clone(), !e.on));
            }
        } else {
            ui.add_space(34.0);
        }
        ui.add_space(ui::S2);
        let name = RichText::new(&e.name).monospace();
        ui.label(if e.installed { name } else { name.color(ui::pal().text_muted) });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(a) = right(ui) {
                *action = Some(a);
            }
        });
    });
}

impl App {
    pub(crate) fn php_ext_card(&mut self, ui: &mut egui::Ui) {
        let versions = services::versions(&self.settings, ServiceKind::Php);
        if versions.is_empty() {
            return;
        }
        let folder = match &self.php_ext_folder {
            Some(f) if versions.contains(f) => f.clone(),
            _ => services::current_version(&self.settings, ServiceKind::Php).filter(|v| versions.contains(v)).unwrap_or_else(|| versions[0].clone()),
        };
        let mut picked = folder.clone();
        let busy = matches!(self.php_ext_job.lock().map(|g| g.clone()), Ok(Some(None)));
        let exts = services::php_extensions(&self.settings, &folder);
        let mut action: Option<Action> = None;
        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui::section(ui, "Extensions");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    egui::ComboBox::from_id_salt("php_ext_version").selected_text(services::short_version(&picked)).width(160.0).show_ui(ui, |ui| {
                        for v in &versions {
                            ui.selectable_value(&mut picked, v.clone(), services::short_version(v));
                        }
                    });
                });
            });
            ui.label(ui::muted("Turned on and off in this version's php.ini; PHP restarts to load the change"));
            ui.add_space(ui::S3);
            // php_extensions lists them in alphabetical order.
            ui.label(RichText::new("PECL").family(ui::semibold()));
            ui.add_space(ui::S1);
            for e in exts.iter().filter(|e| e.pecl) {
                let installing = busy && self.php_ext_installing == (folder.clone(), e.name.clone());
                ext_row(ui, e, busy, &mut action, |ui| {
                    if installing {
                        ui::busy_label(ui, "Installing");
                    } else if !e.installed {
                        match crate::catalog::pecl_source(&self.catalog, &folder, &e.name) {
                            Some((src, nix)) => {
                                if ui.add_enabled_ui(!busy, |ui| ui::secondary(ui, "Download and install")).inner.clicked() {
                                    return Some(Action::Install(e.name.clone(), src, nix));
                                }
                            }
                            None => {
                                ui.label(ui::muted("No download for this version"));
                            }
                        }
                    }
                    None
                });
            }
            let bundled: Vec<&PhpExt> = exts.iter().filter(|e| !e.pecl).collect();
            ui.add_space(ui::S4);
            ui.label(RichText::new(crate::i18n::trs("Included with PHP")).family(ui::semibold()));
            ui.add_space(ui::S1);
            if bundled.is_empty() {
                if cfg!(windows) {
                    ui.label(ui::muted("No extensions found in this version's ext folder"));
                } else {
                    ui.label(ui::muted("The Nix package loads its own extensions"));
                }
                return;
            }
            for e in bundled {
                ext_row(ui, e, busy, &mut action, |_| None);
            }
        });
        if picked != folder || self.php_ext_folder.is_none() {
            self.php_ext_folder = Some(picked);
        }
        match action {
            Some(Action::Toggle(name, on)) => match services::set_php_extension(&self.settings, &folder, &name, on) {
                Ok(_) => {
                    let short = services::short_version(&folder);
                    let msg = if on {
                        crate::trf!("{name} turned on for PHP {short}.", name, short)
                    } else {
                        crate::trf!("{name} turned off for PHP {short}.", name, short)
                    };
                    self.after_php_ext_change(msg);
                }
                Err(e) => self.notify_error(e),
            },
            Some(Action::Install(name, src, nix)) => self.install_pecl(folder, name, src, nix),
            None => {}
        }
    }

    fn install_pecl(&mut self, folder: String, name: String, src: String, nix: bool) {
        let job = self.php_ext_job.clone();
        let ctx = self.ctx.clone();
        let settings = self.settings.clone();
        if let Ok(mut g) = job.lock() {
            *g = Some(None);
        }
        self.php_ext_installing = (folder.clone(), name.clone());
        std::thread::spawn(move || {
            let r = crate::catalog::install_pecl_blocking(&settings, &folder, &name, &src, nix);
            if let Ok(mut g) = job.lock() {
                *g = Some(Some(r));
            }
            ctx.request_repaint();
        });
    }

    fn after_php_ext_change(&mut self, msg: String) {
        self.add_log(msg.clone());
        if self.is_running(ServiceKind::Php) {
            self.restart_service(ServiceKind::Php);
            self.notify(crate::trf!("{msg} PHP restarted.", msg));
        } else {
            self.notify(msg);
        }
    }

    pub(crate) fn report_php_ext_job(&mut self) {
        let done = self.php_ext_job.lock().ok().and_then(|mut g| if matches!(*g, Some(Some(_))) { g.take().flatten() } else { None });
        match done {
            Some(Ok(msg)) => {
                self.php_ext_installing = Default::default();
                self.after_php_ext_change(msg);
            }
            Some(Err(e)) => {
                let name = std::mem::take(&mut self.php_ext_installing).1;
                self.notify_error(crate::trf!("{name} wasn't installed: {e}", name, e));
            }
            None => {}
        }
    }
}
