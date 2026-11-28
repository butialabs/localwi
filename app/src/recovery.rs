//! A service's locked receipt outlives the GUI after a crash. A second GUI can only
//! claim unlocked receipts, and only acts on the exact process recorded at launch.
use crate::{services::ServiceKind, settings::app_data_dir};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Write};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
#[cfg(any(unix, test))]
use std::time::Duration;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Identity {
    born: u64,
    exe: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    pid: u32,
    identity: Identity,
    kind: ServiceKind,
}

pub struct ManagedChild {
    child: Child,
    path: PathBuf,
    _lock: File,
}

impl ManagedChild {
    pub fn spawn(cmd: Command, kind: ServiceKind) -> io::Result<Self> {
        Self::spawn_in(cmd, kind, &app_data_dir().join("running"))
    }

    fn spawn_in(mut cmd: Command, kind: ServiceKind, dir: &Path) -> io::Result<Self> {
        use rand_core::{OsRng, RngCore};
        fs::create_dir_all(dir)?;
        let path = dir.join(format!("{:016x}.json", OsRng.next_u64()));
        let mut file = File::create_new(&path)?;
        let result = (|| {
            file.lock()?;
            let mut child = cmd.spawn()?;
            let pid = child.id();
            let saved = (|| {
                let identity = os::identity(pid)?;
                serde_json::to_writer(&mut file, &Receipt { pid, identity, kind })?;
                file.flush()
            })();
            if let Err(e) = saved {
                if !matches!(child.try_wait(), Ok(Some(_))) {
                    crate::services::kill_tree(&mut child);
                }
                return Err(e);
            }
            Ok(child)
        })();
        match result {
            Ok(child) => Ok(Self { child, path, _lock: file }),
            Err(e) => {
                let _ = fs::remove_file(path);
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, process::Stdio, time::Instant};

    #[test]
    fn listener_fixture() {
        let Some(ready) = std::env::var_os("LOCALWI_TEST_ORPHAN_READY") else {
            return;
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        fs::write(ready, listener.local_addr().unwrap().port().to_string()).unwrap();
        // Bounded even if the parent test fails.
        std::thread::sleep(Duration::from_secs(30));
        drop(listener);
    }

    #[test]
    fn recovers_only_unlocked_matching_service_and_releases_port() {
        let dir = std::env::temp_dir().join(format!("localwi-recovery-test-{}", std::process::id()));
        let ready = dir.join("port");
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "recovery::tests::listener_fixture"]).env("LOCALWI_TEST_ORPHAN_READY", &ready).stdout(Stdio::null()).stderr(Stdio::null());
        crate::platform::own_group(&mut cmd);
        let mut child = ManagedChild::spawn_in(cmd, ServiceKind::Php, &dir).unwrap();
        let start = Instant::now();
        let port = loop {
            if let Some(port) = fs::read_to_string(&ready).ok().and_then(|s| s.parse::<u16>().ok()) {
                break port;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(20));
        };
        let path = child.path.clone();
        assert_eq!(claim(&path).unwrap(), None); // The first GUI still owns it.
        let mut wrong = Receipt { pid: child.id(), identity: os::identity(child.id()).unwrap(), kind: ServiceKind::Php };
        wrong.identity.born ^= 1;
        let stale = dir.join("stale.json");
        fs::write(&stale, serde_json::to_vec(&wrong).unwrap()).unwrap();
        assert_eq!(claim(&stale).unwrap(), None); // Same PID and executable, different launch.
        assert!(child.try_wait().unwrap().is_none());
        assert!(TcpListener::bind(("127.0.0.1", port)).is_err());
        // Release the lock as on GUI exit. Reap in parallel (on Unix the test is still its parent).
        child._lock.unlock().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| child.wait().unwrap());
            assert_eq!(claim(&path).unwrap(), Some(ServiceKind::Php));
        });
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
        drop(child);
        assert!(!path.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}

impl Deref for ManagedChild {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}
impl DerefMut for ManagedChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}
impl Drop for ManagedChild {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub fn recover() -> Vec<String> {
    let dir = app_data_dir().join("running");
    let mut log = Vec::new();
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "json") {
                    match claim(&path) {
                        Ok(Some(kind)) => log.push(format!("Recovered {} from a previous session", kind.def().name)),
                        Err(e) => log.push(format!("Service recovery ({}): {e}", path.display())),
                        Ok(None) => (),
                    }
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => log.push(format!("Service recovery: {e}")),
    }
    log
}

fn claim(path: &Path) -> io::Result<Option<ServiceKind>> {
    let file = File::options().read(true).write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(std::fs::TryLockError::Error(e)) => return Err(e),
    }
    let record: Receipt = serde_json::from_reader(&file)?;
    let recovered = match os::identity(record.pid) {
        Ok(id) if id == record.identity => {
            if record.pid <= 1 || record.pid == std::process::id() || crate::acl::process_is_mine(record.pid) != Some(true) {
                return Err(io::Error::other("could not confirm service ownership"));
            }
            os::stop(&record)?;
            Some(record.kind)
        }
        Ok(_) => None, // PID reused.
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    fs::remove_file(path)?;
    Ok(recovered)
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    };
    use windows_sys::Win32::{Foundation::*, System::Threading::*};

    fn open(pid: u32) -> io::Result<OwnedHandle> {
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
        if raw.is_null() {
            let e = io::Error::last_os_error();
            return Err(if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) { io::ErrorKind::NotFound.into() } else { e });
        }
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    fn inspect(handle: &OwnedHandle) -> io::Result<Identity> {
        let h = handle.as_raw_handle();
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        unsafe {
            if WaitForSingleObject(h, 0) == WAIT_OBJECT_0 {
                return Err(io::ErrorKind::NotFound.into());
            }
            let mut times: [FILETIME; 4] = std::mem::zeroed();
            let [created, exit, kernel, user] = &mut times;
            if GetProcessTimes(h, created, exit, kernel, user) == 0 || QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut len) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Identity {
                born: ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64,
                exe: OsString::from_wide(&path[..len as usize]).into(),
            })
        }
    }

    pub(super) fn identity(pid: u32) -> io::Result<Identity> {
        inspect(&open(pid)?)
    }

    pub(super) fn stop(r: &Receipt) -> io::Result<()> {
        // Keep the process object referenced throughout the PID-targeted shutdown.
        let handle = open(r.pid)?;
        if inspect(&handle)? != r.identity {
            return Ok(());
        }
        let h = handle.as_raw_handle();
        let prefixes: &[&str] = match r.kind {
            ServiceKind::MySql => &["MySQLShutdown", "MYSQLShutdown"],
            ServiceKind::Nginx => &["Global\\ngx_quit_"],
            _ => &[],
        };
        for prefix in prefixes {
            let name: Vec<_> = format!("{prefix}{}\0", r.pid).encode_utf16().collect();
            unsafe {
                let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
                if !event.is_null() {
                    let sent = SetEvent(event);
                    CloseHandle(event);
                    if sent != 0 {
                        if WaitForSingleObject(h, 10_000) == WAIT_OBJECT_0 {
                            return Ok(());
                        }
                        break;
                    }
                }
            }
        }
        if unsafe { WaitForSingleObject(h, 0) } != WAIT_OBJECT_0 {
            crate::services::kill_pid(r.pid);
        }
        if unsafe { WaitForSingleObject(h, 3000) } == WAIT_OBJECT_0 {
            Ok(())
        } else {
            Err(io::Error::other("service did not exit"))
        }
    }
}

#[cfg(unix)]
mod os {
    use super::*;

    #[cfg(target_os = "macos")]
    pub(super) fn identity(pid: u32) -> io::Result<Identity> {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let pid = i32::try_from(pid).map_err(io::Error::other)?;
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        unsafe {
            if libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) != size
                || libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) <= 0
            {
                let e = io::Error::last_os_error();
                return Err(if e.raw_os_error() == Some(libc::ESRCH) { io::ErrorKind::NotFound.into() } else { e });
            }
            let info = info.assume_init();
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            Ok(Identity { born: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec, exe: OsStr::from_bytes(&buf[..end]).into() })
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn identity(pid: u32) -> io::Result<Identity> {
        let dir = PathBuf::from(format!("/proc/{pid}"));
        let stat = fs::read_to_string(dir.join("stat"))?;
        let ticks: u64 = stat
            .rsplit_once(')')
            .and_then(|(_, s)| s.split_whitespace().nth(19))
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| io::Error::other("missing process start time"))?;
        let boot = fs::read_to_string("/proc/stat")?
            .lines()
            .find_map(|l| l.strip_prefix("btime ")?.parse::<u64>().ok())
            .ok_or_else(|| io::Error::other("missing boot time"))?;
        Ok(Identity { born: (boot << 32) ^ ticks, exe: fs::read_link(dir.join("exe"))? })
    }

    pub(super) fn stop(r: &Receipt) -> io::Result<()> {
        let pid = i32::try_from(r.pid).map_err(io::Error::other)?;
        for (sig, seconds) in [
            (
                match r.kind {
                    ServiceKind::Nginx => libc::SIGQUIT,
                    ServiceKind::PostgreSql => libc::SIGINT,
                    _ => libc::SIGTERM,
                },
                10,
            ),
            (libc::SIGKILL, 3),
        ] {
            if identity(r.pid)? != r.identity {
                return Ok(());
            }
            if unsafe { libc::getpgid(pid) } != pid {
                return Err(io::Error::other("unexpected service process group"));
            }
            let target = if sig == libc::SIGKILL { -pid } else { pid };
            if unsafe { libc::kill(target, sig) } != 0 {
                return Err(io::Error::last_os_error());
            }
            let start = std::time::Instant::now();
            while start.elapsed() < Duration::from_secs(seconds) {
                match identity(r.pid) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                    Ok(id) if id != r.identity => return Ok(()),
                    Err(e) => return Err(e),
                    _ => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        }
        Err(io::Error::other("service did not exit"))
    }
}
