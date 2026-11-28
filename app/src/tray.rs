//! Tray icon coloured by status; right click opens a menu, left click shows the window.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver};

use eframe::egui;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};

use crate::services::ServiceKind;
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    StartAll,
    StopAll,
    ReloadNginx,
    Web,
    Terminal,
    Root,
    AddSite,
    Preferences,
    Exit,
    Toggle(ServiceKind),
}

/// Green: all up. Yellow: starting, or only some Start all services up. Grey: nothing runs.
/// Red: a service failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    Stopped,
    Starting,
    Running,
    Error,
}

fn make_icon(status: Status) -> Option<Icon> {
    let (px, w, h) = crate::icons::rgba(status, crate::icons::Size::Tray32);
    Icon::from_rgba(px.to_vec(), w, h).ok()
}

pub struct Tray {
    icon: TrayIcon,
    status_item: MenuItem,
    service_items: Vec<(ServiceKind, CheckMenuItem)>,
    shown: Option<(Status, String)>,
    pub actions: Receiver<TrayAction>,
}

impl Tray {
    /// `hwnd`: the main window, shown directly from the tray even while the app loop sleeps.
    pub fn create(ctx: &egui::Context, hwnd: Option<isize>, app_name: &str, services: &[(ServiceKind, String)]) -> Result<Tray, String> {
        let menu = Menu::new();
        let status_item = MenuItem::new(crate::i18n::tr("Status: stopped"), false, None);
        let service_items: Vec<(ServiceKind, CheckMenuItem)> = services.iter().map(|(k, n)| (*k, CheckMenuItem::new(n, true, false, None))).collect();
        let items: Vec<(MenuItem, TrayAction)> = vec![
            (MenuItem::new(crate::trf!("Show {app_name}", app_name), true, None), TrayAction::Show),
            (MenuItem::new(crate::i18n::tr("Start all"), true, None), TrayAction::StartAll),
            (MenuItem::new(crate::i18n::tr("Stop all"), true, None), TrayAction::StopAll),
            (MenuItem::new(crate::i18n::tr("Reload webservice"), true, None), TrayAction::ReloadNginx),
            (MenuItem::new(crate::i18n::tr("Web"), true, None), TrayAction::Web),
            (MenuItem::new(crate::i18n::tr("Terminal"), true, None), TrayAction::Terminal),
            (MenuItem::new(crate::i18n::tr("Root"), true, None), TrayAction::Root),
            (MenuItem::new(crate::i18n::tr("Add project..."), true, None), TrayAction::AddSite),
            (MenuItem::new(crate::i18n::tr("Preferences..."), true, None), TrayAction::Preferences),
            (MenuItem::new(crate::i18n::tr("Exit"), true, None), TrayAction::Exit),
        ];
        let sep = || PredefinedMenuItem::separator();
        let e = |r: Result<(), tray_icon::menu::Error>| r.map_err(|e| e.to_string());
        e(menu.append(&status_item))?;
        e(menu.append(&sep()))?;
        // One switch per installed service, ticked while it runs.
        for (_, item) in &service_items {
            e(menu.append(item))?;
        }
        if !service_items.is_empty() {
            e(menu.append(&sep()))?;
        }
        for (i, (item, _)) in items.iter().enumerate() {
            if matches!(i, 1 | 4 | 7 | 9) {
                e(menu.append(&sep()))?;
            }
            e(menu.append(item))?;
        }
        let mut ids: HashMap<MenuId, TrayAction> = items.iter().map(|(m, a)| (m.id().clone(), *a)).collect();
        for (k, item) in &service_items {
            ids.insert(item.id().clone(), TrayAction::Toggle(*k));
        }

        let (tx, rx) = channel::<TrayAction>();
        {
            let tx = tx.clone();
            let ctx = ctx.clone();
            MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
                if let Some(a) = ids.get(ev.id()) {
                    // macOS: a hidden app doesn't run its loop, so every action shows it again.
                    if cfg!(target_os = "macos") || matches!(a, TrayAction::Show | TrayAction::AddSite | TrayAction::Preferences) {
                        show_window(hwnd);
                    }
                    let _ = tx.send(*a);
                    ctx.request_repaint();
                }
            }));
        }
        {
            let ctx = ctx.clone();
            TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
                let left_click = matches!(
                    ev,
                    TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                        | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
                );
                if left_click {
                    show_window(hwnd);
                    let _ = tx.send(TrayAction::Show);
                    ctx.request_repaint();
                }
            }));
        }

        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // macOS: a click opens the menu bar icon's menu (Show is in it).
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .with_tooltip(if cfg!(target_os = "macos") {
                app_name.to_string()
            } else {
                crate::trf!("{app_name} - Left click: open, Right click: menu", app_name)
            })
            .with_icon(make_icon(Status::Stopped).ok_or("icon")?)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Tray { icon, status_item, service_items, shown: None, actions: rx })
    }

    pub fn set_services(&self, running: &[(ServiceKind, bool)]) {
        for (k, item) in &self.service_items {
            if let Some((_, on)) = running.iter().find(|(r, _)| r == k) {
                if item.is_checked() != *on {
                    item.set_checked(*on);
                }
            }
        }
    }

    /// Only when the state changes.
    pub fn set_status(&mut self, status: Status, text: &str, app_name: &str) {
        if self.shown.as_ref().is_some_and(|(s, t)| *s == status && t == text) {
            return;
        }
        let _ = self.icon.set_icon(make_icon(status));
        let tip = if cfg!(target_os = "macos") {
            format!("{app_name}: {text}")
        } else {
            crate::trf!("{app_name}: {text}\nLeft click: open - Right click: menu", app_name, text)
        };
        let _ = self.icon.set_tooltip(Some(tip));
        self.status_item.set_text(crate::trf!("Status: {text}", text));
        self.shown = Some((status, text.to_string()));
    }
}

/// Taskbar button, restore and focus, straight through Windows.
pub fn show_window(hwnd: Option<isize>) {
    #[cfg(windows)]
    if let Some(h) = hwnd {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            let h = h as windows_sys::Win32::Foundation::HWND;
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            if ex & WS_EX_TOOLWINDOW as isize != 0 {
                ShowWindow(h, SW_HIDE);
                SetWindowLongPtrW(h, GWL_EXSTYLE, (ex & !(WS_EX_TOOLWINDOW as isize)) | WS_EX_APPWINDOW as isize);
            }
            ShowWindow(h, SW_RESTORE);
            ShowWindow(h, SW_SHOW);
            SetForegroundWindow(h);
        }
    }
    #[cfg(target_os = "macos")]
    mac::show();
    #[cfg(not(windows))]
    let _ = hwnd;
}

/// Minimized without a taskbar button rather than hidden: Windows stops painting hidden
/// windows, and with it the app loop.
pub fn hide_window(hwnd: Option<isize>) {
    #[cfg(windows)]
    if let Some(h) = hwnd {
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            let h = h as windows_sys::Win32::Foundation::HWND;
            ShowWindow(h, SW_HIDE);
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            SetWindowLongPtrW(h, GWL_EXSTYLE, (ex & !(WS_EX_APPWINDOW as isize)) | WS_EX_TOOLWINDOW as isize);
            // Windows draws such a window as a small title bar in a screen corner; move its minimized
            // position off screen.
            let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
            wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
            if GetWindowPlacement(h, &mut wp) != 0 {
                wp.flags = WPF_SETMINPOSITION;
                wp.ptMinPosition = windows_sys::Win32::Foundation::POINT { x: -32000, y: -32000 };
                wp.showCmd = SW_SHOWMINNOACTIVE as u32;
                SetWindowPlacement(h, &wp);
            } else {
                ShowWindow(h, SW_SHOWMINNOACTIVE);
            }
        }
    }
    #[cfg(target_os = "macos")]
    mac::hide();
    #[cfg(not(windows))]
    let _ = hwnd;
}

/// macOS: hide and show the whole app (like Cmd+H), keeping its window and Dock icon.
#[cfg(target_os = "macos")]
mod mac {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    pub fn hide() {
        // Main thread only (the app loop and the menu bar icon's events run there).
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).hide(None);
        }
    }

    pub fn show() {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            app.unhide(None);
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
        }
    }
}
