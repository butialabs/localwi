//! The app's look: near-black surfaces (after zerobyte.app), hairline borders, square bevelled
//! controls, a kiwi-green accent for actions and selection, green/amber/red only for state,
//! Geist type, 4 px spacing, corner brackets on cards, a hand cursor on everything clickable.
//! Dark and light palettes (`Palette`); colours are read through `pal()`, never as literals
//! outside this file.

use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Stroke, TextStyle, Vec2};

/// `DARK` or `LIGHT`; `pal()` is the one in use.
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub sidebar: Color32,
    pub surface: Color32,
    pub surface_alt: Color32,
    pub hover: Color32,
    pub active: Color32,
    /// Table row under the pointer.
    pub row_hover: Color32,
    pub field_bg: Color32,
    pub stripe: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    /// Secondary button border under the pointer.
    pub border_hover: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub disabled_text: Color32,
    /// Fills (buttons, switches), with `on_accent` text.
    pub accent: Color32,
    pub accent_hover: Color32,
    /// Text and marks on the background.
    pub accent_text: Color32,
    pub accent_soft: Color32,
    pub on_accent: Color32,
    pub selection: Color32,
    pub ok: Color32,
    pub ok_dot: Color32,
    pub warn: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub danger_hover: Color32,
    pub danger_line: Color32,
    pub notice_bg: Color32,
    pub off: Color32,
    pub switch_off: Color32,
    pub switch_off_hover: Color32,
    pub knob_off: Color32,
    /// Marks on a card's corners.
    pub bracket: Color32,
    /// Shadow darkness under windows and menus (0-255).
    pub shadow_window: u8,
    pub shadow_popup: u8,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// #0a0a0a background, #131313 / #171717 surfaces, #262626 borders, #fafafa text, #a1a1a1
/// secondary, #00c950 / #f0b100 / #fb2c36 states. Fills use `accent` with white text (5.4:1);
/// text on the background uses `accent_text` (8.3:1).
pub const DARK: Palette = Palette {
    bg: rgb(0x0a0a0a),
    sidebar: rgb(0x111111),
    surface: rgb(0x131313),
    surface_alt: rgb(0x171717),
    hover: rgb(0x1f1f1f),
    active: rgb(0x262626),
    row_hover: rgb(0x181818),
    field_bg: rgb(0x0e0e0e),
    stripe: rgb(0x101010),
    border: rgb(0x262626),
    border_strong: rgb(0x3a3a3a),
    border_hover: rgb(0x515151),
    text: rgb(0xfafafa),
    text_muted: rgb(0xa1a1a1), // 7.9:1 on #0a0a0a
    disabled_text: rgb(0x5f5f5f),
    accent: rgb(0x4a7c1c),
    accent_hover: rgb(0x589222),
    accent_text: rgb(0x8fc744),
    accent_soft: rgb(0x16210d),
    on_accent: rgb(0xffffff),
    selection: rgb(0x2c4512),
    ok: rgb(0x2ed573),
    ok_dot: rgb(0x00c950),
    warn: rgb(0xf0b100),
    danger: rgb(0xff5a63),
    danger_soft: rgb(0x2a1012),
    danger_hover: rgb(0x3a1417),
    danger_line: rgb(0x5c1f24),
    notice_bg: rgb(0x151515),
    off: rgb(0x5a5a5a),
    switch_off: rgb(0x2a2a2a),
    switch_off_hover: rgb(0x333333),
    knob_off: rgb(0x9a9a9a),
    bracket: rgb(0x5a5a5a),
    shadow_window: 140,
    shadow_popup: 120,
};

/// Off-white background, white surfaces, the same kiwi fills, state colours dark enough for
/// text on white (`palettes_are_readable` holds both palettes to 4.5:1).
pub const LIGHT: Palette = Palette {
    bg: rgb(0xfafafa),
    sidebar: rgb(0xf1f1f0),
    surface: rgb(0xffffff),
    surface_alt: rgb(0xf4f4f3),
    hover: rgb(0xeaeae9),
    active: rgb(0xdededd),
    row_hover: rgb(0xf7f7f6),
    field_bg: rgb(0xffffff),
    stripe: rgb(0xf6f6f5),
    border: rgb(0xe2e2e0),
    border_strong: rgb(0xc8c8c6),
    border_hover: rgb(0xa3a3a1),
    text: rgb(0x171717),
    text_muted: rgb(0x5c5c5c),
    disabled_text: rgb(0xa3a3a3),
    accent: rgb(0x4a7c1c),
    accent_hover: rgb(0x3f6b17),
    accent_text: rgb(0x3d6a14),
    accent_soft: rgb(0xe8f2da),
    on_accent: rgb(0xffffff),
    selection: rgb(0xd3e8b8),
    ok: rgb(0x137738),
    ok_dot: rgb(0x00a544),
    warn: rgb(0x92590a),
    danger: rgb(0xc62232),
    danger_soft: rgb(0xfdeced),
    danger_hover: rgb(0xfbdcdf),
    danger_line: rgb(0xefb0b6),
    notice_bg: rgb(0xffffff),
    off: rgb(0x9a9a9a),
    switch_off: rgb(0xd4d4d2),
    switch_off_hover: rgb(0xc4c4c2),
    knob_off: rgb(0xffffff),
    bracket: rgb(0xa8a8a6),
    shadow_window: 46,
    shadow_popup: 34,
};

/// See `sync`.
static LIGHT_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn pal() -> &'static Palette {
    if LIGHT_ON.load(std::sync::atomic::Ordering::Relaxed) {
        &LIGHT
    } else {
        &DARK
    }
}

/// As stored (`Theme=` in localwi.ini) and shown in Preferences.
pub const THEMES: [(&str, &str); 3] = [("auto", crate::i18n::mark("Automatic")), ("light", crate::i18n::mark("Light")), ("dark", crate::i18n::mark("Dark"))];

/// "light", "dark", or anything else to follow the system.
pub fn apply_theme(ctx: &egui::Context, choice: &str) {
    let (pref, window) = match choice {
        "light" => (egui::ThemePreference::Light, egui::SystemTheme::Light),
        "dark" => (egui::ThemePreference::Dark, egui::SystemTheme::Dark),
        _ => (egui::ThemePreference::System, egui::SystemTheme::SystemDefault),
    };
    ctx.set_theme(pref);
    // The title bar follows where the system draws it in two colours.
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(window));
    sync(ctx);
}

/// Point `pal()` at the palette egui shows now. Runs every frame, so following the system
/// switches by itself.
pub fn sync(ctx: &egui::Context) {
    LIGHT_ON.store(ctx.theme() == egui::Theme::Light, std::sync::atomic::Ordering::Relaxed);
}

/// Buttons, text fields and drop-downs.
pub const CONTROL_H: f32 = 36.0;
/// Text field margin, so fields are as tall as buttons.
pub const FIELD_MARGIN: Margin = Margin { left: 10, right: 10, top: 9, bottom: 9 };
/// Horizontal padding of button text.
pub const BUTTON_PAD_X: f32 = 18.0;
/// Bevel of buttons and switches (about 3 screen pixels).
pub const BEVEL: f32 = 1.5;
pub const BUTTON_MIN_W: f32 = 96.0;
pub const ROW_H: f32 = 52.0;

// Spacing scale (4 px base).
pub const S1: f32 = 4.0;
pub const S2: f32 = 8.0;
pub const S3: f32 = 12.0;
pub const S4: f32 = 16.0;
pub const S6: f32 = 24.0;

// Type scale (about 1.2 between steps).
pub const T_SMALL: f32 = 12.5;
pub const T_BODY: f32 = 14.0;
pub const T_LABEL: f32 = 15.0;
pub const T_SECTION: f32 = 16.5;
pub const T_TITLE: f32 = 21.0;

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

const GEIST_REGULAR: &[u8] = include_bytes!("../assets/fonts/Geist-Regular.ttf");
const GEIST_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Geist-SemiBold.ttf");

/// Geist (bundled, OFL, assets/fonts/OFL.txt) with Segoe UI for letters Geist lacks.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::path::PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into())).join("Fonts");
    let base: Vec<String> = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut regular = vec!["geist".to_string()];
    let mut semi = vec!["geist-semibold".to_string()];
    fonts.font_data.insert("geist".into(), Arc::new(egui::FontData::from_static(GEIST_REGULAR)));
    fonts.font_data.insert("geist-semibold".into(), Arc::new(egui::FontData::from_static(GEIST_SEMIBOLD)));
    if let Ok(r) = std::fs::read(dir.join("segoeui.ttf")) {
        fonts.font_data.insert("segoe".into(), Arc::new(egui::FontData::from_owned(r)));
        regular.push("segoe".into());
        semi.push("segoe".into());
    }
    fonts.font_data.insert("phosphor".into(), Arc::new(egui_phosphor::Variant::Regular.font_data()));
    regular.push("phosphor".into());
    semi.push("phosphor".into());
    regular.extend(base.iter().cloned());
    semi.extend(base);
    fonts.families.insert(FontFamily::Proportional, regular);
    fonts.families.insert(semibold(), semi);
    ctx.set_fonts(fonts);
}

/// The app's style for one palette.
fn style_for(mut style: egui::Style, p: &Palette, light: bool) -> egui::Style {
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(T_SMALL)),
        (TextStyle::Body, FontId::proportional(T_BODY)),
        (TextStyle::Button, FontId::proportional(T_BODY)),
        (TextStyle::Heading, FontId::new(T_TITLE, semibold())),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    let mut v = if light { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.window_corner_radius = CornerRadius::same(4);
    v.window_shadow = egui::epaint::Shadow { offset: [0, 18], blur: 40, spread: 0, color: Color32::from_black_alpha(p.shadow_window) };
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 8], blur: 20, spread: 0, color: Color32::from_black_alpha(p.shadow_popup) };
    v.extreme_bg_color = p.field_bg; // text fields
    v.code_bg_color = p.surface;
    v.faint_bg_color = p.stripe; // striped rows
                                 // Body text comes from the widget colours, so hint text in empty fields stays faint.
    v.override_text_color = None;
    v.hyperlink_color = p.accent_text;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.danger;
    v.selection.bg_fill = p.selection;
    v.selection.stroke = Stroke::new(1.0_f32, p.accent_text);
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    v.text_cursor.stroke = Stroke::new(1.5_f32, p.accent_text);
    let r = CornerRadius::same(2);
    v.widgets.noninteractive.bg_fill = p.surface;
    v.widgets.noninteractive.weak_bg_fill = p.surface;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.noninteractive.corner_radius = r;
    v.widgets.inactive.bg_fill = p.surface_alt;
    v.widgets.inactive.weak_bg_fill = p.surface_alt;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.inactive.corner_radius = r;
    v.widgets.hovered.bg_fill = p.hover;
    v.widgets.hovered.weak_bg_fill = p.hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border_strong);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.hovered.corner_radius = r;
    v.widgets.hovered.expansion = 0.0;
    v.widgets.active.bg_fill = p.active;
    v.widgets.active.weak_bg_fill = p.active;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent_text);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text);
    v.widgets.active.corner_radius = r;
    v.widgets.active.expansion = 0.0;
    v.widgets.open = v.widgets.active;
    style.visuals = v;
    style.spacing.item_spacing = Vec2::new(S2, S2);
    style.spacing.button_padding = Vec2::new(S4, 8.0);
    // One height for every control.
    style.spacing.interact_size = Vec2::new(40.0, CONTROL_H);
    style.spacing.combo_width = 220.0;
    style.spacing.text_edit_width = 280.0;
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(6);
    style.spacing.icon_width = 16.0;
    style.spacing.icon_spacing = 6.0;
    style.interaction.selectable_labels = false;
    // Text wraps to the room it has, also in rows (egui's default is one long line, which let a
    // long message widen the page). Table cells truncate; buttons and links stay on one line.
    style.wrap_mode = Some(egui::TextWrapMode::Wrap);
    // Scrollbars take their own space. The handle uses the text colour at 70% (the widget fill
    // is invisible on the track), brighter while dragged. egui only applies handle opacity to
    // floating bars, so these are floating bars sized like solid ones (see `scroll_room`).
    let mut scroll = egui::style::ScrollStyle::solid();
    scroll.bar_width = 8.0;
    scroll.foreground_color = true;
    scroll.floating = true;
    scroll.floating_width = scroll.bar_width;
    scroll.bar_outer_margin = 4.0;
    scroll_room(&mut scroll);
    scroll.dormant_background_opacity = 1.0;
    scroll.active_background_opacity = 1.0;
    scroll.interact_background_opacity = 1.0;
    scroll.dormant_handle_opacity = 0.7;
    scroll.active_handle_opacity = 0.7;
    scroll.interact_handle_opacity = 0.85;
    style.spacing.scroll = scroll;
    style
}

/// Fonts and both styles; `apply_theme` picks one. Until then egui follows the system.
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    let base = (*ctx.style()).clone();
    ctx.set_style_of(egui::Theme::Dark, style_for(base.clone(), &DARK, false));
    ctx.set_style_of(egui::Theme::Light, style_for(base, &LIGHT, true));
}

/// egui gives the hand cursor only to its own Button. After each frame, show it over any
/// enabled clickable widget unless something chose another cursor (I-beam, resize arrows).
pub fn pointer_on_clickables(ctx: &egui::Context) {
    if ctx.output(|o| o.cursor_icon) != egui::CursorIcon::Default {
        return;
    }
    let screen = ctx.screen_rect().area();
    let hovered: Vec<egui::Id> = ctx.interaction_snapshot(|s| s.hovered.iter().copied().collect());
    let clickable = hovered.into_iter().any(|id| {
        ctx.read_response(id).is_some_and(|r| {
            // A modal's backdrop takes clicks but isn't a control.
            r.enabled() && r.sense.senses_click() && r.rect.area() < screen * 0.5
        })
    });
    if clickable {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

/// Make a floating bar take the room a solid one would (margins plus width).
fn scroll_room(s: &mut egui::style::ScrollStyle) {
    s.floating_allocated_width = (s.bar_inner_margin + s.bar_width + s.bar_outer_margin).max(0.0);
}

/// The central panel's right margin, where the page scrollbar sits.
pub const PAGE_MARGIN_RIGHT: f32 = 32.0;

/// Page content ends where the header ends; the scrollbar sits at the window's right edge.
pub fn page_scroll<R>(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        let base = ui.spacing().scroll;
        let s = &mut ui.spacing_mut().scroll;
        // Bar pushed into the page margin; content keeps the full width.
        s.bar_outer_margin = -PAGE_MARGIN_RIGHT;
        s.bar_inner_margin = PAGE_MARGIN_RIGHT - s.bar_width;
        scroll_room(s);
        egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Nested scroll areas keep the normal bar.
                ui.spacing_mut().scroll = base;
                add(ui)
            })
            .inner
    })
    .inner
}

/// At the window's minimum width (1120, see main.rs) the page gets 528
/// (1120 − 244 − 280 − borders − 2×32), so this stays below it: no scrollbar at minimum size.
pub const MIN_PAGE_W: f32 = 520.0;

/// The whole page. If the window is narrower than `MIN_PAGE_W` (Snap, scaling on a small
/// screen), the page keeps that width and scrolls horizontally instead of being squeezed.
pub fn page_frame<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    if ui.available_width() >= MIN_PAGE_W {
        return add(ui);
    }
    egui::ScrollArea::horizontal()
        .id_salt("page_h")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Fixed width: tables and headers read `available_width()`.
            ui.set_width(MIN_PAGE_W);
            add(ui)
        })
        .inner
}

/// Left content (a path, a picker) and buttons on the right. The buttons keep their size; the
/// left side gets the rest (from last frame) and truncates, so the row never widens the page.
pub fn toolbar(ui: &mut egui::Ui, id: &str, left: impl FnOnce(&mut egui::Ui), right: impl FnOnce(&mut egui::Ui)) {
    let mem = ui.id().with(("toolbar", id));
    let right_w: f32 = ui.data(|d| d.get_temp(mem)).unwrap_or(0.0);
    ui.horizontal(|ui| {
        let room = (ui.available_width() - right_w - S2).max(0.0);
        ui.allocate_ui_with_layout(Vec2::new(room, CONTROL_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_max_width(room);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            left(ui);
        });
        let used = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right).response.rect.width();
        if (used - right_w).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(mem, used));
            ui.ctx().request_repaint();
        }
    });
}

/// `want`, capped at the room left on the line.
pub fn fit(ui: &egui::Ui, want: f32) -> f32 {
    want.min(ui.available_width() - 2.0).max(80.0)
}

/// Leaves room for a button after it ("Choose...").
pub fn fit_beside(ui: &egui::Ui, want: f32) -> f32 {
    want.min(ui.available_width() - BUTTON_MIN_W - 2.0 * S2 - 24.0).max(80.0)
}

pub fn title(ui: &mut egui::Ui, text: &str) {
    let text = &crate::i18n::tr(text);
    ui.label(RichText::new(text).size(T_TITLE).family(semibold()));
}

pub fn section(ui: &mut egui::Ui, text: &str) {
    let text = &crate::i18n::tr(text);
    ui.label(RichText::new(text).size(T_SECTION).family(semibold()));
}

pub fn modal(ctx: &egui::Context, id: &str) -> egui::Modal {
    egui::Modal::new(egui::Id::new(id)).frame(egui::Frame::window(&ctx.style()).inner_margin(Margin::same(S6 as i8)))
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(crate::i18n::tr(&text.into())).color(pal().text_muted)
}

pub fn small_muted(text: impl Into<String>) -> RichText {
    RichText::new(crate::i18n::tr(&text.into())).size(T_SMALL).color(pal().text_muted)
}

/// About one text line tall; egui's `ui.spinner()` uses the control height (36 px).
pub fn spinner(ui: &mut egui::Ui) -> egui::Response {
    ui.add(egui::Spinner::new().size(14.0))
}

/// Spinner plus a muted label truncated to fit (full text on hover).
pub fn busy_label(ui: &mut egui::Ui, text: impl Into<String>) {
    let text = crate::i18n::tr(&text.into());
    spinner(ui);
    ui.add(egui::Label::new(RichText::new(text).color(pal().text_muted)).truncate());
}

/// Up to `rows` lines, then an ellipsis (full text on hover). For table cells.
pub fn lines(ui: &mut egui::Ui, text: impl Into<RichText>, rows: usize) -> egui::Response {
    let mut job = egui::text::LayoutJob::default();
    text.into().append_to(&mut job, ui.style(), egui::FontSelection::Default, egui::Align::Center);
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = false;
    job.wrap.overflow_character = Some('\u{2026}');
    ui.add(egui::Label::new(job).wrap())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Primary,
    Secondary,
    Danger,
}

/// The eight corners of a rectangle with corners cut by `b`.
pub fn bevel_points(r: egui::Rect, b: f32) -> Vec<egui::Pos2> {
    vec![
        egui::pos2(r.left() + b, r.top()),
        egui::pos2(r.right() - b, r.top()),
        egui::pos2(r.right(), r.top() + b),
        egui::pos2(r.right(), r.bottom() - b),
        egui::pos2(r.right() - b, r.bottom()),
        egui::pos2(r.left() + b, r.bottom()),
        egui::pos2(r.left(), r.bottom() - b),
        egui::pos2(r.left(), r.top() + b),
    ]
}

/// CONTROL_H tall, at least BUTTON_MIN_W wide, bevelled corners.
pub fn button(ui: &mut egui::Ui, text: &str, kind: Kind, enabled: bool) -> egui::Response {
    let family = if kind == Kind::Primary { semibold() } else { FontFamily::Proportional };
    let text = &crate::i18n::tr(text);
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::new(T_BODY, family), pal().text);
    let w = (galley.size().x + 2.0 * BUTTON_PAD_X).max(BUTTON_MIN_W);
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, CONTROL_H), sense);
    let hot = enabled && resp.hovered();
    let down = enabled && resp.is_pointer_button_down_on();
    let (fill, line, fg) = match kind {
        Kind::Primary => (
            if down {
                pal().accent
            } else if hot {
                pal().accent_hover
            } else {
                pal().accent
            },
            if hot { pal().accent_text } else { pal().accent_hover },
            pal().on_accent,
        ),
        Kind::Secondary => (
            if down {
                pal().active
            } else if hot {
                pal().hover
            } else {
                pal().surface_alt
            },
            if hot { pal().border_hover } else { pal().border_strong },
            pal().text,
        ),
        Kind::Danger => (if hot { pal().danger_hover } else { pal().danger_soft }, if hot { pal().danger } else { pal().danger_line }, pal().danger),
    };
    let (fill, line, fg) = if enabled { (fill, line, fg) } else { (pal().surface, pal().border, pal().disabled_text) };
    let p = ui.painter();
    p.add(egui::Shape::convex_polygon(bevel_points(rect.shrink(0.5), BEVEL), fill, Stroke::new(1.0_f32, line)));
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        FontId::new(T_BODY, if kind == Kind::Primary { semibold() } else { FontFamily::Proportional }),
        fg,
    );
    resp
}

/// A page's or form's main action.
pub fn primary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    button(ui, text, Kind::Primary, true)
}

pub fn secondary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    button(ui, text, Kind::Secondary, true)
}

pub fn danger(ui: &mut egui::Ui, text: &str) -> egui::Response {
    button(ui, text, Kind::Danger, true)
}

pub fn search(ui: &mut egui::Ui, value: &mut String, hint: &str, width: f32) -> egui::Response {
    ui.add(egui::TextEdit::singleline(value).hint_text(crate::i18n::tr(hint)).desired_width(width).margin(FIELD_MARGIN))
}

pub fn project_combo<'a>(ui: &mut egui::Ui, id: &str, selected: &mut Option<String>, names: impl Iterator<Item = &'a str>) {
    ui.label(muted("Project"));
    let all = crate::i18n::tr("All projects");
    egui::ComboBox::from_id_salt(id).selected_text(selected.as_deref().unwrap_or(&all)).show_ui(ui, |ui| {
        ui.selectable_value(selected, None, all);
        for name in names {
            ui.selectable_value(selected, Some(name.to_owned()), name);
        }
    });
}

/// Tabs underlined on the line that separates them from the content.
pub fn tab_bar<T: PartialEq + Copy>(ui: &mut egui::Ui, current: &mut T, items: &[(T, &str)]) {
    let w = ui.available_width();
    let h = 40.0;
    let (bar, _) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::hover());
    let line_y = bar.bottom() - 0.5;
    ui.painter().line_segment([egui::pos2(bar.left(), line_y), egui::pos2(bar.right(), line_y)], Stroke::new(1.0_f32, pal().border));
    let mut x = bar.left();
    for (i, (t, label)) in items.iter().enumerate() {
        let sel = *current == *t;
        let font = FontId::new(T_LABEL, if sel { semibold() } else { FontFamily::Proportional });
        let label = &crate::i18n::tr(label);
        let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), pal().text);
        let tw = galley.size().x + 2.0 * S3;
        let r = egui::Rect::from_min_size(egui::pos2(x, bar.top()), Vec2::new(tw, h));
        let resp = ui.interact(r, ui.id().with(("tab", i)), egui::Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, sel, label));
        if resp.has_focus() {
            ui.painter().rect_stroke(r.shrink(2.0), 2.0, Stroke::new(1.5_f32, pal().accent_text), egui::StrokeKind::Inside);
        }
        let color = if sel || resp.hovered() || resp.has_focus() { pal().text } else { pal().text_muted };
        ui.painter().text(egui::pos2(r.center().x, r.center().y - 2.0), egui::Align2::CENTER_CENTER, label, font, color);
        if sel {
            // The underline sits on the divider.
            ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(r.left(), line_y - 1.5), egui::pos2(r.right(), line_y + 0.5)), 0.0, pal().accent_text);
        } else if resp.hovered() {
            ui.painter().line_segment([egui::pos2(r.left(), line_y), egui::pos2(r.right(), line_y)], Stroke::new(1.0_f32, pal().border_strong));
        }
        if resp.clicked() {
            *current = *t;
        }
        x += tw + S1;
    }
    ui.add_space(S4);
}

/// Title, share of the width, minimum width.
pub struct Col<'a> {
    pub title: &'a str,
    pub weight: f32,
    pub min: f32,
}

pub fn col(title: &str, weight: f32) -> Col<'_> {
    Col { title, weight, min: 0.0 }
}

impl Col<'_> {
    /// Content width plus padding, e.g. for a switch.
    pub fn min_w(mut self, min: f32) -> Self {
        self.min = min;
        self
    }
}

pub const SWITCH_COL_W: f32 = 64.0;

/// Split `width` by weight; a column below its minimum is fixed at it and the rest share the remainder.
fn column_widths(width: f32, weights: &[f32], mins: &[f32]) -> Vec<f32> {
    let mut fixed: Vec<Option<f32>> = vec![None; weights.len()];
    loop {
        let left = width - fixed.iter().flatten().sum::<f32>();
        let total: f32 = weights.iter().zip(&fixed).filter(|(_, f)| f.is_none()).map(|(w, _)| *w).sum::<f32>().max(0.001);
        let mut changed = false;
        for i in 0..weights.len() {
            if fixed[i].is_none() && left * weights[i] / total < mins[i] {
                fixed[i] = Some(mins[i]);
                changed = true;
            }
        }
        if !changed {
            return (0..weights.len()).map(|i| fixed[i].unwrap_or((left * weights[i] / total).max(0.0))).collect();
        }
    }
}

/// Full-width framed table: raised header, hairline separators, hover highlight, centred cells.
/// `cell(ui, row, column)` draws one cell.
pub fn table(ui: &mut egui::Ui, cols: &[Col], rows: usize, row_h: f32, cell: impl FnMut(&mut egui::Ui, usize, usize)) {
    table_inner(ui, cols, rows, row_h, None, cell);
}

#[derive(Clone, Copy)]
pub struct HeadPick<'a> {
    pub ticked: usize,
    pub total: usize,
    pub label: &'a str,
}

impl<'a> HeadPick<'a> {
    pub fn of<T: Eq + std::hash::Hash>(picks: &std::collections::HashSet<T>, keys: &[T], label: &'a str) -> Self {
        HeadPick { ticked: keys.iter().filter(|k| picks.contains(*k)).count(), total: keys.len(), label }
    }
}

pub fn pick_table(ui: &mut egui::Ui, cols: &[Col], rows: usize, row_h: f32, head: HeadPick, cell: impl FnMut(&mut egui::Ui, usize, usize)) -> bool {
    table_inner(ui, cols, rows, row_h, Some(head), cell)
}

/// Header box clicked: all of `keys` ticked becomes none; anything less becomes all.
pub fn toggle_all<T: Eq + std::hash::Hash + Clone>(picks: &mut std::collections::HashSet<T>, keys: &[T]) {
    if keys.iter().all(|k| picks.contains(k)) {
        for k in keys {
            picks.remove(k);
        }
    } else {
        picks.extend(keys.iter().cloned());
    }
}

fn table_inner(ui: &mut egui::Ui, cols: &[Col], rows: usize, row_h: f32, head: Option<HeadPick>, mut cell: impl FnMut(&mut egui::Ui, usize, usize)) -> bool {
    let mut head_clicked = false;
    egui::Frame::default().fill(pal().surface).stroke(Stroke::new(1.0_f32, pal().border)).corner_radius(2.0).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width();
        // The untitled last column holds actions and gets at least last frame's button width
        // (per table), so buttons never clip; minimum-width columns keep theirs; the rest share by weight.
        let actions = cols.last().is_some_and(|c| c.title.is_empty());
        let mem_id = egui::Id::new(("table-actions", cols.iter().map(|c| (c.title, c.weight.to_bits())).collect::<Vec<_>>()));
        let need = if actions { ui.data(|d| d.get_temp::<f32>(mem_id)).unwrap_or(0.0) } else { 0.0 };
        let mut mins: Vec<f32> = cols.iter().map(|c| c.min).collect();
        if let Some(m) = mins.last_mut().filter(|_| actions) {
            *m = m.max((need + 2.0 * S3).min(width * 0.6));
        }
        let weights: Vec<f32> = cols.iter().map(|c| c.weight).collect();
        let ws = column_widths(width, &weights, &mins);
        let xs: Vec<(f32, f32)> = {
            let mut x = 0.0;
            ws.iter()
                .map(|&w| {
                    let r = (x, w);
                    x += w;
                    r
                })
                .collect()
        };
        let mut used_actions: f32 = 0.0;
        let (hr, _) = ui.allocate_exact_size(Vec2::new(width, 36.0), egui::Sense::hover());
        ui.painter().rect_filled(hr, 0.0, pal().surface_alt);
        ui.painter().line_segment([hr.left_bottom(), hr.right_bottom()], Stroke::new(1.0_f32, pal().border));
        if let (Some(h), Some((x, w))) = (head, xs.first()) {
            let r = egui::Rect::from_min_size(egui::pos2(hr.left() + x + S3, hr.top()), Vec2::new((w - 2.0 * S3).max(10.0), hr.height()));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)).id_salt("head-pick"));
            let all = h.total > 0 && h.ticked == h.total;
            let mut on = all;
            let label = crate::i18n::tr(h.label);
            let resp = child
                .add_enabled(h.total > 0, egui::Checkbox::new(&mut on, "").indeterminate(h.ticked > 0 && !all))
                .on_hover_text(&label)
                .on_disabled_hover_text(crate::i18n::tr("Nothing here can be selected."));
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, h.total > 0, all, &label));
            head_clicked = resp.clicked();
        }
        for (ci, (c, (x, w))) in cols.iter().zip(&xs).enumerate() {
            if head.is_some() && ci == 0 {
                continue;
            }
            // Each title stays inside its column.
            let clip = egui::Rect::from_min_size(egui::pos2(hr.left() + x, hr.top()), Vec2::new(w - S1, hr.height()));
            ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).text(
                egui::pos2(hr.left() + x + S3, hr.center().y),
                egui::Align2::LEFT_CENTER,
                crate::i18n::tr(c.title).to_uppercase(),
                FontId::new(11.5, semibold()),
                pal().text_muted,
            );
        }
        for r in 0..rows {
            let (rr, resp) = ui.allocate_exact_size(Vec2::new(width, row_h), egui::Sense::hover());
            if resp.hovered() {
                ui.painter().rect_filled(rr, 0.0, pal().row_hover);
            }
            if r + 1 < rows {
                ui.painter().line_segment([rr.left_bottom(), rr.right_bottom()], Stroke::new(1.0_f32, pal().border));
            }
            for (ci, (x, w)) in xs.iter().enumerate() {
                let cr = egui::Rect::from_min_size(egui::pos2(rr.left() + x + S3, rr.top()), Vec2::new((w - 2.0 * S3).max(10.0), row_h));
                // Actions column: right-aligned so buttons never clip.
                let is_actions = actions && ci + 1 == cols.len();
                let layout = if is_actions { egui::Layout::right_to_left(egui::Align::Center) } else { egui::Layout::left_to_right(egui::Align::Center) };
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cr).layout(layout).id_salt(("cell", r, ci)));
                child.set_clip_rect(cr.intersect(ui.clip_rect()));
                child.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                cell(&mut child, r, ci);
                if is_actions {
                    used_actions = used_actions.max(child.min_rect().width());
                }
            }
        }
        if actions && (used_actions - need).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(mem_id, used_actions));
            ui.ctx().request_repaint();
        }
    });
    head_clicked
}

/// On/off switch that takes its own layout space.
pub fn toggle(ui: &mut egui::Ui, on: bool) -> egui::Response {
    // Its own click id, not the next widget's (the label beside it would reuse it).
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(34.0, 19.0), egui::Sense::click());
    toggle_at(ui, rect, resp.id, on)
}

/// The same switch at a given place, without moving the layout.
pub fn toggle_at(ui: &mut egui::Ui, rect: egui::Rect, id: egui::Id, on: bool) -> egui::Response {
    let resp = ui.interact(rect, id, egui::Sense::click());
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.expand(3.0), 3.0, Stroke::new(1.5_f32, pal().accent_text), egui::StrokeKind::Outside);
    }
    let t = ui.ctx().animate_bool_with_time(id, on, 0.15);
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
    let off = pal().switch_off;
    let mut bg = Color32::from_rgb(mix(off.r(), pal().accent.r()), mix(off.g(), pal().accent.g()), mix(off.b(), pal().accent.b()));
    // Squarer, to match the controls.
    if resp.hovered() {
        bg = if on { pal().accent_hover } else { pal().switch_off_hover };
    }
    let knob_off = pal().knob_off;
    let knob = Color32::from_rgb(mix(knob_off.r(), 0xff), mix(knob_off.g(), 0xff), mix(knob_off.b(), 0xff));
    let p = ui.painter();
    p.add(egui::Shape::convex_polygon(bevel_points(rect, BEVEL), bg, Stroke::new(1.0_f32, if on { pal().accent_hover } else { pal().border_strong })));
    let x = egui::lerp((rect.left() + 9.5)..=(rect.right() - 9.5), t);
    let knob_r = egui::Rect::from_center_size(egui::pos2(x, rect.center().y), Vec2::splat(12.0));
    p.add(egui::Shape::convex_polygon(bevel_points(knob_r, 1.0), knob, Stroke::NONE));
    resp
}

#[derive(Clone, Copy, PartialEq)]
pub enum Health {
    On,
    Off,
    Failed,
    Other,
}

impl Health {
    pub fn color(self) -> Color32 {
        match self {
            Health::On => pal().ok_dot,
            // Something answers on the port, but Localwi didn't start it: amber.
            Health::Other => pal().warn,
            Health::Off => pal().off,
            Health::Failed => pal().danger,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Health::On => "Running",
            Health::Other => crate::i18n::trs("Running (other program)"),
            Health::Off => "Stopped",
            Health::Failed => crate::i18n::trs("Failed"),
        }
    }
}

pub fn dot(ui: &mut egui::Ui, h: Health) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), egui::Sense::hover());
    match h {
        Health::Off => {
            ui.painter().circle_stroke(r.center(), 3.8, Stroke::new(1.5_f32, pal().off));
        }
        _ => {
            ui.painter().circle_filled(r.center(), 4.2, h.color());
        }
    }
}

/// Status dot that explains itself on hover.
pub fn dot_with_tip(ui: &mut egui::Ui, h: Health, tip: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), egui::Sense::hover());
    match h {
        Health::Off => {
            ui.painter().circle_stroke(r.center(), 4.2, Stroke::new(1.5_f32, pal().off));
        }
        _ => {
            ui.painter().circle_filled(r.center(), 4.8, h.color());
        }
    }
    resp.on_hover_text(crate::i18n::tr(tip))
}

/// Frame for code, config and log text: recessed surface, hairline border, padding.
pub fn code_frame() -> egui::Frame {
    egui::Frame::default().fill(pal().surface_alt).stroke(Stroke::new(1.0_f32, pal().border)).corner_radius(2.0).inner_margin(Margin::same(S3 as i8))
}

/// Editable code text: at least `rows` tall, scrolling both ways past `max_h`.
pub fn code_box(ui: &mut egui::Ui, id: impl std::hash::Hash, text: &mut dyn egui::TextBuffer, rows: usize, max_h: f32, interactive: bool) -> egui::Response {
    code_frame()
        .show(ui, |ui| {
            egui::ScrollArea::both()
                .id_salt(id)
                .auto_shrink([false, true])
                .max_height(max_h)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(text)
                            .code_editor()
                            .frame(false)
                            .margin(Margin::ZERO)
                            .desired_width(f32::INFINITY)
                            .desired_rows(rows)
                            .interactive(interactive),
                    )
                })
                .inner
        })
        .inner
}

/// Settings group: a surface with a hairline border and brackets at its corners.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let out = egui::Frame::default().fill(pal().surface).stroke(Stroke::new(1.0_f32, pal().border)).corner_radius(2.0).inner_margin(Margin::same(18)).show(
        ui,
        |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        },
    );
    corner_brackets(ui, out.response.rect);
    out.inner
}

/// Short L-shaped marks on the corners.
pub fn corner_brackets(ui: &egui::Ui, r: egui::Rect) {
    let p = ui.painter();
    let s = Stroke::new(1.5_f32, pal().bracket);
    let l = 9.0;
    let r = r.expand(0.5);
    for (c, dx, dy) in [(r.left_top(), 1.0, 1.0), (r.right_top(), -1.0, 1.0), (r.left_bottom(), 1.0, -1.0), (r.right_bottom(), -1.0, -1.0)] {
        p.line_segment([c, egui::pos2(c.x + dx * l, c.y)], s);
        p.line_segment([c, egui::pos2(c.x, c.y + dy * l)], s);
    }
}

/// Label column + control, for forms in a Grid.
pub fn form_label(ui: &mut egui::Ui, text: &str) {
    let text = &crate::i18n::tr(text);
    ui.allocate_ui_with_layout(Vec2::new(150.0, CONTROL_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(150.0);
        ui.label(RichText::new(text).color(pal().text_muted));
    });
}

/// Two stacked lines in a table cell, centred vertically.
pub fn stacked(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let cell = ui.max_rect();
    // Centred using last frame's height.
    let mem = ui.id().with("stacked-h");
    let h = ui.data(|d| d.get_temp::<f32>(mem)).unwrap_or(32.0);
    let top = cell.top() + ((cell.height() - h) / 2.0).max(0.0);
    let r = egui::Rect::from_min_max(egui::pos2(cell.left(), top), cell.right_bottom());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::top_down(egui::Align::Min)));
    child.spacing_mut().item_spacing.y = 1.0;
    // Links in a two-line cell are only as tall as their text.
    child.spacing_mut().interact_size.y = 18.0;
    child.spacing_mut().button_padding = Vec2::new(0.0, 0.0);
    add(&mut child);
    let used = child.min_rect().height();
    if (used - h).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(mem, used));
        ui.ctx().request_repaint();
    }
}

pub fn pick_box<T: Eq + std::hash::Hash + Clone>(ui: &mut egui::Ui, picks: &mut std::collections::HashSet<T>, key: &T, label: &str) {
    let mut on = picks.contains(key);
    let resp = ui.checkbox(&mut on, "");
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, label));
    if resp.changed() {
        if on {
            picks.insert(key.clone());
        } else {
            picks.remove(key);
        }
    }
}

pub fn work_queue(ui: &mut egui::Ui, queue: &crate::modules::Queue, step: impl Fn(&str) -> Option<String>, running: bool) -> bool {
    use crate::modules::Slot;
    let mut dismiss = false;
    let runnable = queue.iter().filter(|(_, s)| !matches!(s, Slot::Skipped(_))).count();
    let finished = queue.iter().filter(|(_, s)| matches!(s, Slot::Done(_) | Slot::Failed(_))).count();
    card(ui, |ui| {
        ui.horizontal(|ui| {
            section(ui, if running { crate::i18n::trs("Working") } else { crate::i18n::trs("Last update") });
            ui.label(small_muted(crate::trf!("{finished} of {runnable} done", finished, runnable)));
            if !running {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if secondary(ui, "Dismiss").clicked() {
                        dismiss = true;
                    }
                });
            }
        });
        ui.add_space(S2);
        ui.spacing_mut().item_spacing.y = S2;
        for (name, slot) in queue {
            ui.horizontal(|ui| {
                let (slot_rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
                if matches!(slot, Slot::Active) {
                    ui.put(slot_rect, egui::Spinner::new().size(14.0));
                }
                ui.add_space(S2);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.add(egui::Label::new(RichText::new(name).family(semibold())).truncate());
                    let status = match slot {
                        Slot::Waiting => muted("Waiting"),
                        Slot::Active => muted(step(name).unwrap_or_else(|| crate::i18n::tr("Starting"))),
                        Slot::Done(s) => RichText::new(s).color(pal().ok),
                        Slot::Failed(s) => RichText::new(s).color(pal().danger),
                        Slot::Skipped(why) => RichText::new(crate::trf!("Skipped: {why}", why = crate::i18n::tr(why))).color(pal().warn),
                    };
                    let text = status.text().to_owned();
                    ui.add(egui::Label::new(status.size(T_SMALL)).truncate()).on_hover_text(text);
                });
            });
        }
    });
    dismiss
}

/// Also counts checked items in other tabs and filters within the project scope.
pub fn hidden_selection<T: Eq + std::hash::Hash>(ui: &mut egui::Ui, picks: &std::collections::HashSet<T>, visible: &[T], scoped: impl Fn(&T) -> bool) {
    let hidden = picks.iter().filter(|p| scoped(p)).count().saturating_sub(visible.iter().filter(|k| picks.contains(k)).count());
    if hidden > 0 {
        ui.label(small_muted(crate::trf!("Update selected includes {hidden} item(s) outside this view.", hidden)));
    }
}

#[cfg(test)]
mod tests {
    use super::{column_widths, Palette, DARK, LIGHT};
    use eframe::egui::Color32;

    /// WCAG contrast ratio.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let lum = |c: Color32| {
            let ch = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn palettes_are_readable() {
        for (name, p) in [("dark", &DARK), ("light", &LIGHT)] {
            let p: &Palette = p;
            let grounds = [("bg", p.bg), ("sidebar", p.sidebar), ("surface", p.surface), ("surface_alt", p.surface_alt)];
            let texts = [("text", p.text), ("text_muted", p.text_muted), ("accent_text", p.accent_text), ("ok", p.ok), ("warn", p.warn), ("danger", p.danger)];
            for (g, ground) in grounds {
                for (t, text) in texts {
                    let c = contrast(text, ground);
                    assert!(c >= 4.5, "{name}: {t} on {g} is {c:.2}:1");
                }
            }
            assert!(contrast(p.on_accent, p.accent) >= 4.5, "{name}: on_accent on accent");
            assert!(contrast(p.danger, p.danger_soft) >= 4.5, "{name}: danger on danger_soft");
            assert!(contrast(p.accent_text, p.accent_soft) >= 4.5, "{name}: accent_text on accent_soft");
        }
    }

    #[test]
    fn columns_share_by_weight() {
        assert_eq!(column_widths(300.0, &[1.0, 2.0], &[0.0, 0.0]), vec![100.0, 200.0]);
    }

    #[test]
    fn column_keeps_its_minimum() {
        // The first column would get 40; it keeps 64 and the others share the remaining 336.
        let w = column_widths(400.0, &[1.0, 4.0, 4.0, 1.0], &[64.0, 0.0, 0.0, 0.0]);
        assert_eq!(w[0], 64.0);
        assert!((w.iter().sum::<f32>() - 400.0).abs() < 0.01);
        assert!((w[1] - 336.0 * 4.0 / 9.0).abs() < 0.01);
    }
}
