//! The logo in its four status colours, for the tray, the window/taskbar and the side menu.
//! The PNGs come from assets/icons/svg/*.svg via tools/render-icons.

use std::sync::OnceLock;

use eframe::egui;

use crate::tray::Status;

/// 32 px for the tray, 128 px for the window icon and the side menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Tray32,
    Large128,
}

const STATUSES: [Status; 4] = [Status::Running, Status::Starting, Status::Stopped, Status::Error];

fn png(status: Status, size: Size) -> &'static [u8] {
    match (status, size) {
        (Status::Running, Size::Tray32) => include_bytes!("../assets/icons/running-32.png"),
        (Status::Running, Size::Large128) => include_bytes!("../assets/icons/running-128.png"),
        (Status::Starting, Size::Tray32) => include_bytes!("../assets/icons/starting-32.png"),
        (Status::Starting, Size::Large128) => include_bytes!("../assets/icons/starting-128.png"),
        (Status::Stopped, Size::Tray32) => include_bytes!("../assets/icons/stopped-32.png"),
        (Status::Stopped, Size::Large128) => include_bytes!("../assets/icons/stopped-128.png"),
        (Status::Error, Size::Tray32) => include_bytes!("../assets/icons/error-32.png"),
        (Status::Error, Size::Large128) => include_bytes!("../assets/icons/error-128.png"),
    }
}

/// (status, size, rgba, width, height)
type Decoded = Vec<(Status, Size, Vec<u8>, u32, u32)>;

fn decoded() -> &'static Decoded {
    static D: OnceLock<Decoded> = OnceLock::new();
    D.get_or_init(|| {
        let mut out = Vec::new();
        for s in STATUSES {
            for z in [Size::Tray32, Size::Large128] {
                // A bad embedded PNG is a build mistake the test catches; here it becomes transparent.
                let (rgba, w, h) = match image::load_from_memory(png(s, z)) {
                    Ok(img) => {
                        let img = img.to_rgba8();
                        let (w, h) = img.dimensions();
                        (img.into_raw(), w, h)
                    }
                    Err(_) => {
                        let n = if z == Size::Tray32 { 32 } else { 128 };
                        (vec![0; (n * n * 4) as usize], n, n)
                    }
                };
                out.push((s, z, rgba, w, h));
            }
        }
        out
    })
}

/// (pixels, width, height)
pub fn rgba(status: Status, size: Size) -> (&'static [u8], u32, u32) {
    let (_, _, px, w, h) = decoded().iter().find(|(s, z, ..)| *s == status && *z == size).expect("every status is decoded");
    (px.as_slice(), *w, *h)
}

pub fn egui_icon(status: Status) -> egui::IconData {
    let (px, w, h) = rgba(status, Size::Large128);
    egui::IconData { rgba: px.to_vec(), width: w, height: h }
}

/// Windows: egui's icon command only sets ICON_SMALL, and the taskbar shows ICON_BIG, which
/// eframe sets once at startup. This sets ICON_BIG to the status.
#[cfg(windows)]
pub fn set_taskbar_icon(hwnd: isize, status: Status) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, DestroyIcon, SendMessageW, HICON, ICON_BIG, LR_DEFAULTCOLOR, WM_SETICON};
    static LAST: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
    let bytes = png(status, Size::Large128);
    // SAFETY: the PNG bytes are only read; Windows accepts a PNG as icon resource data.
    let icon = unsafe { CreateIconFromResourceEx(bytes.as_ptr(), bytes.len() as u32, 1, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR) };
    if icon.is_null() {
        return;
    }
    // SAFETY: hwnd is our main window; the previous icon is destroyed only if we created it.
    unsafe {
        SendMessageW(hwnd as _, WM_SETICON, ICON_BIG as usize, icon as isize);
        let old = LAST.swap(icon as isize, std::sync::atomic::Ordering::Relaxed);
        if old != 0 {
            DestroyIcon(old as HICON);
        }
    }
}

#[cfg(not(windows))]
pub fn set_taskbar_icon(_hwnd: isize, _status: Status) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_decodes_at_its_size() {
        for s in STATUSES {
            for (z, n) in [(Size::Tray32, 32), (Size::Large128, 128)] {
                let img = image::load_from_memory(png(s, z)).unwrap_or_else(|e| panic!("{s:?} {z:?}: {e}"));
                assert_eq!((img.width(), img.height()), (n, n), "{s:?} {z:?}");
                let (px, w, h) = rgba(s, z);
                assert_eq!(px.len(), (w * h * 4) as usize);
                assert!(px.as_chunks::<4>().0.iter().any(|p| p[3] > 0), "{s:?} {z:?} is blank");
            }
        }
    }
}
