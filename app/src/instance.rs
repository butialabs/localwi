//! One window per install: the first Localwi holds a lock on usr\instance.lock until it ends
//! (the system drops it after a crash too); a second one shows the first's window and quits.
//! Two installs, each with its own usr\, still open side by side.

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::settings::app_data_dir;

pub struct Lock {
    _file: File,
}

#[derive(Serialize, Deserialize)]
struct Info {
    pid: u32,
    hwnd: Option<isize>,
    bundle: Option<PathBuf>,
}

fn info_file() -> PathBuf {
    app_data_dir().join("instance.json")
}

pub fn acquire(wait: Duration) -> io::Result<Option<Lock>> {
    acquire_in(&app_data_dir(), wait)
}

fn acquire_in(dir: &Path, wait: Duration) -> io::Result<Option<Lock>> {
    fs::create_dir_all(dir)?;
    let file = File::options().read(true).write(true).create(true).truncate(false).open(dir.join("instance.lock"))?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(Lock { _file: file })),
            Err(TryLockError::WouldBlock) if start.elapsed() >= wait => return Ok(None),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
}

pub fn publish(hwnd: Option<isize>) -> io::Result<()> {
    let info = Info { pid: std::process::id(), hwnd, bundle: crate::platform::app_bundle() };
    fs::write(info_file(), serde_json::to_vec(&info)?)
}

pub fn show_running(wait: Duration) -> bool {
    let start = Instant::now();
    loop {
        let info = fs::read(info_file()).ok().and_then(|b| serde_json::from_slice::<Info>(&b).ok());
        if info.is_some_and(|i| show(&i)) {
            return true;
        }
        if start.elapsed() >= wait {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(windows)]
fn show(info: &Info) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let Some(hwnd) = info.hwnd else { return false };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd as _, &mut pid) };
    if pid == 0 || pid != info.pid {
        return false;
    }
    crate::tray::show_window(Some(hwnd));
    true
}

#[cfg(not(windows))]
fn show(info: &Info) -> bool {
    match &info.bundle {
        Some(b) if crate::platform::pid_alive(info.pid) => {
            crate::platform::open(&b.display().to_string());
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_lock_per_folder() {
        let dir = std::env::temp_dir().join(format!("localwi-instance-test-{}", std::process::id()));
        let (a, b) = (dir.join("a"), dir.join("b"));
        let first = acquire_in(&a, Duration::ZERO).unwrap().expect("nothing else open");
        assert!(acquire_in(&a, Duration::ZERO).unwrap().is_none(), "already open");
        assert!(acquire_in(&b, Duration::ZERO).unwrap().is_some(), "another install");
        let old = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(first);
        });
        assert!(acquire_in(&a, Duration::from_secs(10)).unwrap().is_some());
        old.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}
