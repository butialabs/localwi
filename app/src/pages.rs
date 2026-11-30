//! The side menu and every page. Forms are pages, not pop-ups. Styled by `ui`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, FontId, RichText, Sense, Stroke, Vec2};

use crate::services::{self, ServiceKind};
use crate::sites::{self, EnvMode, ProxyRule, SiteKind, SslMode};
use crate::ui::{self, Health};
use crate::{parse_port, App, ConfigEditor, LogView, Page, PrefTab, SvcTab};

const ROW_H: f32 = 30.0;

const ICON_CX: f32 = 18.0;
const TEXT_X: f32 = 36.0;
const DOT_RX: f32 = 14.0;
const FLYOUT_TEXT_X: f32 = 12.0;
const NAV_TEXT_X: &str = "nav_text_x";

fn status_dot(p: &egui::Painter, c: egui::Pos2, h: Health) {
    match h {
        Health::Off => {
            p.circle_stroke(c, 3.5, Stroke::new(1.5_f32, ui::pal().off));
        }
        _ => {
            p.circle_filled(c, 4.0, h.color());
        }
    }
}

fn nav_row(ui: &mut egui::Ui, selected: bool, label: &str, icon: Option<&str>, dot: Option<Health>, accent_text: bool) -> bool {
    nav_row_colored(ui, selected, label, icon, dot, if accent_text { Some(ui::pal().accent_text) } else { None })
}

/// `nav_row` with its own text colour (muted for a service that isn't installed).
fn nav_row_colored(ui: &mut egui::Ui, selected: bool, label: &str, icon: Option<&str>, dot: Option<Health>, text_color: Option<egui::Color32>) -> bool {
    let label = &crate::i18n::tr(label);
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter().clone();
    if selected {
        p.rect_filled(rect, 2.0, ui::pal().accent_soft);
    } else if hovered {
        p.rect_filled(rect, 2.0, ui::pal().hover);
    }
    let cy = rect.center().y;
    let color = if selected { ui::pal().accent_text } else { text_color.unwrap_or(ui::pal().text) };
    if let Some(ic) = icon {
        let ic_color = if selected || text_color.is_some() {
            color
        } else if hovered {
            ui::pal().text
        } else {
            ui::pal().text_muted
        };
        p.text(egui::pos2(rect.left() + ICON_CX, cy), Align2::CENTER_CENTER, ic, FontId::proportional(16.0), ic_color);
    }
    let text_x = ui.data(|d| d.get_temp::<f32>(egui::Id::new(NAV_TEXT_X))).unwrap_or(TEXT_X);
    let x = rect.left() + text_x;
    let right_limit = rect.right() - if dot.is_some() { DOT_RX + 10.0 } else { 8.0 };
    let family = if selected { ui::semibold() } else { egui::FontFamily::Proportional };
    let clip = egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(right_limit, rect.bottom()));
    p.with_clip_rect(clip).text(egui::pos2(x, cy), Align2::LEFT_CENTER, label, FontId::new(ui::T_BODY, family), color);
    if let Some(h) = dot {
        status_dot(&p, egui::pos2(rect.right() - DOT_RX, cy), h);
    }
    resp.clicked()
}

/// Status dot, name and address. Its actions are in the right-click menu and on its page.
fn project_row(ui: &mut egui::Ui, selected: bool, name: &str, sub: &str, kind: &str, dot: Health) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 50.0), Sense::click());
    let p = ui.painter().clone();
    if selected {
        p.rect_filled(rect, 2.0, ui::pal().accent_soft);
    } else if resp.hovered() {
        p.rect_filled(rect, 2.0, ui::pal().hover);
    }
    let x = rect.left() + 12.0;
    match dot {
        Health::Off => {
            p.circle_stroke(egui::pos2(x + 4.0, rect.top() + 17.0), 3.8, Stroke::new(1.5_f32, ui::pal().off));
        }
        _ => {
            p.circle_filled(egui::pos2(x + 4.0, rect.top() + 17.0), 4.2, dot.color());
        }
    }
    let tx = x + 16.0;
    let clip = egui::Rect::from_min_max(egui::pos2(tx, rect.top()), egui::pos2(rect.right() - 10.0, rect.bottom()));
    let pc = p.with_clip_rect(clip);
    pc.text(
        egui::pos2(tx, rect.top() + 17.0),
        Align2::LEFT_CENTER,
        name,
        FontId::new(ui::T_BODY, ui::semibold()),
        if selected { ui::pal().accent_text } else { ui::pal().text },
    );
    pc.text(
        egui::pos2(tx, rect.top() + 35.0),
        Align2::LEFT_CENTER,
        format!("{sub} · {kind}"),
        FontId::new(ui::T_SMALL, egui::FontFamily::Proportional),
        ui::pal().text_muted,
    );
    resp
}

/// A project folder: chevron, name, project count. Click toggles it; the caller adds the
/// right-click menu.
fn folder_header(ui: &mut egui::Ui, name: &str, count: usize, open: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, 2.0, ui::pal().hover);
    }
    let color = if resp.hovered() { ui::pal().text } else { ui::pal().text_muted };
    // Chevron: down when open, right when closed.
    let c = egui::pos2(rect.left() + 14.0, rect.center().y);
    let pts = if open {
        vec![egui::pos2(c.x - 4.0, c.y - 2.0), egui::pos2(c.x + 4.0, c.y - 2.0), egui::pos2(c.x, c.y + 3.0)]
    } else {
        vec![egui::pos2(c.x - 2.0, c.y - 4.0), egui::pos2(c.x - 2.0, c.y + 4.0), egui::pos2(c.x + 3.0, c.y)]
    };
    p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    let name_end =
        p.text(egui::pos2(rect.left() + 26.0, rect.center().y), Align2::LEFT_CENTER, name, FontId::new(13.5, ui::semibold()), ui::pal().text).right();
    p.text(egui::pos2(name_end + 8.0, rect.center().y), Align2::LEFT_CENTER, count.to_string(), FontId::proportional(ui::T_SMALL), ui::pal().text_muted);
    resp
}

fn group_icon(group: &str) -> &'static str {
    use egui_phosphor::regular as ph;
    match group {
        "Webservice" => ph::GLOBE,
        "Languages" => ph::CODE,
        "Databases" => ph::DATABASE,
        "Cache" => ph::LIGHTNING,
        "Email" => ph::ENVELOPE,
        "Storage" => ph::HARD_DRIVES,
        "Modules" => ph::PUZZLE_PIECE,
        "Tools" => ph::WRENCH,
        _ => ph::SQUARES_FOUR,
    }
}

fn icon_button(ui: &mut egui::Ui, icon: &str, selected: bool, dot: Option<Health>, size: Vec2) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    let hovered = resp.hovered();
    if selected {
        p.rect_filled(rect, 2.0, ui::pal().accent_soft);
    } else if hovered {
        p.rect_filled(rect, 2.0, ui::pal().hover);
    }
    let color = if selected {
        ui::pal().accent_text
    } else if hovered {
        ui::pal().text
    } else {
        ui::pal().text_muted
    };
    p.text(rect.center(), Align2::CENTER_CENTER, icon, FontId::proportional(19.0), color);
    // Status beside the icon, on the right like in the full menu. Stopped shows nothing.
    if let Some(h) = dot.filter(|h| *h != Health::Off) {
        p.circle_filled(egui::pos2(rect.right() - 5.0, rect.center().y), 3.0, h.color());
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn group_header(ui: &mut egui::Ui, title: &str, open: bool) -> bool {
    let icon = group_icon(title);
    let title = &crate::i18n::tr(title);
    ui.add_space(ui::S2);
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::click());
    let p = ui.painter();
    let color = if resp.hovered() { ui::pal().text } else { ui::pal().text_muted };
    p.text(egui::pos2(rect.left() + ICON_CX, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(15.0), color);
    p.text(egui::pos2(rect.left() + TEXT_X, rect.center().y), Align2::LEFT_CENTER, title.to_uppercase(), FontId::new(11.5, ui::semibold()), color);
    let c = egui::pos2(rect.right() - DOT_RX, rect.center().y);
    let pts = if open {
        vec![egui::pos2(c.x - 4.0, c.y - 2.0), egui::pos2(c.x + 4.0, c.y - 2.0), egui::pos2(c.x, c.y + 3.0)]
    } else {
        vec![egui::pos2(c.x - 2.0, c.y - 4.0), egui::pos2(c.x - 2.0, c.y + 4.0), egui::pos2(c.x + 3.0, c.y)]
    };
    p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    resp.clicked()
}

/// Page title with actions on the right.
pub(crate) fn page_header(ui: &mut egui::Ui, title: &str, sub: Option<&str>, actions: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui::title(ui, title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
    });
    if let Some(s) = sub {
        ui.label(ui::muted(s));
    }
    ui.add_space(ui::S3);
}

fn port_text(kind: ServiceKind, sv: &crate::settings::ServiceSettings) -> String {
    if kind == ServiceKind::Mailpit {
        format!("{} · web {}", sv.port, services::MAILPIT_WEB_PORT)
    } else if kind == ServiceKind::RustFs {
        format!("{} · console {}", sv.port, services::RUSTFS_CONSOLE_PORT)
    } else if kind.def().has_ssl && sv.ssl_enabled {
        format!("{} · SSL {}", sv.port, sv.ssl_port)
    } else {
        sv.port.to_string()
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()
}

fn read_log(p: &Path) -> String {
    match services::tail(p, 400) {
        Ok(t) if t.trim().is_empty() => crate::i18n::trs("(empty so far)").into(),
        Ok(t) => t,
        Err(e) => e,
    }
}

/// Read-only, selectable log text scrolled to its end. `height`: None takes the room left.
fn log_box(ui: &mut egui::Ui, id: &str, text: &str, height: Option<f32>) {
    let h = height.unwrap_or_else(|| ui.available_height()).max(160.0);
    ui::code_frame().show(ui, |ui| {
        egui::ScrollArea::both().id_salt(id).auto_shrink([false, false]).max_height(h - 20.0).min_scrolled_height(h - 20.0).stick_to_bottom(true).show(
            ui,
            |ui| {
                let mut t = text;
                ui.add(
                    egui::TextEdit::multiline(&mut t).font(egui::FontId::monospace(12.5)).frame(false).desired_width(f32::INFINITY).margin(egui::Margin::ZERO),
                );
            },
        );
    });
}

/// File picker, then the requests table (access log) or the text. `pinned`: the "Pin on top"
/// box of a separate log window. Returns the file picked.
fn project_log_body(
    ui: &mut egui::Ui,
    lv: &mut LogView,
    files: &[PathBuf],
    is_access: bool,
    follow: &mut bool,
    filter: &mut String,
    pinned: Option<&mut bool>,
) -> Option<PathBuf> {
    let mut pick = None;
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("projlog").selected_text(file_name(&lv.path)).width(260.0).show_ui(ui, |ui| {
            for f in files {
                if ui.selectable_label(*f == lv.path, file_name(f)).clicked() {
                    pick = Some(f.clone());
                }
            }
        });
        ui.checkbox(follow, crate::i18n::tr("Follow")).on_hover_text(crate::i18n::tr("Reload every 2 seconds"));
        if let Some(pinned) = pinned {
            ui.checkbox(pinned, crate::i18n::tr("Pin on top")).on_hover_text(crate::i18n::tr("Keep this window above the others"));
        }
        if ui::secondary(ui, "Refresh").clicked() {
            lv.text = read_log(&lv.path);
        }
        if ui::secondary(ui, "Clear").clicked() {
            let _ = std::fs::write(&lv.path, "");
            lv.text = read_log(&lv.path);
        }
        if ui::secondary(ui, "Open in editor").clicked() {
            services::edit_file(&lv.path);
        }
        if ui::secondary(ui, "Copy").clicked() {
            ui.ctx().copy_text(lv.text.clone());
        }
    });
    ui.add_space(ui::S2);
    if is_access {
        ui::search(ui, filter, "Filter by path, method or status", 220.0);
        ui.add_space(ui::S1);
        requests_table(ui, &lv.text, filter);
    } else {
        log_box(ui, "proj_log", &lv.text, None);
    }
    pick
}

/// The log inside the main window (screenshots, systems without a second window).
#[allow(clippy::too_many_arguments)]
fn project_log_inside(
    ctx: &egui::Context,
    name: &str,
    open: &mut bool,
    lv: &mut LogView,
    files: &[PathBuf],
    is_access: bool,
    follow: &mut bool,
    filter: &mut String,
) -> Option<PathBuf> {
    let screen = ctx.screen_rect();
    let size = [(screen.width() - 120.0).clamp(500.0, 1100.0), (screen.height() - 120.0).clamp(320.0, 700.0)];
    let mut pick = None;
    egui::Window::new(crate::trf!("Logs: {name}", name))
        .open(open)
        .default_size(size)
        .min_size([420.0, 240.0])
        .resizable(true)
        .show(ctx, |ui| pick = project_log_body(ui, lv, files, is_access, follow, filter, None));
    pick
}

/// Access log table, newest first, status and slow requests coloured. At most 200 rows;
/// `filter` matches path, method or status.
fn requests_table(ui: &mut egui::Ui, text: &str, filter: &str) {
    let f = filter.trim().to_lowercase();
    let lines: Vec<sites::AccessLine> = text
        .lines()
        .filter_map(sites::parse_access_line)
        .rev()
        .filter(|l| f.is_empty() || l.path.to_lowercase().contains(&f) || l.method.to_lowercase().contains(&f) || l.status.to_string().contains(&f))
        .take(200)
        .collect();
    if lines.is_empty() {
        ui.label(ui::muted(if f.is_empty() { crate::i18n::trs("(no requests yet)") } else { crate::i18n::trs("(no matching requests)") }));
        return;
    }
    let ms = |s: f32| (s * 1000.0).round() as u64;
    let ms_color = |s: f32| {
        if s >= 2.0 {
            ui::pal().danger
        } else if s >= 0.5 {
            ui::pal().warn
        } else {
            ui::pal().text_muted
        }
    };
    ui::table(
        ui,
        &[
            ui::col("Time", 1.3),
            ui::col("Method", 0.8),
            ui::col("Path", 4.0),
            ui::col("Status", 0.8),
            ui::col("Bytes", 0.8),
            ui::col("ms", 0.7),
            ui::col("App ms", 0.8),
        ],
        lines.len(),
        24.0,
        |ui, r, c| {
            let l = &lines[r];
            let mono = egui::FontId::monospace(12.0);
            let cell = |t: String, color: egui::Color32| RichText::new(t).font(mono.clone()).color(color);
            match c {
                0 => ui.label(cell(short_time(l.time.as_str()).to_string(), ui::pal().text_muted)),
                1 => ui.label(cell(l.method.clone(), ui::pal().text)),
                2 => ui.label(cell(l.path.clone(), ui::pal().text)),
                3 => {
                    let color = match l.status {
                        500..=599 => ui::pal().danger,
                        400..=499 => ui::pal().warn,
                        300..=399 => ui::pal().text_muted,
                        _ => ui::pal().ok,
                    };
                    ui.label(cell(l.status.to_string(), color))
                }
                4 => ui.label(cell(l.bytes.to_string(), ui::pal().text_muted)),
                5 => ui.label(cell(ms(l.rt).to_string(), ms_color(l.rt))),
                _ => match l.ut {
                    Some(ut) => ui.label(cell(ms(ut).to_string(), ms_color(ut))),
                    None => ui.label(cell("-".into(), ui::pal().off)),
                },
            };
        },
    );
}

/// "24/Nov/2026:10:15:30 -0300" -> "10:15:30".
fn short_time(t: &str) -> &str {
    t.split_once(':').and_then(|(_, rest)| rest.split(' ').next()).unwrap_or(t)
}

/// The project form's state, compared to tell whether it was edited.
fn editor_key(ed: &crate::SiteEditor) -> String {
    format!("{:?}|{}|{}|{}", editor_site(ed), ed.port_text, ed.ssl_port_text, ed.app_port_text)
}

/// The Procfile or Scheduled tasks form's fields.
fn line_key(f: &crate::LineForm) -> String {
    format!("{}\n{}\n{}", f.a, f.b, f.autorun)
}

fn line_edited(f: &crate::LineForm) -> bool {
    f.initial.as_ref().is_some_and(|i| *i != line_key(f))
}

/// The project as Save would store it (unparsable ports keep their old values; Save reports them).
fn editor_site(ed: &crate::SiteEditor) -> sites::Site {
    let mut site = ed.site.clone();
    site.name = site.name.trim().to_string();
    site.host = site.host.trim().to_lowercase();
    site.group = site.group.trim().to_string();
    site.custom_conf = if ed.customize { Some(ed.conf_text.clone()) } else { None };
    site.rewrite = if ed.rewrite_text == sites::rewrite_template(site.kind.default_rewrite()) { None } else { Some(ed.rewrite_text.clone()) };
    if let Ok(p) = ed.app_port_text.trim().parse::<u16>() {
        site.app_port = p;
    }
    if site.custom_ports {
        if let (Ok(a), Ok(b)) = (ed.port_text.trim().parse::<u16>(), ed.ssl_port_text.trim().parse::<u16>()) {
            site.port = a;
            site.ssl_port = b;
        }
    }
    site
}

/// Nginx's verdict on the project config, checked in the background (`nginx -t` on a scratch
/// copy) once the form pauses.
fn nginx_check_line(ui: &mut egui::Ui, ed: &mut crate::SiteEditor, settings: &crate::settings::Settings, all: &[sites::Site], screenshot: bool) {
    use std::hash::{Hash, Hasher};
    if services::exe_path(settings, ServiceKind::Nginx).is_none() {
        ui.label(ui::small_muted("Install Nginx to check the config while you edit it."));
        return;
    }
    let site = editor_site(ed);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (site.enabled, &site.host, site.conf(settings)).hash(&mut h);
    let key = h.finish().max(1);
    if key != ed.edit_key {
        ed.edit_key = key;
        ed.edited_at = std::time::Instant::now();
    }
    let state = ed.check.lock().map(|c| c.clone()).unwrap_or_default();
    let rest = std::time::Duration::from_millis(700);
    if state.for_key != key && !state.running && !screenshot {
        let waited = ed.edited_at.elapsed();
        if waited >= rest {
            if let Ok(mut c) = ed.check.lock() {
                c.running = true;
            }
            let (check, settings, list, ctx) = (ed.check.clone(), settings.clone(), with_edited(all, ed.editing, site), ui.ctx().clone());
            std::thread::spawn(move || {
                let r = sites::check_nginx(&settings, &list);
                if let Ok(mut c) = check.lock() {
                    *c = crate::NginxCheck { running: false, for_key: key, result: Some(r) };
                }
                ctx.request_repaint();
            });
        } else {
            ui.ctx().request_repaint_after(rest - waited);
        }
    }
    match (&state.result, state.for_key == key) {
        (Some(Ok(())), true) => {
            ui.label(RichText::new(crate::i18n::tr("Nginx accepts this config.")).color(ui::pal().ok).size(ui::T_SMALL));
        }
        (Some(Err(e)), true) => {
            ui.label(RichText::new(format!("{} {}", crate::i18n::tr("Nginx refuses it:"), e.describe())).color(ui::pal().danger).size(ui::T_SMALL));
        }
        _ => ui::busy_label(ui, "Checking with Nginx..."),
    }
}

/// Every project, with this one as edited.
fn with_edited(all: &[sites::Site], idx: Option<usize>, site: sites::Site) -> Vec<sites::Site> {
    let mut list = all.to_vec();
    match idx.filter(|i| *i < list.len()) {
        Some(i) => list[i] = site,
        None => list.push(site),
    }
    list
}

/// "Sites in subfolders": c:\www\alice\blog served at alice.test/blog.
fn subapps_card(ui: &mut egui::Ui, site: &mut sites::Site) {
    let note_id = egui::Id::new("subapps_find_note");
    ui::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui::section(ui, "Sites in subfolders");
            if site.can_have_subapps() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui::secondary(ui, "Add").clicked() {
                        site.subapps.push(sites::SubApp { folder: String::new(), path: String::new(), kind: SiteKind::WordPress });
                    }
                    if ui::secondary(ui, "Find").on_hover_text(crate::i18n::tr("Look for WordPress and PHP sites in the project's subfolders")).clicked() {
                        let found = sites::detect_subapps(Path::new(&site.root));
                        let mut added = 0;
                        for a in found {
                            if !site.subapps.iter().any(|b| b.folder_clean().eq_ignore_ascii_case(&a.folder)) {
                                site.subapps.push(a);
                                added += 1;
                            }
                        }
                        let note = if added > 0 {
                            format!("{added} {}", crate::i18n::tr("site(s) found. Save to serve them."))
                        } else {
                            crate::i18n::tr("No new WordPress or PHP site in the subfolders.")
                        };
                        ui.data_mut(|d| d.insert_temp(note_id, note));
                    }
                });
            }
        });
        if !site.can_have_subapps() {
            ui.label(RichText::new(crate::i18n::tr("This type doesn't serve subfolders: switch to Static or PHP to serve them.")).color(ui::pal().warn));
            return;
        }
        ui.label(ui::muted("Sites inside this project's folder, served on its address plus a path (alice.test/blog). Modules treat each as its own site."));
        if let Some(n) = ui.data(|d| d.get_temp::<String>(note_id)) {
            ui.label(ui::small_muted(n));
        }
        if site.subapps.is_empty() {
            ui.label(ui::small_muted("None."));
        }
        let host = site.host.trim().to_string();
        let mut remove: Option<usize> = None;
        for (i, a) in site.subapps.iter_mut().enumerate() {
            ui.add_space(ui::S2);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut a.folder).margin(ui::FIELD_MARGIN).desired_width(180.0).hint_text(crate::i18n::tr("folder, e.g. blog")));
                ui.label(ui::muted("at"));
                let default_path = format!("/{}", a.folder_clean());
                ui.add(egui::TextEdit::singleline(&mut a.path).margin(ui::FIELD_MARGIN).desired_width(140.0).hint_text(default_path));
                egui::ComboBox::from_id_salt(("subapp_kind", i)).selected_text(a.kind.short()).width(130.0).show_ui(ui, |ui| {
                    for k in sites::SUBAPP_KINDS {
                        ui.selectable_value(&mut a.kind, k, k.short());
                    }
                });
                if ui::danger(ui, "Remove").clicked() {
                    remove = Some(i);
                }
            });
            if !host.is_empty() && !a.folder_clean().is_empty() {
                ui.label(ui::small_muted(format!("{host}{}/", a.url_path())));
            }
        }
        if let Some(i) = remove {
            site.subapps.remove(i);
        }
    });
}

/// Label column + control column.
pub(crate) fn form_grid(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id).num_columns(2).spacing([ui::S4, ui::S3]).min_col_width(150.0).show(ui, add);
}

impl App {
    // ================================================================= side menu

    pub(crate) fn sidebar(&mut self, ui: &mut egui::Ui) {
        if self.settings.sidebar_collapsed {
            self.sidebar_rail(ui);
            return;
        }
        self.flyout = None;
        ui.spacing_mut().item_spacing.y = 2.0;
        let (up, total) = self.running_count();
        let mut toggle = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            toggle = icon_button(ui, egui_phosphor::regular::SIDEBAR_SIMPLE, false, None, Vec2::new(ICON_CX * 2.0, ROW_H))
                .on_hover_text(crate::i18n::tr("Collapse the menu (Ctrl+B)"))
                .clicked();
            ui.label(ui::small_muted(crate::trf!("{up} of {total} services running", up, total)));
        });
        if toggle {
            self.toggle_sidebar();
        }
        ui.add_space(ui::S1);
        ui.separator();

        let update = self.update_available();
        // Preferences, the update notice and the version line.
        let bottom_h = (if update.is_some() { 2.0 } else { 1.0 }) * ROW_H + 18.0 + 22.0;
        let avail = ui.available_height() - bottom_h;
        egui::ScrollArea::vertical().max_height(avail).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if nav_row(ui, self.page == Page::Overview, "Overview", Some(group_icon("Overview")), None, false) {
                self.leave(|a| a.page = Page::Overview);
            }
            for (cat, kinds) in services::CATEGORIES {
                if self.visible_services(kinds).is_empty() {
                    continue;
                }
                let open = !self.closed_groups.contains(cat);
                if group_header(ui, cat, open) {
                    self.toggle_group(cat);
                }
                if open {
                    self.service_items(ui, kinds);
                }
            }
            let open = !self.closed_groups.contains("modules");
            if group_header(ui, "Modules", open) {
                self.toggle_group("modules");
            }
            if open {
                self.module_items(ui);
            }
            let open = !self.closed_groups.contains("tools");
            if group_header(ui, "Tools", open) {
                self.toggle_group("tools");
            }
            if open {
                self.tool_items(ui);
            }
        });

        ui.separator();
        if nav_row(ui, self.page == Page::Preferences, "Preferences", Some(egui_phosphor::regular::GEAR), None, false) {
            self.open_prefs(None);
        }
        // A newer version, above the current one.
        if let Some(v) = update {
            let label = if v == "ready" { crate::i18n::tr("Restart to finish updating") } else { crate::trf!("Update to {v}", v) };
            if nav_row(ui, false, &label, Some(egui_phosphor::regular::ARROW_CIRCLE_UP), None, true) {
                self.open_prefs(Some(PrefTab::Updates));
            }
        }
        ui.add_space(ui::S1);
        ui.horizontal(|ui| {
            ui.add_space(ui::S3);
            ui.label(ui::small_muted(format!("Localwi {}", crate::updater::CURRENT)));
        });
    }

    pub(crate) fn toggle_sidebar(&mut self) {
        self.settings.sidebar_collapsed = !self.settings.sidebar_collapsed;
        self.flyout = None;
        self.save_settings();
    }

    fn visible_services(&self, kinds: &[ServiceKind]) -> Vec<ServiceKind> {
        kinds.iter().copied().filter(|k| !self.settings.is_hidden(*k)).collect()
    }

    fn group_health(&mut self, kinds: &[ServiceKind]) -> Health {
        let installed: Vec<ServiceKind> = kinds.iter().copied().filter(|k| self.installed(*k)).collect();
        let hs: Vec<Health> = installed.into_iter().map(|k| self.health(k)).collect();
        if hs.contains(&Health::Failed) {
            Health::Failed
        } else if hs.contains(&Health::On) {
            Health::On
        } else if hs.contains(&Health::Other) {
            Health::Other
        } else {
            Health::Off
        }
    }

    fn service_items(&mut self, ui: &mut egui::Ui, kinds: &[ServiceKind]) -> bool {
        let mut clicked = false;
        for k in self.visible_services(kinds) {
            let name = services::display_name(&self.settings, k);
            let selected = self.page == Page::Service(k);
            if !self.installed(k) {
                if nav_row_colored(ui, selected, &name, None, None, Some(ui::pal().text_muted)) {
                    clicked = true;
                    self.leave(move |a| {
                        a.page = Page::Service(k);
                        a.svc_tab = SvcTab::Versions;
                    });
                }
                continue;
            }
            let h = self.health(k);
            if nav_row(ui, selected, &name, None, Some(h), false) {
                clicked = true;
                self.leave(move |a| a.page = Page::Service(k));
            }
        }
        clicked
    }

    fn module_items(&mut self, ui: &mut egui::Ui) -> bool {
        let mut clicked = false;
        for m in crate::modules::ALL_MODULES {
            let selected = self.page == Page::Module(m);
            let (ready, busy) = match m {
                crate::modules::ModuleKind::WordPress => (crate::tools::path(&self.settings.root, crate::tools::Tool::WpCli).is_some(), self.wp.running()),
                crate::modules::ModuleKind::Security => (true, self.sec.running()),
            };
            let label = if busy { crate::trf!("{name} (working)", name = m.name()) } else { m.name().to_string() };
            let row = if ready {
                nav_row(ui, selected, &label, None, busy.then_some(Health::Other), false)
            } else {
                nav_row_colored(ui, selected, &label, None, None, Some(ui::pal().text_muted))
            };
            if row {
                clicked = true;
                self.leave(move |a| a.page = Page::Module(m));
            }
        }
        clicked
    }

    fn tool_items(&mut self, ui: &mut egui::Ui) -> bool {
        let mut clicked = false;
        if nav_row(ui, false, "Terminal", None, None, false) {
            clicked = true;
            let d = self.settings.document_root.clone();
            self.open_terminal_at(&d, None);
        }
        if nav_row(ui, false, "Open root folder", None, None, false) {
            clicked = true;
            self.open_root();
        }
        if nav_row(ui, self.page == Page::Cron, "Scheduled tasks (cron)", None, None, false) {
            clicked = true;
            self.leave(|a| a.page = Page::Cron);
        }
        if nav_row(ui, self.page == Page::Procfile, "Procfile", None, None, false) {
            clicked = true;
            self.leave(|a| {
                a.reload_localwi_procfile();
                a.page = Page::Procfile;
            });
        }
        if nav_row(ui, self.page == Page::Hosts, "Hosts file", None, None, false) {
            clicked = true;
            self.leave(|a| {
                if !matches!(&a.hosts_edit, Some(Ok((t, s))) if t != s) {
                    a.hosts_edit = None;
                }
                a.page = Page::Hosts;
            });
        }
        if nav_row(ui, self.page == Page::Activity, "Activity log", None, None, false) {
            clicked = true;
            self.leave(|a| a.page = Page::Activity);
        }
        clicked
    }

    fn sidebar_rail(&mut self, ui: &mut egui::Ui) {
        use egui_phosphor::regular as ph;
        ui.spacing_mut().item_spacing.y = 4.0;
        let size = Vec2::new(ui.available_width(), 36.0);
        if icon_button(ui, ph::SIDEBAR_SIMPLE, false, None, size).on_hover_text(crate::i18n::tr("Expand the menu (Ctrl+B)")).clicked() {
            self.toggle_sidebar();
            return;
        }
        ui.separator();
        let now = Instant::now();
        let mut hovered: Option<(&'static str, egui::Rect)> = None;

        let r = icon_button(ui, group_icon("Overview"), self.page == Page::Overview, None, size).on_hover_text(crate::i18n::tr("Overview"));
        if r.clicked() {
            self.leave(|a| a.page = Page::Overview);
        }
        for (cat, kinds) in services::CATEGORIES {
            let present = self.visible_services(kinds);
            if present.is_empty() {
                continue;
            }
            let selected = present.iter().any(|k| self.page == Page::Service(*k));
            let h = self.group_health(&present);
            let r = icon_button(ui, group_icon(cat), selected, Some(h), size);
            if r.hovered() {
                hovered = Some((cat, r.rect));
            }
            if r.clicked() && present.len() == 1 {
                let k = present[0];
                let installed = self.installed(k);
                self.flyout = None;
                self.leave(move |a| {
                    a.page = Page::Service(k);
                    if !installed {
                        a.svc_tab = SvcTab::Versions;
                    }
                });
            }
        }
        let selected = matches!(self.page, Page::Module(_));
        let r = icon_button(ui, group_icon("Modules"), selected, None, size);
        if r.hovered() {
            hovered = Some(("Modules", r.rect));
        }
        let selected = matches!(self.page, Page::Cron | Page::Procfile | Page::Hosts | Page::Activity);
        let r = icon_button(ui, group_icon("Tools"), selected, None, size);
        if r.hovered() {
            hovered = Some(("Tools", r.rect));
        }

        let update = self.update_available();
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            let r = icon_button(ui, ph::GEAR, self.page == Page::Preferences, None, size).on_hover_text(crate::i18n::tr("Preferences"));
            if r.clicked() {
                self.open_prefs(None);
            }
            if let Some(v) = update {
                let label = if v == "ready" { crate::i18n::tr("Restart to finish updating") } else { crate::trf!("Update to {v}", v) };
                if icon_button(ui, ph::ARROW_CIRCLE_UP, true, None, size).on_hover_text(label).clicked() {
                    self.open_prefs(Some(PrefTab::Updates));
                }
            }
        });

        if let Some((key, rect)) = hovered {
            self.flyout = Some((key, rect, now));
        }
        self.rail_flyout(ui.ctx(), now);
    }

    fn rail_flyout(&mut self, ctx: &egui::Context, now: Instant) {
        let Some((key, icon, since)) = self.flyout else { return };
        let mut clicked = false;
        let area = egui::Area::new(egui::Id::new("rail_flyout"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(icon.right() + 4.0, icon.top()))
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                    ui.set_width(210.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let (hr, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
                    ui.painter().text(
                        egui::pos2(hr.left() + FLYOUT_TEXT_X, hr.center().y),
                        Align2::LEFT_CENTER,
                        crate::i18n::tr(key).to_uppercase(),
                        FontId::new(11.5, ui::semibold()),
                        ui::pal().text_muted,
                    );
                    ui.data_mut(|d| d.insert_temp(egui::Id::new(NAV_TEXT_X), FLYOUT_TEXT_X));
                    clicked = match key {
                        "Modules" => self.module_items(ui),
                        "Tools" => self.tool_items(ui),
                        cat => match services::CATEGORIES.iter().find(|(c, _)| *c == cat) {
                            Some((_, kinds)) => self.service_items(ui, kinds),
                            None => false,
                        },
                    };
                    ui.data_mut(|d| d.remove::<f32>(egui::Id::new(NAV_TEXT_X)));
                });
            });
        let pointer = ctx.pointer_hover_pos();
        let zone = icon.union(area.response.rect).expand(2.0);
        let inside = pointer.is_some_and(|p| zone.contains(p));
        if clicked {
            self.flyout = None;
        } else if inside {
            self.flyout = Some((key, icon, now));
        } else if now.duration_since(since) > Duration::from_millis(200) {
            self.flyout = None;
        } else {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn update_available(&self) -> Option<String> {
        match self.updater.lock().map(|g| g.state.clone()) {
            Ok(crate::updater::State::Available { version, .. }) => Some(version),
            Ok(crate::updater::State::Ready) => Some("ready".into()),
            _ => None,
        }
    }

    fn toggle_group(&mut self, g: &'static str) {
        if !self.closed_groups.remove(g) {
            self.closed_groups.insert(g);
        }
    }

    // ================================================================= projects column

    /// The middle column, between the services menu and the settings.
    pub(crate) fn projects_column(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new(crate::i18n::tr("Projects")).size(ui::T_SECTION).family(ui::semibold()));
            ui.label(ui::small_muted(self.sites.len().to_string()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::primary(ui, "Add").on_hover_text(crate::i18n::tr("Add a project")).clicked() {
                    self.open_editor(None, None);
                }
            });
        });
        ui.add_space(ui::S1);
        ui::search(ui, &mut self.site_filter, "Search projects", f32::INFINITY);
        ui.add_space(ui::S2);
        let filter = self.site_filter.to_lowercase();
        let editing = if self.page == Page::SiteEdit { self.editor.as_ref().and_then(|e| e.editing) } else { None };
        let adding = self.page == Page::SiteEdit && self.editor.as_ref().is_some_and(|e| e.editing.is_none());
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if adding {
                project_row(ui, true, crate::i18n::trs("New project"), crate::i18n::trs("not saved yet"), crate::i18n::trs("draft"), Health::Off);
            }
            if self.sites.is_empty() && !adding {
                ui.add_space(ui::S3);
                ui.label(ui::muted("No projects yet. \"Add\" asks for a folder, a type and an address."));
            }
            // Projects in folders first, then the rest.
            let shown: Vec<usize> = (0..self.sites.len())
                .filter(|i| {
                    let s = &self.sites[*i];
                    filter.is_empty()
                        || s.name.to_lowercase().contains(&filter)
                        || s.host.to_lowercase().contains(&filter)
                        || s.aliases.to_lowercase().contains(&filter)
                        || s.group.to_lowercase().contains(&filter)
                })
                .collect();
            let mut folder_act: Option<(String, bool)> = None;
            for folder in sites::folders(&self.sites) {
                let key = folder.to_lowercase();
                let inside: Vec<usize> = shown.iter().copied().filter(|i| self.sites[*i].group.trim().eq_ignore_ascii_case(&folder)).collect();
                if inside.is_empty() {
                    continue;
                }
                // While searching, every folder with a match is open.
                let open = !filter.is_empty() || !self.closed_folders.contains(&key);
                let resp = folder_header(ui, &folder, inside.len(), open);
                if resp.clicked() && filter.is_empty() && !self.closed_folders.remove(&key) {
                    self.closed_folders.insert(key.clone());
                }
                resp.context_menu(|ui| {
                    if ui.button(crate::i18n::tr("Rename folder...")).clicked() {
                        folder_act = Some((folder.clone(), true));
                        ui.close_menu();
                    }
                    if ui.button(crate::i18n::tr("Remove folder (keep its projects)")).clicked() {
                        folder_act = Some((folder.clone(), false));
                        ui.close_menu();
                    }
                });
                if open {
                    for i in inside {
                        ui.horizontal(|ui| {
                            ui.add_space(14.0);
                            ui.vertical(|ui| self.project_list_row(ui, i, editing));
                        });
                    }
                }
            }
            let loose: Vec<usize> = shown.into_iter().filter(|i| self.sites[*i].group.trim().is_empty()).collect();
            for i in loose {
                self.project_list_row(ui, i, editing);
            }
            match folder_act {
                Some((f, true)) => self.folder_rename = Some((f.clone(), f)),
                Some((f, false)) => self.set_folder(&f, ""),
                None => {}
            }
        });
        self.folder_rename_dialog(ui.ctx());
    }

    /// Move every project in folder `from` to `to` ("" = none) and save.
    fn set_folder(&mut self, from: &str, to: &str) {
        let to = to.trim();
        for s in self.sites.iter_mut().filter(|s| s.group.trim().eq_ignore_ascii_case(from)) {
            s.group = to.to_string();
        }
        // An open editor follows, so its Save doesn't undo this.
        if let Some(ed) = &mut self.editor {
            if ed.site.group.trim().eq_ignore_ascii_case(from) {
                ed.site.group = to.to_string();
            }
        }
        if let Err(e) = sites::save(&self.sites) {
            self.notify_error(crate::trf!("Couldn't save the projects: {e}", e));
        }
    }

    fn folder_rename_dialog(&mut self, ctx: &egui::Context) {
        let Some((from, mut to)) = self.folder_rename.clone() else { return };
        let (mut ok, mut cancel) = (false, false);
        egui::Modal::new(egui::Id::new("rename_folder")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui::section(ui, &format!("{} \"{from}\"", crate::i18n::tr("Rename folder")));
            ui.add_space(ui::S2);
            let r = ui.add(egui::TextEdit::singleline(&mut to).margin(ui::FIELD_MARGIN).desired_width(f32::INFINITY));
            r.request_focus();
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                ok = true;
            }
            ui.label(ui::small_muted("Empty: the projects leave the folder."));
            ui.add_space(ui::S3);
            ui.horizontal(|ui| {
                if ui::primary(ui, "Rename").clicked() {
                    ok = true;
                }
                if ui::secondary(ui, "Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if ok {
            self.folder_rename = None;
            self.closed_folders.remove(&from.to_lowercase());
            self.set_folder(&from, &to);
        } else if cancel {
            self.folder_rename = None;
        } else {
            self.folder_rename = Some((from, to));
        }
    }

    fn project_list_row(&mut self, ui: &mut egui::Ui, i: usize, editing: Option<usize>) {
        let s = self.sites[i].clone();
        let runnable = s.runnable();
        let running = runnable && self.project_running(&s.name);
        let h = if running || (!runnable && s.enabled && s.has_address()) { Health::On } else { Health::Off };
        let mut sub = if s.has_address() {
            if s.enabled {
                s.host.clone()
            } else {
                crate::trf!("{host} (not served)", host = s.host)
            }
        } else {
            crate::i18n::trs("No address").to_string()
        };
        if let Some(g) = self.git.get(&s.name).filter(|g| g.error.is_none()) {
            sub = format!("{sub}  \u{b7}  {}", g.chip());
        }
        if self.tunnels.contains_key(&s.name) {
            sub = crate::trf!("{sub}  \u{b7}  public", sub);
        }
        let resp = project_row(ui, editing == Some(i), &s.name, &sub, s.kind.short(), h);
        if resp.clicked() {
            self.open_editor(Some(i), None);
        }
        let mut act: Option<u8> = None;
        resp.context_menu(|ui| {
            if s.has_address() && s.enabled && ui.button(crate::i18n::tr("Open in browser")).clicked() {
                act = Some(0);
                ui.close_menu();
            }
            if ui.button(crate::i18n::tr("Terminal")).clicked() {
                act = Some(1);
                ui.close_menu();
            }
            if runnable {
                let label = if running { crate::i18n::tr("Stop processes") } else { crate::i18n::tr("Start processes") };
                if ui.button(label).clicked() {
                    act = Some(2);
                    ui.close_menu();
                }
            }
            ui.separator();
            if ui.button(RichText::new(crate::i18n::tr("Delete...")).color(ui::pal().danger)).clicked() {
                act = Some(3);
                ui.close_menu();
            }
        });
        match act {
            Some(0) => services::open_url(&s.url(&self.settings)),
            Some(1) => self.open_terminal_at(Path::new(&s.root), None),
            Some(2) if running => self.stop_project(&s.name),
            Some(2) => self.start_project(i, false),
            Some(3) => self.confirm_delete = Some(i),
            _ => {}
        }
    }

    /// Toasts close after a few seconds (errors stay longer) or on click; hovering keeps them.
    pub(crate) fn toasts_area(&mut self, ctx: &egui::Context) {
        let life = |error: bool| Duration::from_secs(if error { 8 } else { 5 });
        let now = Instant::now();
        self.toasts.retain(|t| now.duration_since(t.born) < life(t.error));
        if self.toasts.is_empty() {
            return;
        }
        let mut dismiss: Option<usize> = None;
        let mut hovered: Option<usize> = None;
        let width = 340.0;
        egui::Area::new(egui::Id::new("toasts")).order(egui::Order::Foreground).anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -16.0)).show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            for (i, t) in self.toasts.iter().enumerate() {
                let (fill, stroke, fg) = if t.error {
                    (ui::pal().danger_soft, ui::pal().danger_line, ui::pal().danger)
                } else {
                    (ui::pal().notice_bg, ui::pal().border_strong, ui::pal().text)
                };
                let mut elided = false;
                let frame = egui::Frame::default()
                    .fill(fill)
                    .stroke(Stroke::new(1.0_f32, stroke))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .shadow(ui.visuals().popup_shadow)
                    .show(ui, |ui| {
                        ui.set_width(width);
                        let mut job = egui::text::LayoutJob::simple(t.text.clone(), egui::TextStyle::Body.resolve(ui.style()), fg, width);
                        job.wrap.max_rows = 4;
                        let galley = ui.fonts(|f| f.layout_job(job));
                        elided = galley.elided;
                        ui.add(egui::Label::new(galley).selectable(false));
                    });
                let r = ui.interact(frame.response.rect, egui::Id::new(("toast", i)), Sense::click());
                if r.hovered() {
                    hovered = Some(i);
                }
                let r = if elided { r.on_hover_text(&t.text) } else { r.on_hover_text(crate::i18n::tr("Click to close")) };
                if r.clicked() {
                    dismiss = Some(i);
                }
            }
        });
        if let Some(i) = hovered {
            // Hovered: its clock restarts when the pointer leaves.
            self.toasts[i].born = now;
        }
        if let Some(i) = dismiss {
            self.toasts.remove(i);
        }
        if let Some(next) = self.toasts.iter().map(|t| life(t.error).saturating_sub(now.duration_since(t.born))).min() {
            ctx.request_repaint_after(next + Duration::from_millis(30));
        }
    }

    // ================================================================= overview

    pub(crate) fn page_overview(&mut self, ui: &mut egui::Ui) {
        let any = self.any_running();
        page_header(ui, "Overview", Some("Your local services at a glance."), |ui| {
            if any {
                if ui::secondary(ui, "Stop all").clicked() {
                    self.stop_all();
                }
            } else if ui::primary(ui, "Start all").clicked() {
                self.start_all();
            }
        });
        // Tunnel-shared projects first: anyone can open them.
        let mut shared: Vec<(String, Option<String>)> = self.tunnels.iter().map(|(n, t)| (n.clone(), t.url.clone())).collect();
        shared.sort();
        let mut stop_share: Option<String> = None;
        ui::page_scroll(ui, "overview", |ui| {
            if !shared.is_empty() {
                ui::card(ui, |ui| {
                    ui::section(ui, "Shared projects");
                    ui.label(ui::muted("Open to anyone with the address while Localwi runs."));
                    ui.add_space(ui::S2);
                    for (n, (name, url)) in shared.iter().enumerate() {
                        if n > 0 {
                            ui.add_space(ui::S3);
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(name).strong());
                            match url {
                                Some(u) => {
                                    ui.add(egui::Label::new(RichText::new(u).monospace()).truncate()).on_hover_text(u);
                                }
                                None => {
                                    ui.label(ui::muted("opening..."));
                                }
                            }
                        });
                        ui.add_space(ui::S1);
                        ui.horizontal(|ui| {
                            if let Some(u) = url {
                                if ui::secondary(ui, "Copy").clicked() {
                                    ui.ctx().copy_text(u.clone());
                                }
                                if ui::secondary(ui, "Open").clicked() {
                                    services::open_url(u);
                                }
                            }
                            if ui::danger(ui, "Stop sharing").clicked() {
                                stop_share = Some(name.clone());
                            }
                        });
                    }
                });
                ui.add_space(ui::S4);
            }
            struct Row {
                k: ServiceKind,
                h: Health,
                name: String,
                ver: String,
                port: String,
                state: String,
            }
            let rows: Vec<Row> = self
                .installed_services()
                .into_iter()
                .map(|k| {
                    let h = self.health(k);
                    let sv = self.settings.services[&k].clone();
                    Row {
                        k,
                        h,
                        name: services::display_name(&self.settings, k),
                        ver: services::current_version(&self.settings, k).map(|v| services::short_version(&v)).unwrap_or_default(),
                        port: port_text(k, &sv),
                        state: match (h, self.own_pid(k)) {
                            (Health::On, Some(pid)) => format!("{} · PID {pid}", crate::i18n::tr("Running")),
                            (other, _) => other.label().to_string(),
                        },
                    }
                })
                .collect();
            if rows.is_empty() {
                ui::card(ui, |ui| {
                    ui.label(ui::muted(
                        "Nothing installed yet. Pick a service on the left and install a version from its Versions tab. PHP projects need Nginx and PHP, plus a database if used.",
                    ));
                });
                return;
            }
            let mut open: Option<ServiceKind> = None;
            let mut toggle: Option<ServiceKind> = None;
            ui::table(
                ui,
                &[ui::col("Service", 3.0), ui::col("Version", 2.0), ui::col("Port", 2.0), ui::col("On", 1.0).min_w(ui::SWITCH_COL_W)],
                rows.len(),
                48.0,
                |ui, r, c| {
                    let row = &rows[r];
                    match c {
                        0 => {
                            ui::dot_with_tip(ui, row.h, &row.state);
                            let r = ui.add(egui::Label::new(RichText::new(&row.name).color(ui::pal().text)).sense(Sense::click()).selectable(false));
                            if r.on_hover_text(&row.state).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                open = Some(row.k);
                            }
                        }
                        1 => {
                            ui.label(ui::muted(&row.ver));
                        }
                        2 => {
                            ui.label(ui::muted(&row.port));
                        }
                        _ => {
                            let on = matches!(row.h, Health::On | Health::Other);
                            if ui::toggle(ui, on).on_hover_text(if on { crate::i18n::trs("Stop") } else { crate::i18n::trs("Start") }).clicked() {
                                toggle = Some(row.k);
                            }
                        }
                    }
                },
            );
            if let Some(k) = open {
                self.page = Page::Service(k);
            }
            if let Some(k) = toggle {
                self.toggle_service(k);
            }
        });
        if let Some(n) = stop_share {
            self.stop_tunnel(&n);
        }
    }

    // ================================================================= one service

    pub(crate) fn page_service(&mut self, ui: &mut egui::Ui, kind: ServiceKind) {
        let h = self.health(kind);
        let running = matches!(h, Health::On | Health::Other);
        let installed = self.installed(kind);
        let version = services::current_version(&self.settings, kind).unwrap_or_else(|| "not installed".into());
        let pid = self.own_pid(kind);

        let state = if !installed && !running {
            crate::i18n::tr("Not installed")
        } else {
            match pid {
                Some(p) => format!("{} · PID {p}", crate::i18n::tr(h.label())),
                None => crate::i18n::tr(h.label()),
            }
        };
        ui.horizontal(|ui| {
            ui::dot_with_tip(ui, h, &state);
            ui::title(ui, &services::display_name(&self.settings, kind));
            ui.label(ui::muted(services::short_version(&version)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::danger(ui, "Kill")
                    .on_hover_text(crate::i18n::tr("Force-end its process, anything running its program and whatever holds its port"))
                    .clicked()
                {
                    self.ask_kill(crate::KillTarget::Service(kind));
                }
                // Not installed: the Versions tab installs it.
                if installed || running {
                    if kind == ServiceKind::Nginx && ui::secondary(ui, "Reload").clicked() {
                        self.reload_nginx();
                    }
                    if ui::secondary(ui, "Restart").clicked() {
                        self.restart_service(kind);
                    }
                    if running {
                        if ui::secondary(ui, "Stop").clicked() {
                            self.stop_service(kind);
                        }
                    } else if ui::primary(ui, "Start").clicked() {
                        self.start_service(kind);
                    }
                }
            });
        });
        if let Some(f) = self.failed.get(&kind).cloned() {
            if !running {
                ui.label(RichText::new(f).color(ui::pal().danger));
            }
        }
        ui.add_space(ui::S3);
        ui::page_scroll(ui, &format!("svc_scroll_{}", kind.def().key), |ui| {
            self.service_body(ui, kind);
            ui.add_space(ui::S6);
        });
    }

    fn service_body(&mut self, ui: &mut egui::Ui, kind: ServiceKind) {
        let def = kind.def();
        let sv = self.settings.services[&kind].clone();
        let (mut p, mut sp) = self.port_edit.entry(kind).or_insert_with(|| (sv.port.to_string(), sv.ssl_port.to_string())).clone();
        let mut ssl_on = sv.ssl_enabled;
        let mut auto = sv.enabled;
        // Saving before leaving the page: the config file and edited ports.
        let save_req = std::mem::take(&mut self.save_request);
        if save_req {
            self.save_config_edit(kind);
        }
        let mut save = save_req && (p.trim() != sv.port.to_string() || (def.has_ssl && sp.trim() != sv.ssl_port.to_string()));
        let mut path_choice: Option<String> = None;
        ui::card(ui, |ui| {
            ui::section(ui, "Settings");
            ui.add_space(ui::S2);
            form_grid(ui, "svc_settings", |ui| {
                ui::form_label(ui, "Start with Start all");
                ui.horizontal(|ui| {
                    if ui::toggle(ui, auto).clicked() {
                        auto = !auto;
                        save = true;
                    }
                    ui.label(ui::muted(if auto { crate::i18n::trs("Starts with Start all") } else { crate::i18n::trs("Started by hand only") }));
                });
                ui.end_row();
                ui::form_label(
                    ui,
                    if kind == ServiceKind::Mailpit {
                        crate::i18n::trs("SMTP port")
                    } else if kind == ServiceKind::RustFs {
                        "S3 port"
                    } else {
                        "Port"
                    },
                );
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut p).margin(ui::FIELD_MARGIN).desired_width(80.0));
                    if kind == ServiceKind::Mailpit {
                        ui.label(ui::muted(crate::trf!("Web UI on {port}", port = services::MAILPIT_WEB_PORT)));
                    } else if kind == ServiceKind::RustFs {
                        ui.label(ui::muted(crate::trf!("Web console on {port}", port = services::RUSTFS_CONSOLE_PORT)));
                    }
                    if kind == ServiceKind::Php {
                        ui.label(ui::muted("The webservice sends PHP requests to this port"));
                    }
                });
                ui.end_row();
                if def.has_ssl {
                    ui::form_label(ui, "SSL");
                    ui.horizontal(|ui| {
                        if ui::toggle(ui, ssl_on).clicked() {
                            ssl_on = !ssl_on;
                            save = true;
                        }
                        ui.label(ui::muted("Default for projects whose SSL is \"Like the webservice\""));
                    });
                    ui.end_row();
                    ui::form_label(ui, "SSL port");
                    ui.add(egui::TextEdit::singleline(&mut sp).margin(ui::FIELD_MARGIN).desired_width(80.0));
                    ui.end_row();
                }
                if !crate::shims::commands(kind).is_empty() {
                    ui::form_label(ui, "Command line (PATH)");
                    ui.vertical(|ui| {
                        let installed = services::versions(&self.settings, kind);
                        let label = |v: &str| -> String {
                            match v {
                                "" => crate::i18n::tr("Off"),
                                crate::shims::ACTIVE => crate::i18n::tr("Active version"),
                                v if installed.iter().any(|x| x == v) => services::short_version(v),
                                v => format!("{} ({})", services::short_version(v), crate::i18n::tr("not installed")),
                            }
                        };
                        let mut choice = sv.path_version.clone();
                        egui::ComboBox::from_id_salt(("svc_path", kind)).selected_text(label(&choice)).width(260.0).show_ui(ui, |ui| {
                            ui.selectable_value(&mut choice, String::new(), label(""));
                            ui.selectable_value(&mut choice, crate::shims::ACTIVE.to_string(), label(crate::shims::ACTIVE));
                            for v in &installed {
                                ui.selectable_value(&mut choice, v.clone(), services::short_version(v));
                            }
                        });
                        if choice != sv.path_version {
                            path_choice = Some(choice);
                        }
                        let shims = crate::shims::shims_for(&self.settings, kind);
                        if sv.path_version.is_empty() {
                            let cmds = crate::shims::commands(kind).iter().take(3).copied().collect::<Vec<_>>().join(", ");
                            ui.label(ui::small_muted(format!("{} {cmds}", crate::i18n::tr("Puts these commands on your PATH:"))));
                        } else if shims.is_empty() {
                            ui.label(ui::small_muted("No command of this version to put on PATH."));
                        } else {
                            let names: Vec<&str> = shims.iter().map(|(c, _)| c.as_str()).collect();
                            ui.label(ui::small_muted(format!("{} \u{2192} {}", names.join(", "), crate::shims::dir(&self.settings).display())));
                        }
                    });
                    ui.end_row();
                }
                ui.label("");
                ui.horizontal(|ui| {
                    let dirty = p.trim() != sv.port.to_string() || (def.has_ssl && sp.trim() != sv.ssl_port.to_string());
                    if ui::button(ui, "Save ports", ui::Kind::Secondary, dirty).clicked() {
                        save = true;
                    }
                    if kind == ServiceKind::Mailpit && ui::secondary(ui, "Open web UI").clicked() {
                        services::open_url(&format!("http://localhost:{}", services::MAILPIT_WEB_PORT));
                    }
                    if kind == ServiceKind::RustFs && ui::secondary(ui, "Open web console").clicked() {
                        services::open_url(&format!("http://localhost:{}", services::RUSTFS_CONSOLE_PORT));
                    }
                });
                ui.end_row();
            });
        });
        self.port_edit.insert(kind, (p.clone(), sp.clone()));
        if let Some(v) = path_choice {
            self.settings.services.get_mut(&kind).unwrap().path_version = v;
            self.save_settings();
            self.sync_shims(true);
        }
        if save {
            let np = parse_port(&p);
            let nsp = if def.has_ssl { parse_port(&sp) } else { Ok(sv.ssl_port) };
            match (np, nsp) {
                (Ok(np), Ok(nsp)) => {
                    let changed_port = np != sv.port || nsp != sv.ssl_port;
                    let s = self.settings.services.get_mut(&kind).unwrap();
                    s.port = np;
                    s.ssl_port = nsp;
                    s.ssl_enabled = ssl_on;
                    s.enabled = auto;
                    self.save_settings();
                    if matches!(kind, ServiceKind::Nginx | ServiceKind::Php) {
                        self.apply_sites(false);
                    }
                    // Running: restart it on the new port now.
                    if changed_port {
                        if self.own_pid(kind).is_some() {
                            self.restart_service(kind);
                            if self.own_pid(kind).is_some() {
                                self.notify(crate::trf!("{name} restarted on port {port}.", name = services::display_name(&self.settings, kind), port = np));
                            }
                        } else if self.port_busy(kind) {
                            self.notify(crate::trf!(
                                "{name} saved. It's running in another program, so restart it there to use the new port.",
                                name = services::display_name(&self.settings, kind)
                            ));
                        }
                    }
                }
                (Err(e), _) | (_, Err(e)) => self.notify_error(e),
            }
        }

        if def.has_ssl {
            ui.add_space(ui::S4);
            self.certificates_card(ui);
        }

        if matches!(kind, ServiceKind::MySql | ServiceKind::PostgreSql | ServiceKind::MongoDb | ServiceKind::Redis) {
            ui.add_space(ui::S4);
            self.connection_card(ui, kind);
        }

        if kind == ServiceKind::Php {
            ui.add_space(ui::S4);
            self.xdebug_card(ui);
        }

        ui.add_space(ui::S6);
        let mut tab = self.svc_tab;
        ui::tab_bar(ui, &mut tab, &[(SvcTab::Versions, "Versions"), (SvcTab::Config, "Config file"), (SvcTab::Logs, "Logs")]);
        self.svc_tab = tab;
        match self.svc_tab {
            SvcTab::Versions => self.tab_versions(ui, kind),
            SvcTab::Config => self.tab_config(ui, kind),
            SvcTab::Logs => self.tab_logs(ui, kind),
        }
    }

    fn tab_versions(&mut self, ui: &mut egui::Ui, kind: ServiceKind) {
        let def = kind.def();
        let versions = services::versions(&self.settings, kind);
        let current = services::current_version(&self.settings, kind).unwrap_or_default();
        let base = self.settings.root.join("bin").join(def.key);
        let mut switch_to: Option<String> = None;
        let mut remove: Option<String> = None;
        let removing: Vec<bool> = versions.iter().map(|v| self.removing.contains(&(kind, v.clone()))).collect();
        // PHP: the projects using each extra version.
        let used_by = |v: &str| -> Vec<String> {
            if kind != ServiceKind::Php {
                return Vec::new();
            }
            self.sites.iter().filter(|s| services::site_php_extra(&self.settings, s).as_deref() == Some(v)).map(|s| s.name.clone()).collect()
        };
        ui.horizontal(|ui| {
            ui.label(ui::muted(crate::trf!("Installed in {folder}", folder = base.display())));
            if ui::secondary(ui, "Open folder").clicked() {
                services::open_target(&base.display().to_string());
            }
        });
        ui.add_space(ui::S2);
        ui::table(ui, &[ui::col("Version", 2.0), ui::col("Folder", 3.0), ui::col("Status", 2.0), ui::col("", 3.4)], versions.len(), ui::ROW_H, |ui, r, c| {
            let v = &versions[r];
            let in_use = *v == current;
            match c {
                0 => {
                    ui.add(egui::Label::new(RichText::new(services::short_version(v)).family(ui::semibold())).truncate());
                }
                1 => {
                    ui.add(egui::Label::new(ui::muted(v)).truncate());
                }
                2 => {
                    let projects = used_by(v);
                    if removing[r] {
                        ui::busy_label(ui, "Removing");
                    } else if in_use {
                        ui.label(RichText::new(crate::i18n::tr("In use")).color(ui::pal().ok));
                    } else if !projects.is_empty() {
                        let port = self.settings.php_ports.get(v).map(|p| format!(" \u{b7} {p}")).unwrap_or_default();
                        let color = if self.php_extra.contains_key(v) { ui::pal().ok } else { ui::pal().text_muted };
                        ui.add(egui::Label::new(RichText::new(format!("{}{port}", crate::i18n::tr("Projects"))).color(color)).truncate())
                            .on_hover_text(projects.join(", "));
                    } else {
                        ui.label(ui::muted("Installed"));
                    }
                }
                _ => {
                    if removing[r] {
                        return;
                    }
                    if !in_use && ui::secondary(ui, "Use this version").clicked() {
                        switch_to = Some(v.clone());
                    }
                    if ui::button(ui, "Remove", ui::Kind::Danger, true)
                        .on_hover_text(crate::i18n::tr("Delete this version's folder. Your databases and other data are kept."))
                        .clicked()
                    {
                        remove = Some(v.clone());
                    }
                }
            }
        });
        if let Some(v) = remove {
            self.confirm_remove = Some((kind, v));
        }
        if let Some(v) = switch_to {
            self.settings.services.get_mut(&kind).unwrap().version = v.clone();
            self.save_settings();
            self.config = None;
            if kind == ServiceKind::Php {
                // Projects set to the new active version now use the PHP service itself.
                self.apply_sites(false);
            }
            self.sync_shims(false);
            if self.own_pid(kind).is_some() {
                self.restart_service(kind);
                self.notify(crate::trf!("{name} switched to {version} and restarted.", name = def.name, version = v));
            } else {
                self.notify(crate::trf!("{name} will use {version} next time it starts.", name = def.name, version = v));
            }
        }
        self.versions_install_list(ui, kind);
    }

    fn tab_config(&mut self, ui: &mut egui::Ui, kind: ServiceKind) {
        if self.config.as_ref().is_none_or(|c| c.kind != kind) {
            let path = services::config_path(&self.settings, kind);
            let text = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
            self.config = Some(ConfigEditor { kind, path, saved: text.clone(), text, message: None });
        }
        let readonly = kind == ServiceKind::Nginx;
        let mut save = false;
        let mut reload = false;
        let mut tune = false;
        let Some(cfg) = &mut self.config else { return };
        let Some(path) = cfg.path.clone() else {
            ui.label(ui::muted("This service has no configuration file."));
            return;
        };
        let shown = path.display().to_string();
        ui::toolbar(
            ui,
            "config",
            |ui| {
                ui.label(ui::muted(&shown)).on_hover_text(&shown);
            },
            |ui| {
                if !readonly {
                    let dirty = cfg.text != cfg.saved;
                    if matches!(kind, ServiceKind::Php | ServiceKind::MySql)
                        && ui::button(ui, "Apply recommended settings", ui::Kind::Secondary, !dirty).clicked()
                    {
                        tune = true;
                    }
                    if ui::button(ui, "Save", ui::Kind::Primary, dirty).clicked() {
                        save = true;
                    }
                }
                if ui::secondary(ui, "Reload from disk").clicked() {
                    reload = true;
                }
                if ui::secondary(ui, "Open in editor").clicked() {
                    services::edit_file(&path);
                }
            },
        );
        if readonly {
            ui.label(ui::muted("Localwi writes this file from your projects, so edit the projects instead."));
        }
        if let Some(m) = &cfg.message {
            ui.label(RichText::new(m).color(ui::pal().ok));
        }
        ui::code_box(ui, "svc_config", &mut cfg.text, 18, 420.0, !readonly);
        if save {
            self.save_config_edit(kind);
        }
        let Some(cfg) = &mut self.config else { return };
        if tune {
            match services::apply_tuning(&self.settings, kind, &path, &cfg.saved) {
                Ok(()) => {
                    cfg.text = std::fs::read_to_string(&path).unwrap_or_default();
                    cfg.saved.clone_from(&cfg.text);
                    cfg.message = Some(crate::i18n::trs("Previous configuration backed up. Restart the service to apply.").into());
                }
                Err(e) => cfg.message = Some(e),
            }
        }
        if reload {
            cfg.text = std::fs::read_to_string(&path).unwrap_or_default();
            cfg.saved = cfg.text.clone();
            cfg.message = None;
        }
    }

    fn tab_logs(&mut self, ui: &mut egui::Ui, kind: ServiceKind) {
        let files = services::log_files(&self.settings, kind);
        if !self.log_view.as_ref().is_some_and(|l| files.contains(&l.path)) {
            if let Some(first) = files.first() {
                self.log_view = Some(LogView { path: first.clone(), text: read_log(first) });
            }
        }
        let Some(lv) = &mut self.log_view else { return };
        let mut pick: Option<PathBuf> = None;
        let current = lv.path.clone();
        ui::toolbar(
            ui,
            "logs",
            |ui| {
                egui::ComboBox::from_id_salt("logfile").selected_text(file_name(&current)).width(ui::fit(ui, 220.0)).show_ui(ui, |ui| {
                    for f in &files {
                        if ui.selectable_label(*f == current, file_name(f)).clicked() {
                            pick = Some(f.clone());
                        }
                    }
                });
            },
            |ui| {
                if ui::secondary(ui, "Clear").clicked() {
                    let _ = std::fs::write(&lv.path, "");
                    lv.text = read_log(&lv.path);
                }
                if ui::secondary(ui, "Open in editor").clicked() {
                    services::edit_file(&lv.path);
                }
                if ui::secondary(ui, "Copy").clicked() {
                    ui.ctx().copy_text(lv.text.clone());
                }
                if ui::secondary(ui, "Refresh").clicked() {
                    lv.text = read_log(&lv.path);
                }
            },
        );
        if let Some(p) = pick {
            lv.text = read_log(&p);
            lv.path = p;
        }
        // Nearly the window's height, so the tab shows a full page of log.
        let h = (ui.ctx().screen_rect().height() - 180.0).max(420.0);
        log_box(ui, "svc_log", &lv.text, Some(h));
    }

    // ================================================================= projects

    pub(crate) fn open_project_log(&mut self, idx: usize) {
        let Some(s) = self.sites.get(idx).cloned() else { return };
        let files = sites::log_files(&s);
        match files.first() {
            Some(p) => self.project_log = Some((s.name.clone(), LogView { text: read_log(p), path: p.clone() })),
            None => self.notify(crate::trf!("\"{name}\" hasn't written any logs yet. Start it or wait for a scheduled task.", name = s.name)),
        }
    }

    pub(crate) fn project_log_window(&mut self, ctx: &egui::Context) {
        let mut open = self.project_log.is_some();
        let site = self.project_log.as_ref().and_then(|(n, _)| self.sites.iter().find(|s| &s.name == n)).cloned();
        let files = site.as_ref().map(sites::log_files).unwrap_or_default();
        let access = site.as_ref().map(sites::access_log);
        // Screenshots are of the main window, so the log stays inside it.
        let inside = self.screenshot.is_some();
        let icon = self.window_icon.clone();
        if let Some((name, lv)) = &mut self.project_log {
            let is_access = access.as_ref() == Some(&lv.path);
            let mut pick = None;
            let mut follow = self.log_follow;
            let mut pinned = self.log_pinned;
            let mut filter = std::mem::take(&mut self.log_filter);
            if inside {
                pick = project_log_inside(ctx, name, &mut open, lv, &files, is_access, &mut follow, &mut filter);
            } else {
                // A separate window, to sit beside the browser or editor; pinned, it stays on top.
                let level = if pinned { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
                let builder = egui::ViewportBuilder::default()
                    .with_title(format!("{} · {}", crate::trf!("Logs: {name}", name), crate::APP_NAME))
                    .with_icon(icon)
                    .with_inner_size([900.0, 560.0])
                    .with_min_inner_size([420.0, 240.0])
                    .with_window_level(level);
                ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("project_log"), builder, |ctx, class| {
                    // No second window on this system: show it inside the main one.
                    if class == egui::ViewportClass::Embedded {
                        pick = project_log_inside(ctx, name, &mut open, lv, &files, is_access, &mut follow, &mut filter);
                        return;
                    }
                    egui::CentralPanel::default().show(ctx, |ui| {
                        pick = project_log_body(ui, lv, &files, is_access, &mut follow, &mut filter, Some(&mut pinned));
                    });
                    if ctx.input(|i| i.viewport().close_requested()) {
                        open = false;
                    }
                });
            }
            self.log_follow = follow;
            self.log_pinned = pinned;
            self.log_filter = filter;
            if let Some(p) = pick {
                lv.text = read_log(&p);
                lv.path = p;
            }
            // Follow: reload while open, staying at the end.
            if follow {
                lv.text = read_log(&lv.path);
                ctx.request_repaint_after(std::time::Duration::from_secs(2));
            }
        }
        if !open {
            self.project_log = None;
        }
    }

    // ================================================================= the install's Procfile

    /// Preferences > General > Backup import: what the zip brings and the conflict and content
    /// choices; Import runs it.
    pub(crate) fn import_window(&mut self, ctx: &egui::Context) {
        let mut open = self.import.is_some();
        let mut run = false;
        let mut cancel = false;
        if let Some(state) = &mut self.import {
            egui::Window::new(crate::i18n::tr("Import configuration"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| match crate::backup::plan(&state.staged, &self.sites, state.conflicts, state.with_prefs, state.with_files) {
                    Err(e) => {
                        ui.label(RichText::new(e).color(ui::pal().danger));
                    }
                    Ok(plan) => {
                        ui.label(crate::trf!("Projects: {list}", list = plan.summary()));
                        if !plan.skipped.is_empty() {
                            ui.label(ui::small_muted(crate::trf!("Kept as they are: {list}", list = plan.skipped.join(", "))));
                        }
                        if !plan.invalid.is_empty() {
                            ui.label(ui::small_muted(crate::trf!("Not usable: {list}", list = plan.invalid.join(", "))));
                        }
                        if !plan.missing_folders.is_empty() {
                            ui.add_space(ui::S1);
                            ui.label(RichText::new(crate::i18n::tr("Folders not on this computer (the projects come in anyway):")).color(ui::pal().warn));
                            for m in &plan.missing_folders {
                                ui.label(ui::small_muted(m));
                            }
                        }
                        ui.add_space(ui::S2);
                        if !plan.skipped.is_empty() || !plan.replaced.is_empty() {
                            ui.horizontal(|ui| {
                                ui.label(ui::muted("Conflicts:"));
                                ui.radio_value(&mut state.conflicts, crate::backup::Conflicts::Skip, crate::i18n::tr("Keep the existing ones"));
                                ui.radio_value(&mut state.conflicts, crate::backup::Conflicts::Replace, crate::i18n::tr("Replace with the imported ones"));
                            });
                        }
                        if state.staged.ini.is_some() {
                            ui.checkbox(&mut state.with_prefs, crate::i18n::tr("Import the preferences (ports, services shown, language)"));
                        }
                        if state.staged.procfile.is_some() || state.staged.cronical.is_some() {
                            ui.checkbox(&mut state.with_files, crate::i18n::tr("Import the install's Procfile and cron table"));
                        }
                        ui.add_space(ui::S3);
                        ui.horizontal(|ui| {
                            if ui::primary(ui, "Import").clicked() {
                                run = true;
                            }
                            if ui::secondary(ui, "Cancel").clicked() {
                                cancel = true;
                            }
                        });
                    }
                });
        }
        if cancel || !open {
            self.import = None;
            return;
        }
        if run {
            if let Some(state) = self.import.take() {
                self.import_backup(state);
            }
        }
    }

    pub(crate) fn page_procfile(&mut self, ui: &mut egui::Ui) {
        let file = crate::procfile::localwi_procfile(&self.settings.root);
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let raw = crate::procfile::raw_entries(&text);
        let mut add = false;
        page_header(ui, "Procfile", Some("Programs for the whole install (usr\\Procfile). Those marked \"Start all\" start with the services."), |ui| {
            if ui::primary(ui, "Add program").clicked() {
                add = true;
            }
            if ui::secondary(ui, "Open Procfile").clicked() {
                services::edit_file(&file);
            }
            if ui::secondary(ui, "Reload").clicked() {
                self.reload_localwi_procfile();
            }
        });
        if add {
            self.procfile_form = Some(crate::LineForm { autorun: true, ..Default::default() });
        }
        ui.label(ui::small_muted(file.display().to_string()));
        ui.add_space(ui::S3);

        let mut write: Option<(Option<usize>, Option<String>)> = None;
        let save_req = std::mem::take(&mut self.save_request);
        if let Some(f) = self.procfile_form.as_mut() {
            if f.initial.is_none() {
                f.initial = Some(line_key(f));
            }
            let mut close = false;
            ui::card(ui, |ui| {
                ui::section(ui, if f.line.is_some() { crate::i18n::trs("Change program") } else { crate::i18n::trs("New program") });
                ui.add_space(ui::S2);
                form_grid(ui, "procfile_form", |ui| {
                    ui::form_label(ui, "Name");
                    ui.add(egui::TextEdit::singleline(&mut f.a).margin(ui::FIELD_MARGIN).desired_width(ui::fit(ui, 260.0)).hint_text(crate::i18n::tr("Queue")));
                    ui.end_row();
                    ui::form_label(ui, "Command");
                    ui.vertical(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut f.b)
                                .margin(ui::FIELD_MARGIN)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(ui::fit(ui, 520.0))
                                .hint_text("php artisan queue:work pwd=www/shop"),
                        );
                        ui.label(ui::small_muted(
                            "Optional words: pwd=FOLDER (where it runs), env_file=FILE, NAME=value (variables). Relative paths start at the install folder.",
                        ));
                    });
                    ui.end_row();
                    ui::form_label(ui, "Start with Start all");
                    ui.horizontal(|ui| {
                        if ui::toggle(ui, f.autorun).clicked() {
                            f.autorun = !f.autorun;
                        }
                        ui.label(ui::muted(if f.autorun { crate::i18n::trs("Starts with the services") } else { crate::i18n::trs("Started by hand only") }));
                    });
                    ui.end_row();
                    ui.label("");
                    ui.horizontal(|ui| {
                        if ui::primary(ui, "Save").clicked() || save_req {
                            match crate::procfile::format_line(&f.a, f.autorun, &f.b) {
                                Ok(line) => write = Some((f.line, Some(line))),
                                Err(e) => f.error = Some(e),
                            }
                        }
                        if ui::secondary(ui, "Cancel").clicked() {
                            close = true;
                        }
                    });
                    ui.end_row();
                });
                if let Some(e) = &f.error {
                    ui.label(RichText::new(e.as_str()).color(ui::pal().danger));
                }
            });
            ui.add_space(ui::S4);
            if close {
                self.procfile_form = None;
            }
        }

        let (procs, bad) = self.localwi_procs.clone();
        for b in &bad {
            ui.label(RichText::new(b).color(ui::pal().danger));
        }
        let pids: Vec<Option<u32>> = procs.iter().map(|p| self.proc_alive(&App::localwi_key(&p.name))).collect();
        let mut toggle: Option<usize> = None;
        let mut log: Option<usize> = None;
        let mut edit: Option<usize> = None;
        let mut remove: Option<usize> = None;
        if procs.is_empty() {
            ui::card(ui, |ui| {
                ui.label(ui::muted("No programs yet. \"Add program\" takes a name and a command, like  php artisan queue:work pwd=www/shop"));
            });
        } else {
            ui::page_scroll(ui, "procfile", |ui| {
                ui::table(
                    ui,
                    &[
                        ui::col("Running", 1.0).min_w(ui::SWITCH_COL_W),
                        ui::col("Program", 2.0),
                        ui::col("Command", 5.0),
                        ui::col("Starts with", 1.4),
                        ui::col("", 2.0),
                    ],
                    procs.len(),
                    56.0,
                    |ui, r, c| {
                        let p = &procs[r];
                        match c {
                            0 => {
                                if ui::toggle(ui, pids[r].is_some()).clicked() {
                                    toggle = Some(r);
                                }
                            }
                            1 => {
                                ui::stacked(ui, |ui| {
                                    ui.label(RichText::new(&p.name).family(ui::semibold()));
                                    ui.label(ui::small_muted(pids[r].map(|id| format!("PID {id}")).unwrap_or_else(|| crate::i18n::tr("Stopped"))));
                                });
                            }
                            2 => {
                                ui::stacked(ui, |ui| {
                                    ui.add(egui::Label::new(RichText::new(&p.command).monospace()).truncate());
                                    let mut sub = Vec::new();
                                    if let Some(c) = &p.cwd {
                                        sub.push(crate::trf!("in {folder}", folder = c.display()));
                                    }
                                    if !p.env.is_empty() {
                                        sub.push(crate::trf!("{n} variables", n = p.env.len()));
                                    }
                                    let vars: Vec<String> = p.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
                                    let r = ui.add(egui::Label::new(ui::small_muted(sub.join(" · "))).truncate());
                                    if !vars.is_empty() {
                                        r.on_hover_text(vars.join("\n"));
                                    }
                                });
                            }
                            3 => {
                                ui.label(if p.autorun { RichText::new(crate::i18n::tr("Start all")) } else { ui::muted("By hand") });
                            }
                            _ => {
                                // Right-aligned: added right to left.
                                if ui::danger(ui, "Remove").clicked() {
                                    remove = Some(r);
                                }
                                if ui::secondary(ui, "Edit").clicked() {
                                    edit = Some(r);
                                }
                                if ui::secondary(ui, "Log").clicked() {
                                    log = Some(r);
                                }
                            }
                        }
                    },
                );
            });
        }
        if let Some(r) = toggle {
            let p = procs[r].clone();
            if pids[r].is_some() {
                self.stop_localwi_proc(&p.name)
            } else {
                self.start_localwi_proc(&p)
            }
        }
        if let Some(r) = log {
            let p = &procs[r];
            let safe: String = p.name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            let path = crate::settings::app_data_dir().join("logs").join(format!("procfile-{safe}.log"));
            self.project_log = Some((format!("Procfile · {}", p.name), LogView { text: read_log(&path), path }));
        }
        // Find the program again by name in the current file.
        let raw_of = |r: usize| raw.iter().find(|x| x.name == procs[r].name).cloned();
        if let Some(x) = edit.and_then(raw_of) {
            self.procfile_form = Some(crate::LineForm { line: Some(x.line), a: x.name, b: x.rest, autorun: x.autorun, error: None, initial: None });
        }
        if let Some(r) = remove {
            if let Some(x) = raw_of(r) {
                self.stop_localwi_proc(&x.name);
                write = Some((Some(x.line), None));
            }
        }
        if let Some((line, new)) = write {
            let changed = crate::procfile::set_line(&text, line, new.as_deref());
            let res = file.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| std::fs::write(&file, changed));
            match res {
                Ok(()) => {
                    self.procfile_form = None;
                    self.reload_localwi_procfile();
                    self.notify(if new.is_some() { crate::i18n::trs("Procfile saved.") } else { crate::i18n::trs("Program removed from the Procfile.") });
                }
                Err(e) => self.notify_error(crate::trf!("Couldn't save the Procfile: {e}", e)),
            }
        }
    }

    // ================================================================= scheduled tasks

    pub(crate) fn page_cron(&mut self, ui: &mut egui::Ui) {
        let dat = crate::cron::cronical_file(&self.settings.root);
        let text = std::fs::read_to_string(&dat).unwrap_or_default();
        let raw = crate::cron::raw_cronical_entries(&text);
        let mut add = false;
        let mut reload = false;
        page_header(
            ui,
            "Scheduled tasks",
            Some("Cron tasks of every project and of the install (cronical.dat). They run while Localwi is open, even in the tray."),
            |ui| {
                if ui::primary(ui, "Add task").clicked() {
                    add = true;
                }
                if ui::secondary(ui, "Open cronical.dat").clicked() {
                    services::edit_file(&dat);
                }
                if ui::secondary(ui, "Reload").clicked() {
                    reload = true;
                }
            },
        );
        if reload {
            self.rebuild_cron();
        }
        if add {
            self.cron_form = Some(crate::LineForm { a: "* * * * *".into(), ..Default::default() });
        }
        let mut localwi = self.settings.localwi_cron;
        ui.horizontal(|ui| {
            if ui::toggle(ui, localwi).clicked() {
                localwi = !localwi;
            }
            ui.label(crate::i18n::tr("Run the install's own tasks (cronical.dat)"));
            ui.label(ui::small_muted(dat.display().to_string()));
        });
        if localwi != self.settings.localwi_cron {
            self.settings.localwi_cron = localwi;
            self.save_settings();
            self.rebuild_cron();
        }
        let (jobs, status, cronical_on) = self.cron_jobs();
        if cronical_on && localwi {
            ui.label(RichText::new(crate::i18n::tr("Cronical is running already, so Localwi leaves cronical.dat's tasks to it.")).color(ui::pal().text_muted));
        }
        ui.add_space(ui::S3);

        let mut write: Option<(Option<usize>, Option<String>)> = None;
        let save_req = std::mem::take(&mut self.save_request);
        if let Some(f) = self.cron_form.as_mut() {
            if f.initial.is_none() {
                f.initial = Some(line_key(f));
            }
            let mut close = false;
            ui::card(ui, |ui| {
                ui::section(ui, if f.line.is_some() { crate::i18n::trs("Change task") } else { crate::i18n::trs("New task") });
                ui.add_space(ui::S2);
                form_grid(ui, "cron_form", |ui| {
                    ui::form_label(ui, "When");
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut f.a).margin(ui::FIELD_MARGIN).font(egui::TextStyle::Monospace).desired_width(150.0));
                            egui::ComboBox::from_id_salt("cron_form_preset").selected_text(crate::i18n::tr("Presets")).width(150.0).show_ui(ui, |ui| {
                                for (label, expr) in crate::cron::PRESETS {
                                    if ui.selectable_label(false, crate::i18n::tr(label)).clicked() {
                                        f.a = expr.to_string();
                                    }
                                }
                            });
                        });
                        let ok = crate::cron::parse(&f.a).is_ok();
                        let hint = if ok {
                            crate::trf!("{when} · next: {next}", when = crate::cron::describe(&f.a), next = crate::cron::next_run_text(&f.a))
                        } else {
                            crate::cron::describe(&f.a)
                        };
                        ui.label(RichText::new(hint).size(ui::T_SMALL).color(if ok { ui::pal().text_muted } else { ui::pal().danger }));
                    });
                    ui.end_row();
                    ui::form_label(ui, "Command");
                    ui.vertical(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut f.b)
                                .margin(ui::FIELD_MARGIN)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(ui::fit(ui, 520.0))
                                .hint_text("php C:\\www\\shop\\artisan schedule:run"),
                        );
                        ui.label(ui::small_muted("Runs in the install folder. A project's own tasks are added on the project's page."));
                    });
                    ui.end_row();
                    ui.label("");
                    ui.horizontal(|ui| {
                        if ui::primary(ui, "Save").clicked() || save_req {
                            match crate::cron::format_cronical_line(&f.a, &f.b) {
                                Ok(line) => write = Some((f.line, Some(line))),
                                Err(e) => f.error = Some(e),
                            }
                        }
                        if ui::secondary(ui, "Cancel").clicked() {
                            close = true;
                        }
                    });
                    ui.end_row();
                });
                if let Some(e) = &f.error {
                    ui.label(RichText::new(e.as_str()).color(ui::pal().danger));
                }
            });
            ui.add_space(ui::S4);
            if close {
                self.cron_form = None;
            }
        }

        // Project tasks as the scheduler has them; the install's from cronical.dat, so they can be
        // edited while off.
        struct Row {
            owner: String,
            schedule: String,
            command: String,
            status: crate::cron::JobStatus,
            /// None for a project's task.
            line: Option<usize>,
        }
        let mut rows: Vec<Row> = jobs
            .iter()
            .filter(|j| j.id.starts_with("project:"))
            .map(|j| Row {
                owner: j.owner.clone(),
                schedule: j.schedule.clone(),
                command: j.command.clone(),
                status: status.get(&j.id).cloned().unwrap_or_default(),
                line: None,
            })
            .collect();
        for (i, (line, schedule, command)) in raw.iter().enumerate() {
            rows.push(Row {
                owner: "cronical.dat".into(),
                schedule: schedule.clone(),
                command: command.clone(),
                status: status.get(&format!("localwi:{i}")).cloned().unwrap_or_default(),
                line: Some(*line),
            });
        }
        if rows.is_empty() {
            ui::card(ui, |ui| {
                ui.label(ui::muted(
                    "No scheduled tasks. Add them on a project's page (e.g. Laravel's * * * * *  php artisan schedule:run), or use \"Add task\" for the install.",
                ));
            });
        }
        let mut edit: Option<usize> = None;
        let mut remove: Option<usize> = None;
        let mut open_project: Option<String> = None;
        if !rows.is_empty() {
            ui::page_scroll(ui, "cron", |ui| {
                ui::table(
                    ui,
                    &[
                        ui::col("From", 1.4),
                        ui::col("When", 2.0),
                        ui::col("Command", 3.4),
                        ui::col("Next run", 1.6),
                        ui::col("Last run", 1.8),
                        ui::col("", 1.6),
                    ],
                    rows.len(),
                    56.0,
                    |ui, r, c| {
                        let j = &rows[r];
                        match c {
                            0 => {
                                ui::stacked(ui, |ui| {
                                    ui.label(RichText::new(&j.owner).family(ui::semibold()));
                                    if j.line.is_some() && !localwi {
                                        ui.label(ui::small_muted("Turned off"));
                                    }
                                });
                            }
                            1 => {
                                ui::stacked(ui, |ui| {
                                    ui.label(crate::cron::describe(&j.schedule));
                                    ui.label(RichText::new(&j.schedule).monospace().size(11.5).color(ui::pal().text_muted));
                                });
                            }
                            2 => {
                                ui.add(egui::Label::new(RichText::new(&j.command).monospace()).truncate());
                            }
                            3 => {
                                ui.label(crate::cron::next_run_text(&j.schedule));
                            }
                            4 => {
                                ui::stacked(ui, |ui| {
                                    ui.label(j.status.last_run.clone().unwrap_or_else(|| crate::i18n::tr("Not yet")));
                                    if let Some(res) = &j.status.last_result {
                                        let color = if res == "OK" || res == "Running" { ui::pal().ok } else { ui::pal().danger };
                                        ui.label(RichText::new(res).size(ui::T_SMALL).color(color));
                                    }
                                });
                            }
                            _ => {
                                // Right-aligned: added right to left.
                                if j.line.is_some() {
                                    if ui::danger(ui, "Remove").clicked() {
                                        remove = Some(r);
                                    }
                                    if ui::secondary(ui, "Edit").clicked() {
                                        edit = Some(r);
                                    }
                                } else if ui::secondary(ui, "Edit project").clicked() {
                                    open_project = Some(j.owner.clone());
                                }
                            }
                        }
                    },
                );
            });
        }
        if let Some(name) = open_project {
            if let Some(i) = self.sites.iter().position(|s| s.name == name) {
                self.open_editor(Some(i), None);
            }
        }
        if let Some(r) = edit {
            let j = &rows[r];
            self.cron_form = Some(crate::LineForm { line: j.line, a: j.schedule.clone(), b: j.command.clone(), autorun: false, error: None, initial: None });
        }
        if let Some(r) = remove {
            write = Some((rows[r].line, None));
        }
        if let Some((line, new)) = write {
            let changed = crate::procfile::set_line(&text, line, new.as_deref());
            let res = dat.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| std::fs::write(&dat, changed));
            match res {
                Ok(()) => {
                    self.cron_form = None;
                    // A task added while the install's tasks are off would never run.
                    if line.is_none() && !self.settings.localwi_cron {
                        self.settings.localwi_cron = true;
                        self.save_settings();
                        self.notify("Task added. The install's own tasks (cronical.dat) are now turned on.");
                    } else {
                        self.notify(if new.is_some() { crate::i18n::trs("Task saved.") } else { crate::i18n::trs("Task removed.") });
                    }
                    self.rebuild_cron();
                }
                Err(e) => self.notify_error(crate::trf!("Couldn't save cronical.dat: {e}", e)),
            }
        }
    }

    pub(crate) fn kill_confirm(&mut self, ctx: &egui::Context) {
        let Some(target) = self.confirm_kill else { return };
        let what = match target {
            crate::KillTarget::Service(k) => services::display_name(&self.settings, k),
            crate::KillTarget::Project(i) => self.sites.get(i).map(|s| s.name.clone()).unwrap_or_default(),
        };
        let mut yes = false;
        let mut no = false;
        egui::Modal::new(egui::Id::new("confirm_kill")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui::section(ui, &crate::trf!("Kill {what}?", what));
            ui.add_space(ui::S2);
            ui.label(ui::muted("This ends these processes at once, without letting them save or close cleanly:"));
            ui.add_space(ui::S2);
            if self.kill_plan.is_empty() {
                ui.label(ui::small_muted("No process found. Localwi will still forget anything it started."));
            }
            for (pid, name) in &self.kill_plan {
                ui.label(RichText::new(format!("{}  ·  PID {pid}", if name.is_empty() { crate::i18n::trs("unknown") } else { name })).monospace());
            }
            ui.add_space(ui::S4);
            ui.horizontal(|ui| {
                if ui::danger(ui, "Kill").clicked() {
                    yes = true;
                }
                if ui::secondary(ui, "Cancel").clicked() {
                    no = true;
                }
            });
        });
        if yes {
            self.kill(target);
        }
        if yes || no {
            self.confirm_kill = None;
            self.kill_plan.clear();
        }
    }

    /// "Remove this version?" / "Remove this tool?": what is deleted, kept and stopped first.
    pub(crate) fn remove_confirm(&mut self, ctx: &egui::Context) {
        if let Some(t) = self.confirm_remove_tool {
            let dir = crate::tools::dir(&self.settings.root, t);
            let mut yes = false;
            let mut no = false;
            egui::Modal::new(egui::Id::new("confirm_remove_tool")).show(ctx, |ui| {
                ui.set_width(440.0);
                ui::section(ui, &crate::trf!("Remove {name}?", name = t.name()));
                ui.add_space(ui::S2);
                ui.label(ui::muted(crate::trf!("This deletes the folder {folder}. You can install it again here.", folder = dir.display())));
                ui.add_space(ui::S4);
                ui.horizontal(|ui| {
                    if ui::danger(ui, "Remove").clicked() {
                        yes = true;
                    }
                    if ui::secondary(ui, "Cancel").clicked() {
                        no = true;
                    }
                });
            });
            if yes {
                self.remove_tool(t);
            }
            if yes || no {
                self.confirm_remove_tool = None;
            }
        }
        let Some((kind, folder)) = self.confirm_remove.clone() else { return };
        let name = services::display_name(&self.settings, kind);
        let dir = self.settings.root.join("bin").join(kind.def().key).join(&folder);
        let running = self.runs_from(kind, &folder);
        let all = services::versions(&self.settings, kind);
        let in_use = services::current_version(&self.settings, kind).as_deref() == Some(folder.as_str());
        let next = all.iter().rev().find(|v| **v != folder).cloned();
        let projects: Vec<String> = if kind == ServiceKind::Php && !in_use {
            self.sites.iter().filter(|s| s.kind.uses_php() && s.php_version.trim() == folder).map(|s| s.name.clone()).collect()
        } else {
            Vec::new()
        };
        let holds_data = matches!(kind, ServiceKind::MySql | ServiceKind::PostgreSql | ServiceKind::MongoDb | ServiceKind::Redis | ServiceKind::RustFs);
        let mut yes = false;
        let mut no = false;
        egui::Modal::new(egui::Id::new("confirm_remove")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui::section(ui, &crate::trf!("Remove {folder}?", folder));
            ui.add_space(ui::S2);
            ui.label(ui::muted(crate::trf!("This deletes the folder {folder}.", folder = dir.display())));
            if holds_data {
                ui.add_space(ui::S2);
                ui.label(crate::trf!(
                    "Your data in {data} is not deleted: it is there when you install {name} again.",
                    data = self.settings.data_dir.display(),
                    name
                ));
            }
            if running {
                ui.add_space(ui::S2);
                ui.label(RichText::new(crate::trf!("{name} is running from it: it is stopped first and stays stopped.", name)).color(ui::pal().warn));
            }
            if in_use {
                ui.add_space(ui::S2);
                match &next {
                    Some(v) => ui.label(ui::muted(crate::trf!("{name} will then use {version}.", name, version = v))),
                    None => ui.label(ui::muted(crate::trf!("It is the only version installed: {name} can't start until you install one.", name))),
                };
            }
            if !projects.is_empty() {
                ui.add_space(ui::S2);
                ui.label(ui::muted(crate::trf!("Projects set to it will use the active PHP version: {projects}", projects = projects.join(", "))));
            }
            ui.add_space(ui::S4);
            ui.horizontal(|ui| {
                if ui::danger(ui, "Remove").clicked() {
                    yes = true;
                }
                if ui::secondary(ui, "Cancel").clicked() {
                    no = true;
                }
            });
        });
        if yes {
            self.remove_version(kind, folder);
        }
        if yes || no {
            self.confirm_remove = None;
        }
    }

    // ================================================================= unsaved changes

    /// The open page has edits that aren't saved.
    pub(crate) fn unsaved(&self) -> bool {
        match self.page {
            Page::Preferences => self.prefs.as_ref().is_some_and(|p| p.to_ini_text() != self.settings.to_ini_text()),
            Page::SiteEdit => self.editor.as_ref().is_some_and(|e| e.initial.as_ref().is_some_and(|i| *i != editor_key(e))),
            Page::Hosts => matches!(&self.hosts_edit, Some(Ok((t, s))) if t != s),
            Page::Service(k) => {
                let ports = match (self.port_edit.get(&k), self.settings.services.get(&k)) {
                    (Some((p, sp)), Some(sv)) => p.trim() != sv.port.to_string() || (k.def().has_ssl && sp.trim() != sv.ssl_port.to_string()),
                    _ => false,
                };
                ports || self.config.as_ref().is_some_and(|c| c.kind == k && c.path.is_some() && c.text != c.saved)
            }
            Page::Procfile => self.procfile_form.as_ref().is_some_and(line_edited),
            Page::Cron => self.cron_form.as_ref().is_some_and(line_edited),
            _ => false,
        }
    }

    /// Drop the open page's edits.
    fn discard_edits(&mut self) {
        match self.page {
            Page::Preferences => {
                self.prefs = Some(self.settings.clone());
                self.prefs_error = None;
            }
            Page::SiteEdit => {
                if let Some(e) = self.editor.as_mut() {
                    e.initial = Some(editor_key(e));
                }
            }
            Page::Hosts => self.hosts_edit = None,
            Page::Service(k) => {
                self.port_edit.remove(&k);
                if self.config.as_ref().is_some_and(|c| c.kind == k) {
                    self.config = None;
                }
            }
            Page::Procfile => self.procfile_form = None,
            Page::Cron => self.cron_form = None,
            _ => {}
        }
    }

    /// Run `then` (a page change); with unsaved edits, first ask whether to save or discard them.
    pub(crate) fn leave(&mut self, then: impl FnOnce(&mut App) + 'static) {
        if self.leave_to.is_some() {
            return;
        }
        if self.unsaved() {
            self.leave_to = Some(Box::new(then));
        } else {
            then(self);
        }
    }

    /// Write the edited config file of `kind`'s service.
    fn save_config_edit(&mut self, kind: ServiceKind) {
        let Some(cfg) = self.config.as_mut().filter(|c| c.kind == kind && c.text != c.saved) else { return };
        let Some(path) = cfg.path.clone() else { return };
        match std::fs::write(&path, &cfg.text) {
            Ok(()) => {
                cfg.saved = cfg.text.clone();
                cfg.message = Some(crate::i18n::trs("Saved. Restart the service to use it.").into());
            }
            Err(e) => {
                let msg = crate::trf!("Couldn't save: {e}", e);
                cfg.message = Some(msg.clone());
                self.notify_error(msg);
            }
        }
    }

    pub(crate) fn leave_confirm(&mut self, ctx: &egui::Context) {
        if self.leave_to.is_none() {
            return;
        }
        if self.leave_saving {
            // The page saved in this frame. Still edited: it couldn't, and shows why.
            self.leave_saving = false;
            self.save_request = false;
            let writing_hosts = self.page == Page::Hosts && matches!(self.hosts_job.lock().map(|g| g.clone()), Ok(Some(None)));
            if writing_hosts {
                // The system asks for permission; the page rereads the file once it's written.
                self.hosts_edit = None;
            }
            let then = self.leave_to.take();
            if !self.unsaved() {
                if let Some(f) = then {
                    f(self);
                }
            }
            return;
        }
        let (mut save, mut discard, mut cancel) = (false, false, false);
        egui::Modal::new(egui::Id::new("confirm_leave")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui::section(ui, "Save your changes?");
            ui.add_space(ui::S2);
            ui.label(ui::muted("This page has changes that aren't saved yet."));
            ui.add_space(ui::S4);
            ui.horizontal(|ui| {
                if ui::primary(ui, "Save").clicked() {
                    save = true;
                }
                if ui::secondary(ui, "Discard").clicked() {
                    discard = true;
                }
                if ui::secondary(ui, "Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if save {
            self.save_request = true;
            self.leave_saving = true;
            ctx.request_repaint();
        }
        if discard {
            self.discard_edits();
            if let Some(f) = self.leave_to.take() {
                f(self);
            }
        }
        if cancel {
            self.leave_to = None;
        }
    }

    pub(crate) fn delete_confirm(&mut self, ctx: &egui::Context) {
        let Some(i) = self.confirm_delete else { return };
        let Some(s) = self.sites.get(i).cloned() else {
            self.confirm_delete = None;
            return;
        };
        let mut yes = false;
        let mut no = false;
        egui::Modal::new(egui::Id::new("confirm_delete")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui::section(ui, &crate::trf!("Delete \"{name}\"?", name = s.name));
            ui.add_space(ui::S2);
            ui.label(ui::muted("It stops being served. Its folder and files stay where they are."));
            ui.add_space(ui::S4);
            ui.horizontal(|ui| {
                if ui::danger(ui, "Delete").clicked() {
                    yes = true;
                }
                if ui::secondary(ui, "Cancel").clicked() {
                    no = true;
                }
            });
        });
        if yes {
            self.stop_project(&s.name);
            self.stop_tunnel(&s.name);
            self.sites.remove(i);
            if self.page == Page::SiteEdit && self.editor.as_ref().and_then(|e| e.editing) == Some(i) {
                self.close_editor();
            }
            self.apply_sites(true);
        }
        if yes || no {
            self.confirm_delete = None;
        }
    }

    // ================================================================= tools

    pub(crate) fn page_hosts(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let busy = matches!(self.hosts_job.lock().map(|g| g.clone()), Ok(Some(None)));
        // Reading the hosts file needs no administrator rights; writing does.
        if self.hosts_edit.is_none() {
            self.hosts_edit = Some(match std::fs::read_to_string(crate::platform::hosts_file()) {
                Ok(t) => Ok((t.clone(), t)),
                Err(e) => Err(crate::trf!("Couldn't read {file}: {e}", file = crate::platform::hosts_file().display(), e)),
            });
        }
        let dirty = matches!(&self.hosts_edit, Some(Ok((t, s))) if t != s);
        let (mut save, mut reload, mut merge, mut notepad) = (false, false, false, false);
        if std::mem::take(&mut self.save_request) && !busy {
            save = true;
        }
        page_header(ui, "Hosts file", Some("The system looks up addresses here first; projects need their lines here to point at this computer."), |ui| {
            if busy {
                ui::spinner(ui);
            } else if ui::button(ui, "Save", ui::Kind::Primary, dirty).on_hover_text(crate::i18n::tr("The system asks you to allow it")).clicked() {
                save = true;
            }
            if ui::button(ui, "Reload", ui::Kind::Secondary, !busy).clicked() {
                reload = true;
            }
            if ui::button(ui, "Update block", ui::Kind::Secondary, !busy)
                .on_hover_text(crate::i18n::tr("Put the current projects' addresses in the file, then save it"))
                .clicked()
            {
                merge = true;
            }
            // macOS has no editor that runs as administrator: Save asks for the password.
            if cfg!(windows)
                && ui::secondary(ui, "Editor")
                    .on_hover_text(crate::i18n::tr("Open the hosts file in the editor as administrator (Windows asks first)"))
                    .clicked()
            {
                notepad = true;
            }
        });
        ui.horizontal(|ui| {
            if self.hosts_up_to_date() {
                ui::dot(ui, Health::On);
                ui.label(RichText::new(crate::i18n::tr("The hosts file has Localwi's block for the current projects.")).color(ui::pal().ok));
            } else {
                ui::dot(ui, Health::Off);
                ui.label(ui::muted("The hosts file doesn't have Localwi's block for the current projects yet. \"Update block\" adds it."));
            }
        });
        ui.label(ui::small_muted(crate::trf!(
            "Localwi keeps its addresses between \"{begin}\" and \"{end}\" and only ever replaces that block; the rest of the file is yours.",
            begin = sites::HOSTS_BEGIN,
            end = sites::HOSTS_END
        )));
        ui.add_space(ui::S3);
        match &mut self.hosts_edit {
            Some(Ok((text, _))) => {
                let room = (ui.available_height() - 24.0).max(240.0);
                ui::code_box(ui, "hosts_text", text, 24, room, !busy);
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e.as_str()).color(ui::pal().danger));
            }
            None => {}
        }
        if reload {
            self.hosts_edit = None;
        }
        if merge {
            if let Some(Ok((text, _))) = &mut self.hosts_edit {
                *text = sites::merge_hosts(text, &sites::hosts_block(&self.sites));
            }
            save = true;
        }
        if save {
            if let Some(Ok((text, _))) = self.hosts_edit.clone() {
                self.save_hosts_file(&text);
            }
        }
        if notepad {
            self.open_hosts_as_admin();
        }
    }

    pub(crate) fn page_activity(&mut self, ui: &mut egui::Ui) {
        let text = self.log.join("\n");
        page_header(ui, "Activity log", Some("What Localwi did in this session."), |ui| {
            if ui::secondary(ui, "Open data folder").clicked() {
                services::open_target(&crate::settings::app_data_dir().display().to_string());
            }
            if ui::secondary(ui, "Copy").clicked() {
                ui.ctx().copy_text(text.clone());
            }
        });
        log_box(ui, "activity_log", &text, None);
    }

    // ================================================================= preferences

    pub(crate) fn page_preferences(&mut self, ui: &mut egui::Ui) {
        if self.prefs.is_none() {
            self.prefs = Some(self.settings.clone());
        }
        let mut save = std::mem::take(&mut self.save_request);
        let mut revert = false;
        let mut export = false;
        let mut import = false;
        let dirty = self.prefs.as_ref().is_some_and(|p| p.to_ini_text() != self.settings.to_ini_text());
        page_header(ui, "Preferences", Some("Ports and versions are set on each service's own page."), |ui| {
            if ui::button(ui, "Save", ui::Kind::Primary, dirty).clicked() {
                save = true;
            }
            if ui::button(ui, "Revert", ui::Kind::Secondary, dirty).clicked() {
                revert = true;
            }
        });
        if let Some(e) = &self.prefs_error {
            ui.label(RichText::new(e).color(ui::pal().danger));
        }
        if self.prefs.is_none() {
            return;
        }
        let mut tab = self.pref_tab;
        ui::tab_bar(
            ui,
            &mut tab,
            &[
                (PrefTab::General, "General"),
                (PrefTab::Services, "Services"),
                (PrefTab::Folders, "Folders"),
                (PrefTab::Tools, "Tools"),
                (PrefTab::Ai, "AI (MCP)"),
                (PrefTab::Updates, "Updates"),
            ],
        );
        self.pref_tab = tab;
        ui::page_scroll(ui, "prefs", |ui| {
            if tab == PrefTab::Updates {
                self.updates_card(ui);
                return;
            }
            if tab == PrefTab::Tools {
                self.tools_card(ui);
                return;
            }
            if tab == PrefTab::Ai {
                self.mcp_card(ui);
                return;
            }
            let Some(d) = self.prefs.as_mut() else { return };
            if tab == PrefTab::General {
                ui::card(ui, |ui| {
                    ui::section(ui, "Appearance");
                    ui.add_space(ui::S2);
                    form_grid(ui, "pref_theme", |ui| {
                        ui::form_label(ui, "Theme");
                        let shown = ui::THEMES.iter().find(|(k, _)| *k == d.theme).map_or("Automatic", |(_, name)| name);
                        egui::ComboBox::from_id_salt("theme").selected_text(crate::i18n::tr(shown)).width(260.0).show_ui(ui, |ui| {
                            for (key, name) in ui::THEMES {
                                ui.selectable_value(&mut d.theme, key.to_string(), crate::i18n::tr(name));
                            }
                        });
                        ui.end_row();
                    });
                });
                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui::section(ui, "Language");
                    ui.add_space(ui::S2);
                    let langs = crate::i18n::available();
                    form_grid(ui, "pref_lang", |ui| {
                        ui::form_label(ui, "Interface language");
                        let shown =
                            langs.iter().find(|l| l.code.eq_ignore_ascii_case(&d.language)).map(|l| l.name.clone()).unwrap_or_else(|| d.language.clone());
                        egui::ComboBox::from_id_salt("language").selected_text(shown).width(260.0).show_ui(ui, |ui| {
                            for l in &langs {
                                ui.selectable_value(&mut d.language, l.code.clone(), &l.name);
                            }
                        });
                        ui.end_row();
                    });
                });
                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui::section(ui, "Startup");
                    ui.add_space(ui::S2);
                    form_grid(ui, "pref_startup", |ui| {
                        for (label, val, hint) in [
                            (crate::i18n::trs("Run at sign-in"), &mut d.run_at_startup, crate::i18n::trs("Open Localwi when you sign in")),
                            (crate::i18n::trs("Start in the tray"), &mut d.run_minimized, crate::i18n::trs("Open hidden; click the tray icon to show it")),
                            (crate::i18n::trs("Start services"), &mut d.auto_start, crate::i18n::trs("Run Start all when Localwi opens")),
                        ] {
                            ui::form_label(ui, label);
                            ui.horizontal(|ui| {
                                if ui::toggle(ui, *val).clicked() {
                                    *val = !*val;
                                }
                                ui.label(ui::muted(hint));
                            });
                            ui.end_row();
                        }
                    });
                });
                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui::section(ui, "Backup");
                    ui.add_space(ui::S2);
                    ui.label(ui::muted(
                        "Projects, preferences, Procfile and cron table in a zip. Certificates, services, database data and logs are not included.",
                    ));
                    ui.add_space(ui::S2);
                    ui.horizontal(|ui| {
                        if ui::secondary(ui, "Export...").clicked() {
                            export = true;
                        }
                        if ui::secondary(ui, "Import...").clicked() {
                            import = true;
                        }
                    });
                });
            }
            if tab == PrefTab::Services {
                ui::card(ui, |ui| {
                    ui::section(ui, "Menu");
                    ui.add_space(ui::S2);
                    ui.label(ui::muted(
                        "Hidden services leave the side menu and Start all (the tray menu after a restart). Installed ones stay reachable from the Overview.",
                    ));
                    ui.add_space(ui::S2);
                    form_grid(ui, "pref_menu", |ui| {
                        for k in crate::services::ALL_SERVICES {
                            ui::form_label(ui, &services::display_name(d, k));
                            ui.horizontal(|ui| {
                                let shown = !d.is_hidden(k);
                                if ui::toggle(ui, shown).clicked() {
                                    d.set_hidden(k, shown);
                                }
                                ui.label(ui::muted(if shown { crate::i18n::trs("Shown in the menu") } else { crate::i18n::trs("Hidden") }));
                            });
                            ui.end_row();
                        }
                    });
                });
                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui::section(ui, "Databases");
                    ui.add_space(ui::S2);
                    form_grid(ui, "pref_databases", |ui| {
                        ui::form_label(ui, "Passwords");
                        ui.horizontal(|ui| {
                            if ui::toggle(ui, d.protect_databases).clicked() {
                                d.protect_databases = !d.protect_databases;
                            }
                            ui.label(ui::muted(
                                "New MySQL/MariaDB and PostgreSQL installs get a password (shown on their page), so other accounts can't log in as root",
                            ));
                        });
                        ui.end_row();
                        ui::form_label(ui, "Memcached");
                        ui.horizontal(|ui| {
                            if ui::toggle(ui, d.memcached_binary_only).clicked() {
                                d.memcached_binary_only = !d.memcached_binary_only;
                            }
                            ui.label(ui::muted(
                                "Binary protocol only: web pages can't send it commands, but apps must use it too (e.g. PHP memcached with OPT_BINARY_PROTOCOL). Restart Memcached after changing",
                            ));
                        });
                        ui.end_row();
                    });
                });
            }
            if tab == PrefTab::Folders {
                ui::card(ui, |ui| {
                    ui::section(ui, "Folders");
                    ui.add_space(ui::S2);
                    form_grid(ui, "pref_folders", |ui| {
                        for (label, path) in [
                            (crate::i18n::trs("Document Root"), &mut d.document_root),
                            (crate::i18n::trs("Data folder"), &mut d.data_dir),
                            (crate::i18n::trs("Install folder"), &mut d.root),
                        ] {
                            ui::form_label(ui, label);
                            ui.horizontal(|ui| {
                                let mut s = path.display().to_string();
                                if ui.add(egui::TextEdit::singleline(&mut s).margin(ui::FIELD_MARGIN).desired_width(ui::fit_beside(ui, 420.0))).changed() {
                                    *path = PathBuf::from(s);
                                }
                                if ui::secondary(ui, "Choose...").clicked() {
                                    if let Some(p) = rfd::FileDialog::new().set_directory(&*path).pick_folder() {
                                        *path = p;
                                    }
                                }
                            });
                            ui.end_row();
                        }
                    });
                    ui.add_space(ui::S2);
                    ui.add(
                        egui::Label::new(ui::small_muted(
                            "Document Root: new projects start here and http://localhost shows it. Install folder: where bin\\ holds the services.",
                        ))
                        .wrap(),
                    );
                });
                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui::section(ui, "New projects");
                    ui.add_space(ui::S2);
                    form_grid(ui, "pref_sites", |ui| {
                        ui::form_label(ui, "Address pattern");
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut d.hostname_format).margin(ui::FIELD_MARGIN).desired_width(180.0));
                            ui.label(ui::muted("{name}.test gives myapp.test"));
                        });
                        ui.end_row();
                    });
                });
            }
        });
        if revert {
            self.prefs = Some(self.settings.clone());
            self.prefs_error = None;
        }
        if export {
            let name = format!("localwi-backup-{}.zip", chrono::Local::now().format("%Y-%m-%d"));
            if let Some(p) = rfd::FileDialog::new().set_file_name(&name).add_filter("Zip", &["zip"]).save_file() {
                match crate::backup::export(&p) {
                    Ok(m) => self.notify(m),
                    Err(e) => self.notify_error(e),
                }
            }
        }
        if import {
            if let Some(p) = rfd::FileDialog::new().add_filter("Zip", &["zip"]).pick_file() {
                match crate::backup::unpack(&p) {
                    Ok(staged) => {
                        self.import = Some(crate::ImportState { staged, conflicts: crate::backup::Conflicts::Skip, with_prefs: true, with_files: true })
                    }
                    Err(e) => self.notify_error(e),
                }
            }
        }
        if save {
            let d = self.prefs.clone().unwrap();
            if let Err(e) = services::check_hostname_format(&d.hostname_format) {
                self.prefs_error = Some(e);
                return;
            }
            let startup_changed = d.run_at_startup != self.settings.run_at_startup;
            if d.language != self.settings.language {
                crate::i18n::set(&d.language);
            }
            let folders_changed = d.root != self.settings.root || d.document_root != self.settings.document_root || d.data_dir != self.settings.data_dir;
            let mut d = d;
            // Kept from the live settings: changed while the draft was open.
            d.php_ports = self.settings.php_ports.clone();
            for (k, sv) in d.services.iter_mut() {
                sv.path_version = self.settings.services[k].path_version.clone();
            }
            d.sidebar_collapsed = self.settings.sidebar_collapsed;
            self.settings = d;
            self.sync_control();
            if folders_changed {
                self.reload_localwi_procfile();
            }
            if startup_changed && self.screenshot.is_none() {
                self.set_run_at_startup(self.settings.run_at_startup);
            }
            self.prefs_error = None;
            self.save_settings();
            self.apply_sites(false);
            self.notify("Preferences saved.");
        }
    }

    // ================================================================= the site / project form

    pub(crate) fn page_site_edit(&mut self, ui: &mut egui::Ui) {
        if self.editor.is_none() {
            self.page = Page::Overview;
            return;
        }
        /// What the project's buttons (open, terminal, each process...) asked for.
        enum Act {
            Open,
            Terminal,
            Logs,
            Kill,
            Start(String),
            Stop(String),
            Log(String),
            StartsWithAll(String, bool),
            StartProject,
            StopProject,
            GitFetch,
            GitPull,
            Share,
            StopShare,
            InstallCloudflared,
        }
        let mut acts: Vec<Act> = Vec::new();
        // The saved project (what Start/Stop run) and its running processes.
        let saved: Option<sites::Site> = self.editor.as_ref().and_then(|e| e.editing).and_then(|i| self.sites.get(i).cloned());
        let running: std::collections::HashMap<String, u32> = saved.as_ref().map(|s| self.project_procs(&s.name).into_iter().collect()).unwrap_or_default();
        let saved_keys: Vec<String> = saved.as_ref().map(|s| s.run_list().into_iter().map(|(k, _, _)| k).collect()).unwrap_or_default();
        let mut cancel = false;
        let mut delete: Option<usize> = None;
        let mut save: Option<(sites::Site, Option<usize>)> = None;
        let mut gen_cert = false;
        let mut gen_note: Option<String> = None;
        let docker_state = self.docker_ps.lock().ok().and_then(|g| g.clone());
        let git_info: Option<crate::git::GitInfo> = saved.as_ref().and_then(|s| self.git.get(&s.name));
        let git_missing = crate::git::git_bin(&self.settings.root).is_none();
        // A finished clone fills the form; Some(None) = still cloning.
        let cloning = matches!(self.clone_job.lock().map(|j| j.clone()), Ok(Some(None)));
        let cloned: Option<Result<PathBuf, String>> =
            self.clone_job.lock().ok().and_then(|mut j| if matches!(*j, Some(Some(_))) { j.take().flatten() } else { None });
        let mut clone_req: Option<(String, String)> = None;
        // None = not shared; Some(None) = starting; Some(Some(url)) = public.
        let shared: Option<Option<String>> = saved.as_ref().and_then(|s| self.tunnels.get(&s.name)).map(|t| t.url.clone());
        let has_cloudflared = crate::tools::path(&self.settings.root, crate::tools::Tool::Cloudflared).is_some();
        let cf_busy = self.tool_jobs.lock().is_ok_and(|j| matches!(j.get(&crate::tools::Tool::Cloudflared), Some(crate::tools::State::Working(_))));
        let docker_read = self.docker_read;
        let screenshot = self.screenshot.is_some();
        let mut docker_refresh = false;
        {
            let ed = self.editor.as_mut().unwrap();
            if ed.initial.is_none() {
                ed.initial = Some(editor_key(ed));
            }
            let title = match ed.editing {
                Some(_) => crate::trf!("Project: {name}", name = ed.site.name),
                None => crate::i18n::trs("New project").to_string(),
            };
            let settings = &self.settings;
            let all_sites = &self.sites;
            let mut try_save = std::mem::take(&mut self.save_request);
            match cloned {
                Some(Ok(dir)) => {
                    ed.site.root = dir.display().to_string();
                    if ed.site.name.trim().is_empty() {
                        if let Some(n) = dir.file_name() {
                            ed.site.name = n.to_string_lossy().to_string();
                        }
                    }
                    if ed.host_auto {
                        ed.site.host = settings.hostname_format.replace("{name}", &ed.site.name.to_lowercase());
                    }
                    ed.site.kind = crate::git::detect_kind(&dir);
                    ed.clone_url.clear();
                    ed.error = None;
                }
                Some(Err(e)) => ed.error = Some(crate::trf!("Clone failed: {e}", e)),
                None => {}
            }
            page_header(ui, &title, None, |ui| {
                if ui::primary(ui, "Save").clicked() {
                    try_save = true;
                }
                if ui::secondary(ui, "Cancel").clicked() {
                    cancel = true;
                }
            });
            if let Some(s) = &saved {
                ui.horizontal_wrapped(|ui| {
                    if s.runnable() {
                        if running.is_empty() {
                            if ui::secondary(ui, "Start processes").clicked() {
                                acts.push(Act::StartProject);
                            }
                        } else if ui::secondary(ui, "Stop processes").clicked() {
                            acts.push(Act::StopProject);
                        }
                    }
                    if s.has_address() && ui::secondary(ui, "Open").on_hover_text(s.url(settings)).clicked() {
                        acts.push(Act::Open);
                    }
                    if ui::secondary(ui, "Terminal").on_hover_text(&s.root).clicked() {
                        acts.push(Act::Terminal);
                    }
                    if ui::secondary(ui, "Logs").clicked() {
                        acts.push(Act::Logs);
                    }
                    if s.has_address() && s.enabled && shared.is_none() {
                        if has_cloudflared {
                            if ui::secondary(ui, "Share")
                                .on_hover_text(crate::i18n::tr("Open it on a public https address (Cloudflare Quick Tunnel, no account)"))
                                .clicked()
                            {
                                acts.push(Act::Share);
                            }
                        } else if cf_busy {
                            ui.label(ui::muted("Installing cloudflared..."));
                        } else if ui::secondary(ui, "Share...").on_hover_text(crate::i18n::tr("Sharing needs cloudflared: click to install it")).clicked() {
                            acts.push(Act::InstallCloudflared);
                        }
                    }
                    if !running.is_empty()
                        && ui::danger(ui, "Kill").on_hover_text(crate::i18n::tr("Force-end its processes and whatever holds its port")).clicked()
                    {
                        acts.push(Act::Kill);
                    }
                });
                ui.add_space(ui::S2);
            }
            if let Some(sh) = &shared {
                ui::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        match sh {
                            None => {
                                ui.label(RichText::new(crate::i18n::tr("Opening a public address...")).color(ui::pal().warn));
                            }
                            Some(_) => {
                                ui.label(RichText::new(crate::i18n::tr("Public")).color(ui::pal().ok).strong());
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui::danger(ui, "Stop sharing").clicked() {
                                acts.push(Act::StopShare);
                            }
                        });
                    });
                    if let Some(url) = sh {
                        ui.add_space(ui::S1);
                        // Truncated so a long address never moves the buttons.
                        ui.add(egui::Label::new(RichText::new(url).monospace()).truncate()).on_hover_text(url);
                        ui.add_space(ui::S2);
                        ui.horizontal(|ui| {
                            if ui::secondary(ui, "Copy").clicked() {
                                ui.ctx().copy_text(url.clone());
                            }
                            if ui::secondary(ui, "Open").clicked() {
                                services::open_url(url);
                            }
                        });
                        ui.add_space(ui::S1);
                    }
                    ui.label(ui::small_muted("Anyone with the address can open this project while it's shared."));
                });
                ui.add_space(ui::S2);
            }
            if let Some(e) = &ed.error {
                ui.label(RichText::new(e).color(ui::pal().danger));
                ui.add_space(ui::S2);
            }
            let nginx = settings.services[&ed.site.webservice.kind()].clone();
            ui::page_scroll(ui, "project_form", |ui| {
                ui::card(ui, |ui| {
                    ui::section(ui, "General");
                    ui.add_space(ui::S2);
                    form_grid(ui, "site_general", |ui| {
                        ui::form_label(ui, "Type");
                        // WordPress, Laravel and the like are PHP templates.
                        let shown = ed.site.kind.base();
                        egui::ComboBox::from_id_salt("kind").selected_text(shown.label()).width(300.0).show_ui(ui, |ui| {
                            for k in sites::TYPE_CHOICES {
                                if ui.selectable_label(shown == k, k.label()).clicked() && shown != k {
                                    ed.site.kind = k;
                                }
                            }
                        });
                        ui.end_row();

                        ui::form_label(ui, "Name");
                        if ui
                            .add(egui::TextEdit::singleline(&mut ed.site.name).margin(ui::FIELD_MARGIN).desired_width(ui::fit(ui, 300.0)).hint_text("myapp"))
                            .changed()
                            && ed.host_auto
                        {
                            ed.site.host = settings.hostname_format.replace("{name}", &ed.site.name.to_lowercase());
                        }
                        ui.end_row();

                        ui::form_label(ui, "Address");
                        ui.vertical(|ui| {
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut ed.site.host)
                                        .margin(ui::FIELD_MARGIN)
                                        .desired_width(ui::fit(ui, 300.0))
                                        .hint_text("myapp.test"),
                                )
                                .changed()
                            {
                                ed.host_auto = false;
                            }
                            if ed.site.kind == SiteKind::NodeProxy {
                                ui.label(ui::small_muted("Leave empty to just run it"));
                            }
                        });
                        ui.end_row();

                        ui::form_label(ui, "Aliases");
                        ui.vertical(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut ed.site.aliases)
                                    .margin(ui::FIELD_MARGIN)
                                    .desired_width(ui::fit(ui, 440.0))
                                    .hint_text(crate::i18n::tr("Other addresses, e.g. www.myapp.test, or api for api.myapp.test")),
                            );
                            let names = ed.site.alias_list();
                            if ed.site.aliases.split(|c: char| c == ',' || c.is_whitespace()).any(|a| !a.is_empty() && !a.contains('.') && !a.contains('*')) {
                                ui.label(ui::small_muted(crate::trf!("Answers on: {names}", names = names.join(", "))));
                            }
                        });
                        ui.end_row();

                        ui::form_label(ui, "Folder");
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut ed.site.group)
                                        .margin(ui::FIELD_MARGIN)
                                        .desired_width(ui::fit_beside(ui, 260.0))
                                        .hint_text(crate::i18n::tr("None (or type a new folder)")),
                                );
                                let existing = sites::folders(all_sites);
                                if !existing.is_empty() {
                                    egui::ComboBox::from_id_salt("site_folder").selected_text(crate::i18n::tr("Choose")).width(140.0).show_ui(ui, |ui| {
                                        if ui.selectable_label(ed.site.group.trim().is_empty(), crate::i18n::tr("No folder")).clicked() {
                                            ed.site.group.clear();
                                        }
                                        for f in existing {
                                            let on = ed.site.group.trim().eq_ignore_ascii_case(&f);
                                            if ui.selectable_label(on, &f).clicked() {
                                                ed.site.group = f;
                                            }
                                        }
                                    });
                                }
                            });
                            ui.label(ui::small_muted("Groups it with other projects in the list (a client, a site with several subdomains)."));
                        });
                        ui.end_row();

                        let folder_label = match ed.site.kind {
                            SiteKind::Laravel => crate::i18n::trs("Project folder"),
                            SiteKind::NodeProxy => crate::i18n::trs("Working folder"),
                            SiteKind::Docker => crate::i18n::trs("Project folder"),
                            _ => crate::i18n::trs("Root folder"),
                        };
                        // A proxy serves no folder.
                        let has_folder = ed.site.kind != SiteKind::Proxy;
                        if has_folder {
                            ui::form_label(ui, folder_label);
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut ed.site.root).margin(ui::FIELD_MARGIN).desired_width(ui::fit_beside(ui, 380.0)));
                                if ui::secondary(ui, "Choose...").clicked() {
                                    let start = if Path::new(&ed.site.root).is_dir() { PathBuf::from(&ed.site.root) } else { settings.document_root.clone() };
                                    if let Some(p) = rfd::FileDialog::new().set_directory(start).pick_folder() {
                                        ed.site.root = p.display().to_string();
                                        if ed.site.name.is_empty() {
                                            if let Some(n) = p.file_name() {
                                                ed.site.name = n.to_string_lossy().to_string();
                                                if ed.host_auto {
                                                    ed.site.host = settings.hostname_format.replace("{name}", &ed.site.name.to_lowercase());
                                                }
                                            }
                                        }
                                    }
                                }
                            });
                            ui.end_row();
                        }

                        if ed.editing.is_none() && has_folder {
                            ui::form_label(ui, "Clone from Git");
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.add_enabled(
                                        !cloning,
                                        egui::TextEdit::singleline(&mut ed.clone_url)
                                            .margin(ui::FIELD_MARGIN)
                                            .desired_width(ui::fit_beside(ui, 380.0))
                                            .hint_text(crate::i18n::tr("Optional: https://github.com/org/repo.git")),
                                    );
                                    let ok = !cloning && !ed.clone_url.trim().is_empty() && !git_missing;
                                    if ui
                                        .add_enabled(ok, egui::Button::new(if cloning { crate::i18n::trs("Cloning...") } else { crate::i18n::trs("Clone") }))
                                        .clicked()
                                    {
                                        let folder =
                                            if ed.site.name.trim().is_empty() { crate::git::repo_name(&ed.clone_url) } else { ed.site.name.trim().to_string() };
                                        clone_req = Some((ed.clone_url.trim().to_string(), folder));
                                    }
                                });
                                let hint = if git_missing {
                                    crate::i18n::trs("Git isn't installed, so cloning is off.").to_string()
                                } else {
                                    crate::trf!("Clones into {folder}\\<name> and fills in the folder and type.", folder = settings.document_root.display())
                                };
                                ui.label(ui::small_muted(hint));
                            });
                            ui.end_row();
                        }

                        ui::form_label(ui, "Note");
                        ui.add(
                            egui::TextEdit::singleline(&mut ed.site.comment)
                                .margin(ui::FIELD_MARGIN)
                                .desired_width(ui::fit(ui, 440.0))
                                .hint_text(crate::i18n::tr("Optional")),
                        );
                        ui.end_row();
                    });
                });

                if ed.site.can_have_subapps() || !ed.site.subapps.is_empty() {
                    ui.add_space(ui::S4);
                    subapps_card(ui, &mut ed.site);
                }

                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui::section(ui, "Modules");
                    ui.add_space(ui::S2);
                    form_grid(ui, "site_modules", |ui| {
                        for m in crate::modules::ALL_MODULES {
                            ui::form_label(ui, m.name());
                            ui.horizontal(|ui| {
                                let on = ed.site.in_module(m);
                                if ui::toggle(ui, on).clicked() {
                                    ed.site.set_in_module(m, !on);
                                }
                                ui.label(ui::small_muted(if on {
                                    crate::i18n::trs("Included in this module's audits and updates.")
                                } else {
                                    crate::i18n::trs("Left out: this module doesn't audit or update it.")
                                }));
                            });
                            ui.end_row();
                        }
                    });
                });

                if let Some(g) = &git_info {
                    ui.add_space(ui::S4);
                    ui::card(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui::section(ui, "Git");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui::secondary(ui, "Pull").on_hover_text(crate::i18n::tr("git pull --ff-only: only when it needs no merge")).clicked() {
                                    acts.push(Act::GitPull);
                                }
                                if ui::secondary(ui, "Fetch").clicked() {
                                    acts.push(Act::GitFetch);
                                }
                            });
                        });
                        if let Some(e) = &g.error {
                            ui.label(RichText::new(crate::trf!("Couldn't read the repository: {e}", e)).color(ui::pal().warn));
                            return;
                        }
                        ui.add_space(ui::S2);
                        form_grid(ui, "site_git", |ui| {
                            ui::form_label(ui, "Branch");
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(if g.branch.is_empty() { crate::trf!("detached at {commit}", commit = g.head) } else { g.branch.clone() })
                                        .strong(),
                                );
                                if !g.upstream.is_empty() {
                                    let sync = match (g.ahead, g.behind) {
                                        (0, 0) => crate::trf!("up to date with {upstream}", upstream = g.upstream),
                                        (a, 0) => crate::trf!("{a} ahead of {upstream}", a, upstream = g.upstream),
                                        (0, b) => crate::trf!("{b} behind {upstream}", b, upstream = g.upstream),
                                        (a, b) => crate::trf!("{a} ahead, {b} behind {upstream}", a, b, upstream = g.upstream),
                                    };
                                    ui.label(ui::muted(sync));
                                } else if !g.branch.is_empty() {
                                    ui.label(ui::muted("no upstream branch"));
                                }
                            });
                            ui.end_row();
                            if !g.remote.is_empty() {
                                ui::form_label(ui, "Remote");
                                ui.horizontal_wrapped(|ui| {
                                    let web = crate::git::web_url(&g.remote);
                                    ui.label(ui::muted(web.clone().unwrap_or_else(|| g.remote.clone())));
                                    if let Some(w) = web {
                                        if ui::secondary(ui, "Open").clicked() {
                                            services::open_url(&w);
                                        }
                                    }
                                });
                                ui.end_row();
                            }
                            ui::form_label(ui, "Open in");
                            ui.horizontal_wrapped(|ui| {
                                let root = ed.site.root.clone();
                                if let Some(code) = crate::services::find_on_path("code.cmd") {
                                    if ui::secondary(ui, "VS Code").clicked() {
                                        let mut c = std::process::Command::new(code);
                                        c.arg(&root);
                                        services::hide_window(&mut c);
                                        let _ = c.spawn();
                                    }
                                }
                                let desktop = std::env::var("LOCALAPPDATA").map(|d| Path::new(&d).join("GitHubDesktop").is_dir()).unwrap_or(false);
                                if desktop && ui::secondary(ui, "GitHub Desktop").clicked() {
                                    services::open_url(&format!("x-github-client://openLocalRepo/{}", root.replace('\\', "/")));
                                }
                                if ui::secondary(ui, "Terminal").clicked() {
                                    acts.push(Act::Terminal);
                                }
                            });
                            ui.end_row();
                        });
                        // Lists below the grid, packed tight.
                        ui.add_space(ui::S3);
                        ui.label(
                            RichText::new(if g.changes.is_empty() {
                                crate::i18n::trs("Changes: nothing changed").to_string()
                            } else {
                                crate::trf!("Changes ({n})", n = g.changes.len())
                            })
                            .strong(),
                        );
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.spacing_mut().interact_size.y = 18.0;
                        for (code, path) in g.changes.iter().take(12) {
                            ui.horizontal(|ui| {
                                let color = match code.trim() {
                                    "??" | "A" => ui::pal().ok,
                                    "D" | "UU" => ui::pal().danger,
                                    _ => ui::pal().warn,
                                };
                                ui.label(RichText::new(format!("{code:>2}")).monospace().color(color));
                                ui.add(egui::Label::new(ui::muted(path)).truncate());
                            });
                        }
                        if g.changes.len() > 12 {
                            ui.label(ui::small_muted(crate::trf!("and {n} more", n = g.changes.len() - 12)));
                        }
                        if !g.commits.is_empty() {
                            ui.add_space(ui::S3);
                            ui.label(RichText::new(crate::i18n::tr("Last commits")).strong());
                            for c in &g.commits {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&c.sha).monospace().color(ui::pal().warn));
                                    ui.add(egui::Label::new(format!("{}   \u{b7} {}, {}", c.subject, c.author, c.when)).truncate())
                                        .on_hover_text(format!("{}\n{} \u{b7} {}", c.subject, c.author, c.when));
                                });
                            }
                        }
                    });
                }

                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui::section(ui, "Webservice");
                    ui.add_space(ui::S2);
                    form_grid(ui, "site_web", |ui| {
                        ui::form_label(ui, "Served by Webservice");
                        ui.horizontal(|ui| {
                            if ui::toggle(ui, ed.site.enabled).clicked() {
                                ed.site.enabled = !ed.site.enabled;
                            }
                            ui.label(ui::muted(if ed.site.enabled { crate::i18n::trs("Its address is served") } else { crate::i18n::trs("Not served") }));
                        });
                        ui.end_row();
                        ui::form_label(ui, "Webservice");
                        egui::ComboBox::from_id_salt("webservice").selected_text(ed.site.webservice.label()).width(300.0).show_ui(ui, |ui| {
                            for w in sites::WEBSERVICES {
                                ui.selectable_value(&mut ed.site.webservice, w, w.label());
                            }
                        });
                        ui.end_row();
                        if !ed.site.kind.is_proxy() {
                            ui::form_label(ui, "Template");
                            let current = sites::template_name(ed.site.kind, &ed.rewrite_text);
                            egui::ComboBox::from_id_salt("web_template").selected_text(current).width(300.0).show_ui(ui, |ui| {
                                for (name, kind) in sites::templates_for(ed.site.kind.base()) {
                                    if ui.selectable_label(current == name, name).clicked() {
                                        ed.site.kind = kind;
                                        ed.prev_kind = kind;
                                        ed.rewrite_text = sites::rewrite_template(name).to_string();
                                    }
                                }
                            });
                            ui.end_row();
                            if ed.site.kind == SiteKind::Laravel {
                                ui.label("");
                                ui.label(ui::small_muted("Laravel: the folder's public\\ subfolder is what the browser sees."));
                                ui.end_row();
                            }
                        }
                        if ed.site.kind.uses_php() {
                            let installed = services::versions(settings, ServiceKind::Php);
                            let active = services::current_version(settings, ServiceKind::Php);
                            let active_text = match &active {
                                Some(v) => format!("{} ({})", crate::i18n::tr("Active version"), services::short_version(v)),
                                None => crate::i18n::tr("Active version"),
                            };
                            ui::form_label(ui, "PHP version");
                            ui.vertical(|ui| {
                                let chosen = ed.site.php_version.clone();
                                let shown = if chosen.is_empty() {
                                    active_text.clone()
                                } else if installed.contains(&chosen) {
                                    services::short_version(&chosen)
                                } else {
                                    format!("{} ({})", services::short_version(&chosen), crate::i18n::tr("not installed"))
                                };
                                egui::ComboBox::from_id_salt("site_php").selected_text(shown).width(300.0).show_ui(ui, |ui| {
                                    ui.selectable_value(&mut ed.site.php_version, String::new(), &active_text);
                                    for v in &installed {
                                        ui.selectable_value(&mut ed.site.php_version, v.clone(), services::short_version(v));
                                    }
                                });
                                let note = if ed.site.php_version.is_empty() {
                                    crate::i18n::trs("Follows the PHP service's version.")
                                } else if !installed.contains(&ed.site.php_version) {
                                    crate::i18n::trs("That version isn't installed, so the active one is used.")
                                } else if active.as_deref() == Some(ed.site.php_version.as_str()) {
                                    crate::i18n::trs("The active version: served by the PHP service.")
                                } else {
                                    crate::i18n::trs("Runs beside the active version, on a port of its own, while PHP is running.")
                                };
                                ui.label(ui::small_muted(note));
                            });
                            ui.end_row();
                        }
                    });
                });

                // The default rewrite rules follow a type change.
                if ed.site.kind != ed.prev_kind {
                    if ed.rewrite_text == sites::rewrite_template(ed.prev_kind.default_rewrite()) {
                        ed.rewrite_text = sites::rewrite_template(ed.site.kind.default_rewrite()).to_string();
                    }
                    ed.prev_kind = ed.site.kind;
                }

                if ed.site.kind == SiteKind::NodeProxy {
                    ui.add_space(ui::S4);
                    ui::card(ui, |ui| {
                        ui::section(ui, "Node app");
                        ui.add_space(ui::S2);
                        form_grid(ui, "site_run", |ui| {
                            ui::form_label(ui, "Start command");
                            ui.add(
                                egui::TextEdit::singleline(&mut ed.site.command)
                                    .margin(ui::FIELD_MARGIN)
                                    .desired_width(ui::fit(ui, 380.0))
                                    .hint_text("npm run start"),
                            );
                            ui.end_row();
                            ui::form_label(ui, "Port");
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut ed.app_port_text).margin(ui::FIELD_MARGIN).desired_width(80.0));
                                ui.label(ui::muted("Given to the app as PORT"))
                                    .on_hover_text(crate::i18n::tr("The webservice forwards the project's address to this port"));
                            });
                            ui.end_row();
                        });
                    });
                }

                if ed.site.kind == SiteKind::Proxy {
                    ui.add_space(ui::S4);
                    ui::card(ui, |ui| {
                        ui::section(ui, "Proxy");
                        ui.label(ui::muted("The project's address is forwarded to this IP (or host) and port."));
                        ui.add_space(ui::S2);
                        form_grid(ui, "site_proxy", |ui| {
                            ui::form_label(ui, "Target");
                            ui.vertical(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut ed.site.proxy_target)
                                        .margin(ui::FIELD_MARGIN)
                                        .desired_width(ui::fit(ui, 320.0))
                                        .hint_text("192.168.0.20:8080"),
                                );
                                let note = match ed.site.proxy_url() {
                                    Some(u) => RichText::new(format!("{} {u}", crate::i18n::tr("Forwards to"))).color(ui::pal().text_muted).size(ui::T_SMALL),
                                    None if ed.site.proxy_target.trim().is_empty() => ui::small_muted(
                                        "IP and port (or a host name that resolves when Nginx starts); http:// is assumed, https:// can be given.",
                                    ),
                                    None => RichText::new(crate::i18n::tr("Give an IP or host and a port, e.g. 192.168.0.20:8080."))
                                        .color(ui::pal().warn)
                                        .size(ui::T_SMALL),
                                };
                                ui.label(note);
                            });
                            ui.end_row();
                            ui::form_label(ui, "Host header");
                            ui.horizontal(|ui| {
                                if ui::toggle(ui, ed.site.proxy_target_host).clicked() {
                                    ed.site.proxy_target_host = !ed.site.proxy_target_host;
                                }
                                ui.label(ui::muted(if ed.site.proxy_target_host {
                                    crate::i18n::trs("The target's own address (for servers that only answer to it)")
                                } else {
                                    crate::i18n::trs("The project's address")
                                }));
                            });
                            ui.end_row();
                        });
                    });
                }

                if ed.site.kind == SiteKind::Docker {
                    if !docker_read {
                        docker_refresh = true;
                    }
                    ui.add_space(ui::S4);
                    ui::card(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui::section(ui, "Docker");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui::secondary(ui, "Refresh").clicked() {
                                    docker_refresh = true;
                                }
                            });
                        });
                        ui.label(ui::muted("The webservice gives a container's published port this project's address."));
                        ui.add_space(ui::S2);
                        form_grid(ui, "site_docker", |ui| {
                            ui::form_label(ui, "Container");
                            match &docker_state {
                                None => {
                                    ui.label(ui::muted("Reading Docker..."));
                                }
                                Some(Err(e)) => {
                                    ui.label(RichText::new(e).color(ui::pal().warn));
                                }
                                Some(Ok(list)) => {
                                    let published: Vec<(&crate::docker::Container, u16, u16)> =
                                        list.iter().flat_map(|c| c.ports.iter().map(move |(h, p)| (c, *h, *p))).collect();
                                    if published.is_empty() {
                                        ui.label(ui::muted("No running container publishes a TCP port. Type the port below."));
                                    } else {
                                        let shown = if ed.site.docker.container.is_empty() {
                                            crate::i18n::trs("Choose a running container").to_string()
                                        } else {
                                            ed.site.docker.container.clone()
                                        };
                                        egui::ComboBox::from_id_salt("docker_container").selected_text(shown).width(ui::fit(ui, 380.0)).show_ui(ui, |ui| {
                                            for (c, h, p) in &published {
                                                let text = format!("{} ({})  ·  {h} \u{2192} {p}", c.name, c.image);
                                                let on = ed.site.docker.container == c.name && ed.app_port_text.trim() == h.to_string();
                                                if ui.selectable_label(on, text).on_hover_text(&c.status).clicked() {
                                                    ed.site.docker.container = c.name.clone();
                                                    ed.app_port_text = h.to_string();
                                                    // A new project takes the compose project's (or container's) name.
                                                    if ed.site.name.trim().is_empty() {
                                                        let n = if c.project.is_empty() { &c.name } else { &c.project };
                                                        ed.site.name = n.chars().filter(|ch| ch.is_ascii_alphanumeric() || "-._".contains(*ch)).collect();
                                                        if ed.host_auto {
                                                            ed.site.host = settings.hostname_format.replace("{name}", &ed.site.name.to_lowercase());
                                                        }
                                                    }
                                                }
                                            }
                                        });
                                    }
                                }
                            }
                            ui.end_row();

                            ui::form_label(ui, "Published port");
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut ed.app_port_text).margin(ui::FIELD_MARGIN).desired_width(80.0));
                                ui.label(ui::muted("On this computer (the left side of -p 8080:80)"));
                            });
                            ui.end_row();

                            ui::form_label(ui, "Host header");
                            ui.horizontal(|ui| {
                                if ui::toggle(ui, ed.site.docker.host_localhost).clicked() {
                                    ed.site.docker.host_localhost = !ed.site.docker.host_localhost;
                                }
                                ui.label(ui::muted(if ed.site.docker.host_localhost {
                                    crate::i18n::trs("Sends localhost (for images that only answer to it)")
                                } else {
                                    crate::i18n::trs("Sends the project's address")
                                }));
                            });
                            ui.end_row();

                            ui::form_label(ui, "Docker Compose");
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    if ui::toggle(ui, ed.site.docker.compose).clicked() {
                                        ed.site.docker.compose = !ed.site.docker.compose;
                                    }
                                    ui.label(ui::muted("Start and stop the folder's compose project with this project"));
                                });
                                if ed.site.docker.compose {
                                    let found = crate::docker::compose_file(Path::new(&ed.site.root), &ed.site.docker);
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.site.docker.compose_file)
                                            .margin(ui::FIELD_MARGIN)
                                            .desired_width(ui::fit(ui, 300.0))
                                            .hint_text("compose.yaml / docker-compose.yml"),
                                    );
                                    match found {
                                        Some(f) => ui.label(ui::small_muted(crate::trf!("Runs: docker compose -f {file} up", file = f.display()))),
                                        None => ui.label(
                                            RichText::new(crate::i18n::tr("No compose file found in the project folder.")).color(ui::pal().warn).small(),
                                        ),
                                    };
                                }
                            });
                            ui.end_row();
                        });
                    });
                }

                // Processes (Procfile + extra) and environment.
                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui::section(ui, "Processes");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui::secondary(ui, "Add process").clicked() {
                                ed.site.processes.push(sites::ProcEntry { name: String::new(), command: String::new() });
                            }
                            if ed.site.kind == SiteKind::Laravel && ui::secondary(ui, "Add queue worker").clicked() {
                                ed.site.processes.push(sites::ProcEntry { name: "queue".into(), command: "php artisan queue:work".into() });
                            }
                        });
                    });
                    ui.label(ui::muted("Programs that start and stop with this project: queue workers, watchers, websockets..."));
                    ui.add_space(ui::S2);
                    let found = crate::procfile::project_procfile(Path::new(&ed.site.root));
                    // Read once: the lines shown are the lines an OK covers.
                    let shown = ed.site.procfile_text();
                    form_grid(ui, "site_procs", |ui| {
                        ui::form_label(ui, "Procfile");
                        ui.vertical(|ui| {
                            match &found {
                                Some(f) => {
                                    ui.horizontal(|ui| {
                                        if ui::toggle(ui, ed.site.use_procfile).clicked() {
                                            ed.site.use_procfile = !ed.site.use_procfile;
                                            if ed.site.use_procfile {
                                                // Turning it on allows the lines shown below.
                                                ed.site.allow_procfile_text(shown.as_deref());
                                            }
                                        }
                                        ui.label(crate::trf!("Run {file} from the folder", file = file_name(f)));
                                    });
                                    if ed.site.use_procfile && !ed.site.procfile_allowed() {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(crate::i18n::tr(
                                                    "The Procfile changed since you turned it on, so its lines don't run. Check them below.",
                                                ))
                                                .color(ui::pal().danger),
                                            );
                                            if ui::secondary(ui, "Allow these lines").clicked() {
                                                ed.site.allow_procfile_text(shown.as_deref());
                                            }
                                        });
                                    }
                                    let entries = crate::procfile::parse_project(shown.as_deref().unwrap_or_default());
                                    if entries.is_empty() {
                                        ui.label(ui::small_muted("It has no \"name: command\" lines."));
                                    }
                                    for e in entries {
                                        ui.label(RichText::new(format!("{}: {}", e.name, e.command)).monospace().size(12.0).color(ui::pal().text_muted));
                                    }
                                }
                                None => {
                                    ui.label(ui::muted("No Procfile in the folder."))
                                        .on_hover_text(crate::i18n::tr("A file named Procfile with lines like  worker: php artisan queue:work"));
                                }
                            }
                        });
                        ui.end_row();
                        let mut remove = None;
                        for (i, p) in ed.site.processes.iter_mut().enumerate() {
                            ui::form_label(ui, if i == 0 { crate::i18n::trs("Extra processes") } else { "" });
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut p.name).margin(ui::FIELD_MARGIN).desired_width(110.0).hint_text(crate::i18n::tr("name")),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut p.command)
                                        .margin(ui::FIELD_MARGIN)
                                        .desired_width(ui::fit(ui, 260.0))
                                        .hint_text(crate::i18n::tr("command")),
                                );
                                if ui::danger(ui, "Remove").clicked() {
                                    remove = Some(i);
                                }
                            });
                            ui.end_row();
                        }
                        if let Some(i) = remove {
                            ed.site.remove_process(i);
                        }
                        ui::form_label(ui, "Environment");
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut ed.site.env_mode, EnvMode::None, crate::i18n::tr("None"));
                            ui.radio_value(&mut ed.site.env_mode, EnvMode::Lines, crate::i18n::tr("Type them"));
                            ui.radio_value(&mut ed.site.env_mode, EnvMode::File, crate::i18n::tr("From a file"));
                        });
                        ui.end_row();
                        match ed.site.env_mode {
                            EnvMode::Lines => {
                                ui.label("");
                                ui.vertical(|ui| {
                                    ui.set_max_width(ui::fit(ui, 440.0));
                                    ui::code_box(ui, "env_lines", &mut ed.site.env_lines, 4, 160.0, true);
                                    ui.label(ui::small_muted("KEY=value, one per line"));
                                });
                                ui.end_row();
                            }
                            EnvMode::File => {
                                ui.label("");
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut ed.site.env_file)
                                            .margin(ui::FIELD_MARGIN)
                                            .desired_width(ui::fit_beside(ui, 360.0))
                                            .hint_text(crate::i18n::tr(".env file")),
                                    );
                                    if ui::secondary(ui, "Choose...").clicked() {
                                        if let Some(p) = rfd::FileDialog::new().set_directory(&ed.site.root).pick_file() {
                                            ed.site.env_file = p.display().to_string();
                                        }
                                    }
                                });
                                ui.end_row();
                            }
                            EnvMode::None => {}
                        }
                        ui::form_label(ui, "Start with Start all");
                        ui.horizontal(|ui| {
                            if ui::toggle(ui, ed.site.auto_start).clicked() {
                                ed.site.auto_start = !ed.site.auto_start;
                            }
                            ui.label(ui::muted("Its processes marked \"Start all\" below start with the services"));
                        });
                        ui.end_row();
                    });

                    // Each process: state, whether Start all starts it, its own Start/Stop and log.
                    let list = ed.site.run_list();
                    if !list.is_empty() {
                        ui.add_space(ui::S3);
                        ui::section(ui, "Run");
                        ui.add_space(ui::S1);
                        ui::table(
                            ui,
                            &[ui::col("Process", 2.2), ui::col("Command", 4.0), ui::col("Start all", 1.2).min_w(ui::SWITCH_COL_W), ui::col("", 2.0)],
                            list.len(),
                            44.0,
                            |ui, r, c| {
                                let (key, label, command) = &list[r];
                                let pid = running.get(key).copied();
                                let is_saved = saved_keys.contains(key);
                                match c {
                                    0 => {
                                        let h = if pid.is_some() { Health::On } else { Health::Off };
                                        let tip = match pid {
                                            Some(p) => format!("{} · PID {p}", crate::i18n::tr("Running")),
                                            None => crate::i18n::tr("Stopped"),
                                        };
                                        ui::dot_with_tip(ui, h, &tip);
                                        ui.add(egui::Label::new(RichText::new(label).family(ui::semibold())).truncate());
                                    }
                                    1 => {
                                        ui.add(egui::Label::new(RichText::new(command).monospace().size(12.0)).truncate());
                                    }
                                    2 => {
                                        let on = ed.site.starts_with_all(key);
                                        if ui::toggle(ui, on)
                                            .on_hover_text(if on {
                                                crate::i18n::trs("Starts with Start all")
                                            } else {
                                                crate::i18n::trs("Started by hand only")
                                            })
                                            .clicked()
                                        {
                                            ed.site.set_starts_with_all(key, !on);
                                            acts.push(Act::StartsWithAll(key.clone(), !on));
                                        }
                                    }
                                    _ => {
                                        // Right-aligned: added right to left.
                                        if is_saved && ui::secondary(ui, "Log").clicked() {
                                            acts.push(Act::Log(key.clone()));
                                        }
                                        if !is_saved {
                                            ui.label(ui::small_muted("Save to run it"));
                                        } else if pid.is_some() {
                                            if ui::secondary(ui, "Stop").clicked() {
                                                acts.push(Act::Stop(key.clone()));
                                            }
                                        } else if ui::secondary(ui, "Start").clicked() {
                                            acts.push(Act::Start(key.clone()));
                                        }
                                    }
                                }
                            },
                        );
                    }
                });

                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui::section(ui, "Scheduled tasks");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui::secondary(ui, "Add task").clicked() {
                                ed.site.cron.push(sites::CronTask { schedule: "* * * * *".into(), command: String::new(), enabled: true });
                            }
                            if ed.site.kind.uses_php() && ui::secondary(ui, "Add scheduler").clicked() {
                                ed.site.cron.push(sites::CronTask { schedule: "* * * * *".into(), command: "php artisan schedule:run".into(), enabled: true });
                            }
                            if ed.site.kind == SiteKind::WordPress && ui::secondary(ui, "Add WordPress cron").clicked() {
                                ed.site.cron.push(sites::CronTask { schedule: "*/5 * * * *".into(), command: "php wp-cron.php".into(), enabled: true });
                            }
                        });
                    });
                    ui.label(ui::muted("Commands run in the project folder on a cron schedule while Localwi is open."));
                    if ed.site.cron.is_empty() {
                        ui.label(ui::small_muted("No tasks."));
                    }
                    let mut remove = None;
                    for (i, t) in ed.site.cron.iter_mut().enumerate() {
                        ui.add_space(ui::S2);
                        ui.horizontal(|ui| {
                            if ui::toggle(ui, t.enabled).on_hover_text(crate::i18n::tr("On / off")).clicked() {
                                t.enabled = !t.enabled;
                            }
                            ui.add(egui::TextEdit::singleline(&mut t.schedule).margin(ui::FIELD_MARGIN).font(egui::TextStyle::Monospace).desired_width(130.0));
                            egui::ComboBox::from_id_salt(("cron_preset", i)).selected_text("Presets").width(110.0).show_ui(ui, |ui| {
                                for (label, expr) in crate::cron::PRESETS {
                                    if ui.selectable_label(false, label).clicked() {
                                        t.schedule = expr.to_string();
                                    }
                                }
                            });
                            ui.add(
                                egui::TextEdit::singleline(&mut t.command)
                                    .margin(ui::FIELD_MARGIN)
                                    .desired_width(ui::fit(ui, 300.0))
                                    .hint_text(crate::i18n::tr("command")),
                            );
                            if ui::danger(ui, "Remove").clicked() {
                                remove = Some(i);
                            }
                        });
                        let ok = crate::cron::parse(&t.schedule).is_ok();
                        let text = if ok {
                            crate::trf!("{when} · next: {next}", when = crate::cron::describe(&t.schedule), next = crate::cron::next_run_text(&t.schedule))
                        } else {
                            crate::cron::describe(&t.schedule)
                        };
                        ui.label(RichText::new(text).size(ui::T_SMALL).color(if ok { ui::pal().text_muted } else { ui::pal().danger }));
                    }
                    if let Some(i) = remove {
                        ed.site.cron.remove(i);
                    }
                });

                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui::section(ui, "Ports and SSL");
                    ui.add_space(ui::S2);
                    form_grid(ui, "site_ports", |ui| {
                        ui::form_label(ui, "Ports");
                        ui.horizontal(|ui| {
                            ui.radio_value(
                                &mut ed.site.custom_ports,
                                false,
                                crate::trf!("Same as the webservice ({port} / {ssl})", port = nginx.port, ssl = nginx.ssl_port),
                            );
                            ui.radio_value(&mut ed.site.custom_ports, true, crate::i18n::tr("Its own"));
                        });
                        ui.end_row();
                        if ed.site.custom_ports {
                            ui::form_label(ui, "HTTP / HTTPS");
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut ed.port_text).margin(ui::FIELD_MARGIN).desired_width(80.0).hint_text("80"));
                                ui.add(egui::TextEdit::singleline(&mut ed.ssl_port_text).margin(ui::FIELD_MARGIN).desired_width(80.0).hint_text("443"));
                            });
                            ui.end_row();
                        }
                        ui::form_label(ui, "SSL");
                        ui.horizontal(|ui| {
                            let follow = crate::trf!(
                                "Like the webservice ({state})",
                                state = if nginx.ssl_enabled { crate::i18n::tr("on") } else { crate::i18n::tr("off") }
                            );
                            ui.radio_value(&mut ed.site.ssl, SslMode::FollowNginx, follow);
                            ui.radio_value(&mut ed.site.ssl, SslMode::On, crate::i18n::tr("On"));
                            ui.radio_value(&mut ed.site.ssl, SslMode::Off, crate::i18n::tr("Off"));
                        });
                        ui.end_row();
                        if ed.site.ssl != SslMode::Off {
                            ui::form_label(ui, "Redirect to HTTPS");
                            ui.horizontal(|ui| {
                                if ui::toggle(ui, ed.site.https_redirect).clicked() {
                                    ed.site.https_redirect = !ed.site.https_redirect;
                                }
                                let note = if !ed.site.https_redirect {
                                    "http:// addresses open as they are."
                                } else if ed.site.ssl_on(settings) {
                                    "http:// addresses are sent to https:// (301)."
                                } else {
                                    crate::i18n::trs("Applies once SSL is on for the webservice.")
                                };
                                ui.label(ui::small_muted(note));
                            });
                            ui.end_row();
                            ui::form_label(ui, "Certificate");
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    if ui::secondary(ui, "Generate self-signed")
                                        .on_hover_text(crate::i18n::tr("Make a certificate for this project's address and aliases now, signed by the local CA"))
                                        .clicked()
                                    {
                                        gen_cert = true;
                                    }
                                    if ed.site.has_own_cert() && ui::secondary(ui, "Use the automatic one").clicked() {
                                        ed.site.cert.clear();
                                        ed.site.key.clear();
                                    }
                                });
                                let auto_note = if ed.site.has_own_cert() {
                                    crate::i18n::trs("Uses the files below.")
                                } else if settings.auto_ssl {
                                    crate::i18n::trs("Empty fields: Localwi makes one for its addresses on save and renews it when they change.")
                                } else {
                                    crate::i18n::trs("Empty fields: the install's default certificate (etc\\ssl\\localwi.crt).")
                                };
                                ui.label(ui::small_muted(auto_note));
                            });
                            ui.end_row();
                            for (label, val) in [(crate::i18n::trs("Certificate file"), &mut ed.site.cert), (crate::i18n::trs("Key file"), &mut ed.site.key)] {
                                ui::form_label(ui, label);
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(val)
                                            .margin(ui::FIELD_MARGIN)
                                            .desired_width(ui::fit_beside(ui, 360.0))
                                            .hint_text(crate::i18n::tr("Empty: automatic")),
                                    );
                                    if ui::secondary(ui, "Choose...").clicked() {
                                        if let Some(p) = rfd::FileDialog::new().pick_file() {
                                            *val = p.display().to_string();
                                        }
                                    }
                                });
                                ui.end_row();
                            }
                        }
                    });
                });

                if !ed.site.kind.is_proxy() {
                    ui.add_space(ui::S4);
                    ui::card(ui, |ui| {
                        ui::section(ui, "Rewrite rules");
                        ui.label(ui::muted("Filled from the webservice template; change them freely."));
                        ui.add_space(ui::S2);
                        ui::code_box(ui, "rewrite_text", &mut ed.rewrite_text, 6, 240.0, true);
                    });
                }

                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui::section(ui, "Reverse proxy");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui::secondary(ui, "Add rule").clicked() {
                                ed.site.proxies.push(ProxyRule { path: "/api/".into(), url: "http://127.0.0.1:8080".into() });
                            }
                        });
                    });
                    ui.label(ui::muted("Send a path of this project's address to another server."));
                    if ed.site.proxies.is_empty() {
                        ui.label(ui::small_muted("No rules."));
                    }
                    let mut remove: Option<usize> = None;
                    for (i, p) in ed.site.proxies.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut p.path).margin(ui::FIELD_MARGIN).desired_width(160.0).hint_text("/path"));
                            ui.label(ui::muted("to"));
                            ui.add(
                                egui::TextEdit::singleline(&mut p.url)
                                    .margin(ui::FIELD_MARGIN)
                                    .desired_width(ui::fit(ui, 300.0))
                                    .hint_text("http://127.0.0.1:port"),
                            );
                            if ui::danger(ui, "Remove").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        ed.site.proxies.remove(i);
                    }
                });

                let mut preview = ed.site.clone();
                preview.rewrite = Some(ed.rewrite_text.clone());
                if let Ok(p) = ed.app_port_text.trim().parse::<u16>() {
                    preview.app_port = p;
                }
                if let (Ok(a), Ok(b)) = (ed.port_text.trim().parse::<u16>(), ed.ssl_port_text.trim().parse::<u16>()) {
                    preview.port = a;
                    preview.ssl_port = b;
                }
                preview.custom_conf = None;

                ui.add_space(ui::S4);
                ui::card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui::section(ui, &crate::trf!("Webservice config ({kind})", kind = ed.site.webservice.label()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let was = ed.customize;
                            if ed.customize && ui::secondary(ui, "Reset to generated").clicked() {
                                ed.conf_text = sites::template(&preview, settings);
                            }
                            ui.label(ui::muted("Write it myself"));
                            if ui::toggle(ui, ed.customize).clicked() {
                                ed.customize = !ed.customize;
                            }
                            if ed.customize && !was {
                                ed.conf_text = sites::template(&preview, settings);
                            }
                        });
                    });
                    ui.label(ui::muted(if ed.customize {
                        crate::i18n::trs("Your own config replaces everything above.")
                    } else {
                        crate::i18n::trs("Generated from the settings above.")
                    }));
                    ui.add_space(ui::S2);
                    let mut shown = if ed.customize { ed.conf_text.clone() } else { sites::template(&preview, settings) };
                    ui::code_box(ui, "site_conf", &mut shown, 14, 420.0, ed.customize);
                    if ed.customize {
                        ed.conf_text = shown;
                    }
                    ui.add_space(ui::S2);
                    nginx_check_line(ui, ed, settings, all_sites, screenshot);
                });
                if let Some(i) = ed.editing {
                    ui.add_space(ui::S6);
                    ui::card(ui, |ui| {
                        ui::section(ui, "Danger zone");
                        ui.horizontal(|ui| {
                            ui.label(ui::muted("Removes the project from Localwi. Its folder and files stay where they are."));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui::danger(ui, "Delete project").clicked() {
                                    delete = Some(i);
                                }
                            });
                        });
                    });
                }
                ui.add_space(ui::S6);
            });

            if gen_cert {
                let name = ed.site.name.trim().to_string();
                if name.is_empty() || !ed.site.has_address() {
                    ed.error = Some(crate::i18n::trs("Give the project a name and an address first; the certificate is made for them.").into());
                } else {
                    let (crt, key) = crate::certs::project_files(&name);
                    match crate::certs::issue(&ed.site.cert_names(), &crt, &key) {
                        Ok(()) => {
                            ed.site.cert = crt.display().to_string();
                            ed.site.key = key.display().to_string();
                            ed.site.ssl = SslMode::On;
                            ed.error = None;
                            gen_note = Some(crate::trf!(
                                "Certificate made for {names}. Save the project to use it, and trust the local CA once (webservice page).",
                                names = ed.site.cert_names().join(", ")
                            ));
                        }
                        Err(e) => ed.error = Some(crate::trf!("Couldn't make the certificate: {e}", e)),
                    }
                }
            }

            if try_save {
                let mut site = editor_site(ed);
                let mut err = None;
                if site.kind.is_proxy() {
                    match parse_port(&ed.app_port_text) {
                        Ok(p) => site.app_port = p,
                        Err(e) => err = Some(e),
                    }
                }
                if site.custom_ports {
                    match (parse_port(&ed.port_text), parse_port(&ed.ssl_port_text)) {
                        (Ok(a), Ok(b)) => {
                            site.port = a;
                            site.ssl_port = b;
                        }
                        (Err(e), _) | (_, Err(e)) => err = Some(e),
                    }
                }
                match err {
                    Some(e) => ed.error = Some(e),
                    None => match site.validate(all_sites, ed.editing) {
                        // Nginx must accept the config first; until then the previous one stays.
                        Ok(()) => match sites::check_nginx(settings, &with_edited(all_sites, ed.editing, site.clone())) {
                            Ok(()) => save = Some((site, ed.editing)),
                            Err(e) => {
                                ed.error =
                                    Some(crate::trf!("Not saved: Nginx refuses this config, so the previous one stays in use. {why}", why = e.describe()))
                            }
                        },
                        Err(e) => ed.error = Some(e),
                    },
                }
            }
        }

        if let Some((url, folder)) = clone_req {
            self.start_clone(url, folder);
        }
        if docker_refresh {
            self.docker_read = true;
            crate::docker::refresh(&self.docker_ps, ui.ctx());
        }
        if let Some((site, idx)) = save {
            let name = site.name.clone();
            match idx {
                Some(i) => {
                    let old = self.sites[i].name.clone();
                    if old != site.name {
                        self.stop_project(&old);
                        self.stop_tunnel(&old);
                    }
                    self.sites[i] = site;
                }
                None => self.sites.push(site),
            }
            self.sites.sort_by_key(|s| s.name.to_lowercase());
            self.apply_sites(true);
            // Stay on the saved record so the side menu keeps it selected.
            if let Some(i) = self.sites.iter().position(|s| s.name == name) {
                self.open_editor_now(Some(i), None);
            }
        }
        if let Some(n) = gen_note {
            self.notify(n);
        }
        let idx = self.editor.as_ref().and_then(|e| e.editing);
        for a in acts {
            let Some(i) = idx.filter(|i| *i < self.sites.len()) else { break };
            let name = self.sites[i].name.clone();
            match a {
                Act::Open => services::open_url(&self.sites[i].url(&self.settings)),
                Act::Terminal => {
                    let root = self.sites[i].root.clone();
                    self.open_terminal_at(Path::new(&root), None);
                }
                Act::Logs => self.open_project_log(i),
                Act::Kill => self.ask_kill(crate::KillTarget::Project(i)),
                Act::StartProject => self.start_project(i, false),
                Act::StopProject => self.stop_project(&name),
                Act::Start(k) => self.start_project_proc(i, &k),
                Act::Stop(k) => self.stop_project_proc(&name, &k),
                Act::Share => self.share_project(i),
                Act::StopShare => self.stop_tunnel(&name),
                Act::InstallCloudflared => self.install_tool(crate::tools::Tool::Cloudflared),
                Act::GitFetch => self.git_action(i, false),
                Act::GitPull => self.git_action(i, true),
                Act::Log(k) => {
                    let path = sites::log_file(&self.sites[i], &k);
                    self.project_log = Some((format!("{name} · {k}"), LogView { text: read_log(&path), path }));
                }
                Act::StartsWithAll(k, on) => {
                    // Saved at once, like a service's "Start with Start all".
                    self.sites[i].set_starts_with_all(&k, on);
                    if let Err(e) = sites::save(&self.sites) {
                        self.notify_error(crate::trf!("Couldn't save the projects: {e}", e));
                    }
                }
            }
        }
        if let Some(i) = delete {
            self.confirm_delete = Some(i);
        }
        if cancel {
            self.close_editor();
        }
    }

    /// Preferences > Tools: helper programs, installed from their GitHub releases.
    fn tools_card(&mut self, ui: &mut egui::Ui) {
        let jobs = self.tool_jobs.lock().map(|j| j.clone()).unwrap_or_default();
        let checks = self.tool_checks.lock().map(|c| c.clone()).unwrap_or_default();
        let mut install: Option<crate::tools::Tool> = None;
        let mut remove: Option<crate::tools::Tool> = None;
        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui::section(ui, "Tools");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let text = if checks.checking { crate::i18n::trs("Checking GitHub...") } else { crate::i18n::trs("Check for updates") };
                    if ui::button(ui, text, ui::Kind::Secondary, !checks.checking).clicked() {
                        crate::tools::check_installed(&self.settings.root, &self.tool_checks, &self.ctx);
                    }
                });
            });
            ui.label(ui::muted("Downloaded from GitHub releases, verified by SHA-256 and kept in the install's bin folder."));
            ui.add_space(ui::S3);
            for t in crate::tools::ALL_TOOLS.into_iter().filter(|t| t.available()) {
                let installed = crate::tools::path(&self.settings.root, t).is_some();
                let ver = crate::tools::version(&self.settings.root, t);
                let latest = checks.latest.get(&t);
                let newer = matches!((latest, &ver), (Some(Ok(tag)), Some(v)) if crate::updater::is_newer(tag, v));
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(t.name()).strong());
                        ui.label(ui::small_muted(t.about()));
                        let mut state = match (installed, &ver) {
                            (true, Some(v)) => crate::trf!("Installed: {v}", v),
                            (true, None) => "Installed".to_string(),
                            (false, _) => "Not installed".to_string(),
                        };
                        if installed {
                            match latest {
                                Some(Err(e)) => state.push_str(&crate::trf!(" · Check failed: {e}", e)),
                                Some(Ok(tag)) if newer => state.push_str(&crate::trf!(" · Available: {tag}", tag)),
                                Some(Ok(_)) if ver.is_some() => state.push_str(&format!(" · {}", crate::i18n::tr("Up to date"))),
                                Some(Ok(tag)) => state.push_str(&crate::trf!(" · Installed version unknown; latest: {tag}", tag)),
                                None => {}
                            }
                        }
                        match jobs.get(&t) {
                            Some(crate::tools::State::Working(m)) => ui.label(RichText::new(m).color(ui::pal().warn).small()),
                            _ => ui.label(ui::small_muted(state)),
                        };
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let busy = matches!(jobs.get(&t), Some(crate::tools::State::Working(_)));
                        let text = if installed { crate::i18n::trs("Update") } else { crate::i18n::trs("Install") };
                        if (!installed || newer) && ui::button(ui, text, ui::Kind::Secondary, !busy).clicked() {
                            install = Some(t);
                        }
                        if installed && ui::button(ui, "Remove", ui::Kind::Danger, !busy).clicked() {
                            remove = Some(t);
                        }
                    });
                });
                ui.add_space(ui::S3);
            }
        });
        if let Some(t) = install {
            self.install_tool(t);
        }
        if let Some(t) = remove {
            self.confirm_remove_tool = Some(t);
        }
    }

    /// Database connection details to copy, and .env lines in Laravel style.
    fn connection_card(&mut self, ui: &mut egui::Ui, kind: ServiceKind) {
        let port = self.settings.services[&kind].port;
        let password = services::db_password_for(&self.settings, kind);
        let (user, scheme, env_conn): (Option<&str>, &str, Option<&str>) = match kind {
            ServiceKind::MySql => (Some("root"), "mysql", Some("mysql")),
            ServiceKind::PostgreSql => (Some("postgres"), "postgresql", Some("pgsql")),
            ServiceKind::MongoDb => (None, "mongodb", None),
            _ => (None, "redis", None),
        };
        let url = match (user, &password) {
            (Some(u), Some(pw)) => format!("{scheme}://{u}:{pw}@127.0.0.1:{port}"),
            (Some(u), None) => format!("{scheme}://{u}@127.0.0.1:{port}"),
            _ => format!("{scheme}://127.0.0.1:{port}"),
        };
        let env = env_conn.map(|c| {
            format!(
                "DB_CONNECTION={c}\nDB_HOST=127.0.0.1\nDB_PORT={port}\nDB_DATABASE=\nDB_USERNAME={}\nDB_PASSWORD={}\n",
                user.unwrap_or(""),
                password.as_deref().unwrap_or("")
            )
        });
        let show_id = egui::Id::new(("show_db_password", kind.def().key));
        let mut show = ui.data(|d| d.get_temp::<bool>(show_id).unwrap_or(false));
        let mut copied: Option<&str> = None;
        ui::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui::section(ui, "Connection");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(env) = &env {
                        if ui::secondary(ui, "Copy as .env")
                            .on_hover_text(crate::i18n::tr("DB_HOST, DB_PORT, DB_USERNAME... for a Laravel-style .env"))
                            .clicked()
                        {
                            ui.ctx().copy_text(env.clone());
                            copied = Some(crate::i18n::trs(".env lines copied."));
                        }
                    }
                    if ui::secondary(ui, "Copy URL").on_hover_text(if password.is_some() { crate::i18n::trs("With the password in it") } else { "" }).clicked()
                    {
                        ui.ctx().copy_text(url.clone());
                        copied = Some(crate::i18n::trs("Connection URL copied."));
                    }
                });
            });
            ui.add_space(ui::S2);
            // A "label  value  Copy" row; the message shown when copied.
            fn row(ui: &mut egui::Ui, label: &str, value: &str, msg: &'static str) -> Option<&'static str> {
                ui::form_label(ui, label);
                let mut copied = None;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(value).monospace());
                    if ui::secondary(ui, "Copy").clicked() {
                        ui.ctx().copy_text(value.to_string());
                        copied = Some(msg);
                    }
                });
                ui.end_row();
                copied
            }
            form_grid(ui, &format!("conn_{}", kind.def().key), |ui| {
                copied = copied.or(row(ui, crate::i18n::trs("Host"), "127.0.0.1", crate::i18n::trs("Host copied.")));
                copied = copied.or(row(ui, "Port", &port.to_string(), crate::i18n::trs("Port copied.")));
                match user {
                    Some(u) => copied = copied.or(row(ui, "User", u, crate::i18n::trs("User copied."))),
                    None => {
                        ui::form_label(ui, "User");
                        ui.label(ui::muted("None: any program on this computer can connect"));
                        ui.end_row();
                    }
                }
                if user.is_some() {
                    ui::form_label(ui, "Password");
                    ui.horizontal(|ui| match &password {
                        Some(pw) => {
                            let shown = if show { pw.clone() } else { "•".repeat(12) };
                            ui.label(RichText::new(shown).monospace());
                            if ui::secondary(ui, if show { crate::i18n::trs("Hide") } else { crate::i18n::trs("Show") }).clicked() {
                                show = !show;
                            }
                            if ui::secondary(ui, "Copy").clicked() {
                                ui.ctx().copy_text(pw.clone());
                                copied = Some(crate::i18n::trs("Password copied."));
                            }
                        }
                        None => {
                            ui.label(ui::muted("None (empty)"))
                                .on_hover_text(crate::i18n::tr("Turn on Preferences > Services > Passwords before installing a database to give it one"));
                        }
                    });
                    ui.end_row();
                }
            });
            if !self.installed(kind) {
                ui.label(ui::small_muted("Install a version below; these are the details it will use."));
            }
        });
        ui.data_mut(|d| d.insert_temp(show_id, show));
        if let Some(msg) = copied {
            self.notify(msg);
        }
    }

    /// Webservice page: per-project certificates and the local CA that signs them.
    pub(crate) fn certificates_card(&mut self, ui: &mut egui::Ui) {
        if self.ca_trusted.is_none() {
            self.ca_trusted = Some(crate::certs::ca_trusted());
        }
        let busy = matches!(self.trust_job.lock().map(|g| g.clone()), Ok(Some(None)));
        let done = self.trust_job.lock().ok().and_then(|mut g| if matches!(*g, Some(Some(_))) { g.take().flatten() } else { None });
        if let Some(r) = done {
            match r {
                Ok(()) => self.notify("Localwi's local CA is trusted. Restart the browser to pick it up."),
                Err(e) => self.notify_error(crate::trf!("The CA wasn't trusted: {e}", e)),
            }
            self.ca_trusted = Some(crate::certs::ca_trusted());
        }
        let (ca_crt, _) = crate::certs::ca_files();
        let has_ca = ca_crt.is_file();
        let mut auto = self.settings.auto_ssl;
        let (mut make_ca, mut trust, mut regen) = (false, false, false);
        ui::card(ui, |ui| {
            ui::section(ui, "Certificates (SSL)");
            ui.label(ui::muted("Self-signed certificates made on this computer, for https:// on your projects."));
            ui.add_space(ui::S2);
            form_grid(ui, "certs", |ui| {
                ui::form_label(ui, "Automatic");
                ui.horizontal(|ui| {
                    if ui::toggle(ui, auto).clicked() {
                        auto = !auto;
                    }
                    ui.label(ui::muted("Make one for each project with SSL and no files of its own"));
                });
                ui.end_row();
                ui::form_label(ui, "Local CA");
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        if !has_ca {
                            ui.label(ui::muted("Not made yet"));
                        } else if self.ca_trusted == Some(true) {
                            ui::dot(ui, Health::On);
                            ui.label(RichText::new(crate::i18n::tr("Trusted by this computer")).color(ui::pal().ok));
                        } else {
                            ui::dot(ui, Health::Off);
                            ui.label(ui::muted("Not trusted yet: browsers will warn"));
                        }
                    });
                    ui.horizontal(|ui| {
                        if !has_ca && ui::secondary(ui, "Make CA").clicked() {
                            make_ca = true;
                        }
                        if self.ca_trusted != Some(true) {
                            if busy {
                                ui::spinner(ui);
                                ui.label(ui::small_muted("Confirm in the system's dialog..."));
                            } else if ui::primary(ui, "Trust it")
                                .on_hover_text(crate::i18n::tr("Adds it to your trusted roots; the system asks you to confirm"))
                                .clicked()
                            {
                                trust = true;
                            }
                        }
                        if has_ca && ui::secondary(ui, "Renew all").on_hover_text(crate::i18n::tr("Make every automatic project certificate again")).clicked() {
                            regen = true;
                        }
                        if has_ca && ui::secondary(ui, "Open folder").clicked() {
                            services::open_target(&crate::certs::ssl_dir().display().to_string());
                        }
                    });
                });
                ui.end_row();
            });
        });
        if auto != self.settings.auto_ssl {
            self.settings.auto_ssl = auto;
            if let Some(d) = &mut self.prefs {
                d.auto_ssl = auto;
            }
            self.save_settings();
            self.apply_sites(false);
        }
        if make_ca {
            match crate::certs::create_ca() {
                Ok(()) => self.notify("Local CA made. Trust it so browsers accept your projects' certificates."),
                Err(e) => self.notify_error(crate::trf!("Couldn't make the CA: {e}", e)),
            }
            self.ca_trusted = None;
        }
        if trust {
            let job = self.trust_job.clone();
            let ctx = self.ctx.clone();
            if let Ok(mut g) = job.lock() {
                *g = Some(None);
            }
            std::thread::spawn(move || {
                let r = crate::certs::trust_ca();
                if let Ok(mut g) = job.lock() {
                    *g = Some(Some(r));
                }
                ctx.request_repaint();
            });
        }
        if regen {
            for s in &self.sites {
                let (c, _) = crate::certs::project_files(&s.name);
                let _ = std::fs::remove_file(c.with_extension("info"));
            }
            self.apply_sites(false);
            self.notify("Project certificates made again.");
        }
    }
}
