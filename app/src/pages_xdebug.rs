//! Xdebug card on the PHP page: Xdebug per installed version, request detection, the IDE.

use eframe::egui::{self, RichText};

use crate::services::{self, ServiceKind};
use crate::{ui, App};

fn launch_json(port: u16) -> String {
    format!(
        "{{\n  \"version\": \"0.2.0\",\n  \"configurations\": [\n    {{\n      \"name\": \"Listen for Xdebug (Localwi)\",\n      \"type\": \"php\",\n      \"request\": \"launch\",\n      \"port\": {port}\n    }}\n  ]\n}}\n"
    )
}

impl App {
    pub(crate) fn xdebug_card(&mut self, ui: &mut egui::Ui) {
        let versions = services::versions(&self.settings, ServiceKind::Php);
        let active = services::current_version(&self.settings, ServiceKind::Php);
        let busy = matches!(self.xdebug_job.lock().map(|g| g.clone()), Ok(Some(None)));
        let port = self.settings.xdebug_client_port;
        let on = self.settings.xdebug;
        let mut toggle = false;
        let mut install: Option<(String, String, bool)> = None;
        let mut copied = false;
        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui::section(ui, "Xdebug");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui::secondary(ui, "Copy launch.json")
                        .on_hover_text(crate::i18n::tr("A VS Code debug configuration (PHP Debug extension) that listens for Xdebug"))
                        .clicked()
                    {
                        ui.ctx().copy_text(launch_json(port));
                        copied = true;
                    }
                });
            });
            ui.add_space(ui::S2);
            crate::pages::form_grid(ui, "xdebug_card", |ui| {
                ui::form_label(ui, "Debug requests");
                ui.horizontal(|ui| {
                    if ui::toggle(ui, on).clicked() {
                        toggle = true;
                    }
                    ui.label(ui::muted(if on {
                        crate::i18n::trs("Requests with an Xdebug trigger use a PHP with Xdebug; the others stay as fast as before")
                    } else {
                        crate::i18n::trs("Off: no request loads Xdebug")
                    }));
                });
                ui.end_row();
                ui::form_label(ui, "IDE port");
                ui.horizontal(|ui| {
                    ui.label(RichText::new(port.to_string()).monospace());
                    ui.label(ui::muted("Listen on it in VS Code (PHP Debug) or PhpStorm"));
                });
                ui.end_row();
                ui::form_label(ui, "Triggers");
                ui.label(ui::muted(
                    "The browser extension (XDEBUG_SESSION cookie), ?XDEBUG_TRIGGER=1 in the address, or php-debug instead of php in a terminal",
                ));
                ui.end_row();
            });
            if versions.is_empty() {
                return;
            }
            ui.add_space(ui::S3);
            for v in &versions {
                let is_active = active.as_deref() == Some(v.as_str());
                let installed = services::xdebug_path(&self.settings, v).is_some();
                let pool = services::xdebug_port(&self.settings, if is_active { None } else { Some(v) });
                let running = pool.and_then(|p| self.php_workers.get(&p).map(|(_, c)| (p, c.id())));
                ui.horizontal(|ui| {
                    ui.add_sized([140.0, ui::ROW_H], egui::Label::new(RichText::new(services::short_version(v)).family(ui::semibold())).truncate());
                    if busy && self.xdebug_installing == *v {
                        ui::busy_label(ui, "Installing");
                    } else if let Some((p, pid)) = running {
                        ui.label(RichText::new(crate::trf!("Debugging on port {p} (PID {pid})", p, pid)).color(ui::pal().ok));
                    } else if installed {
                        ui.label(ui::muted("Xdebug installed"));
                    } else {
                        match crate::catalog::xdebug_source(&self.catalog, v) {
                            Some((src, nix)) => {
                                ui.label(ui::muted("Xdebug not installed"));
                                if ui.add_enabled_ui(!busy, |ui| ui::secondary(ui, "Install Xdebug")).inner.clicked() {
                                    install = Some((v.clone(), src, nix));
                                }
                            }
                            None => {
                                ui.label(ui::muted("No Xdebug download for this version"));
                            }
                        }
                    }
                    let log = services::php_extra_log(&format!("{v}-xdebug"));
                    if log.is_file() && ui::secondary(ui, "Log").clicked() {
                        services::open_target(&log.display().to_string());
                    }
                });
            }
        });
        if copied {
            self.notify(crate::i18n::tr("launch.json copied. Paste it into .vscode/launch.json of the project."));
        }
        if toggle {
            self.settings.xdebug = !on;
            self.save_settings();
            self.apply_sites(false);
            if self.settings.xdebug {
                if !versions.iter().any(|v| services::xdebug_path(&self.settings, v).is_some()) {
                    self.notify(crate::i18n::tr("Debug requests is on. Install Xdebug for a PHP version below to use it."));
                } else if self.own_pid(ServiceKind::Php).is_none() {
                    self.notify(crate::i18n::tr("Debug requests is on. It starts with PHP."));
                } else {
                    self.notify(crate::i18n::tr("Debug requests is on. Add ?XDEBUG_TRIGGER=1 to an address, or use the browser extension."));
                }
            } else {
                self.notify(crate::i18n::tr("Debug requests is off."));
            }
        }
        if let Some((folder, src, nix)) = install {
            self.install_xdebug(folder, src, nix);
        }
    }

    fn install_xdebug(&mut self, folder: String, src: String, nix: bool) {
        let job = self.xdebug_job.clone();
        let ctx = self.ctx.clone();
        let settings = self.settings.clone();
        if let Ok(mut g) = job.lock() {
            *g = Some(None);
        }
        self.xdebug_installing = folder.clone();
        std::thread::spawn(move || {
            let r = crate::catalog::install_xdebug_blocking(&settings, &folder, &src, nix);
            if let Ok(mut g) = job.lock() {
                *g = Some(Some(r));
            }
            ctx.request_repaint();
        });
    }

    pub(crate) fn report_xdebug_job(&mut self) {
        let done = self.xdebug_job.lock().ok().and_then(|mut g| if matches!(*g, Some(Some(_))) { g.take().flatten() } else { None });
        match done {
            Some(Ok(msg)) => {
                self.xdebug_installing.clear();
                self.add_log(msg.clone());
                self.notify(msg);
                self.sync_shims(false);
                if self.settings.xdebug {
                    self.apply_sites(false);
                }
            }
            Some(Err(e)) => {
                self.xdebug_installing.clear();
                self.notify_error(crate::trf!("Xdebug wasn't installed: {e}", e));
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn launch_json_is_json() {
        let v: serde_json::Value = serde_json::from_str(&super::launch_json(9003)).unwrap();
        assert_eq!(v["configurations"][0]["port"], 9003);
        assert!(v["configurations"][0].get("pathMappings").is_none());
    }
}
