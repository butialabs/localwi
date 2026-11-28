//! Process and port ownership: Nginx only forwards to the PHP port or an app port owned by this account.

/// Like "S-1-5-21-...-1001".
#[cfg(windows)]
pub fn current_user_sid() -> Option<String> {
    // Doesn't change while running: read once.
    static SID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    SID.get_or_init(read_user_sid).clone()
}

#[cfg(windows)]
fn read_user_sid() -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        sid_string(user.User.Sid)
    }
}

#[cfg(windows)]
unsafe fn sid_string(sid: windows_sys::Win32::Security::PSID) -> Option<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    let mut s: windows_sys::core::PWSTR = std::ptr::null_mut();
    if sid.is_null() || ConvertSidToStringSidW(sid, &mut s) == 0 {
        return None;
    }
    let mut n = 0;
    while *s.add(n) != 0 {
        n += 1;
    }
    let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, n));
    LocalFree(s.cast());
    Some(out)
}

/// `None` when Windows won't say (another account's program or a system service).
#[cfg(windows)]
pub fn process_is_mine(pid: u32) -> Option<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    let me = current_user_sid()?;
    unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return None;
        }
        let mut token: HANDLE = std::ptr::null_mut();
        let opened = OpenProcessToken(proc, TOKEN_QUERY, &mut token);
        CloseHandle(proc);
        if opened == 0 {
            return None;
        }
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        Some(sid_string(user.User.Sid)? == me)
    }
}

/// macOS: by uid. None when it can't be told (gone).
#[cfg(not(windows))]
pub fn process_is_mine(pid: u32) -> Option<bool> {
    crate::platform::process_uid(pid).map(|uid| uid == crate::platform::my_uid())
}

/// False when any listener is another account's or can't be checked; true when nothing listens.
pub fn port_listener_is_mine(port: u16) -> bool {
    let owners = crate::services::port_owners(port);
    if owners.is_empty() {
        // No owner found counts as mine only when nothing answers on the port; an unknown owner
        // counts as someone else's.
        return !crate::services::port_open(port);
    }
    owners.into_iter().all(|pid| process_is_mine(pid) == Some(true))
}

#[cfg(all(test, not(windows)))]
mod unix_tests {
    use super::*;

    #[test]
    fn own_listener_is_mine() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(crate::services::port_owners(port).contains(&std::process::id()));
        assert!(port_listener_is_mine(port));
        // launchd (pid 1) runs as root: never this user's (tests don't run as root).
        assert_eq!(process_is_mine(1), Some(crate::platform::my_uid() == 0));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn own_listeners_are_found_and_mine() {
        // IPv4 and IPv6 listeners of this process show in Windows' TCP tables.
        let v4 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p4 = v4.local_addr().unwrap().port();
        assert!(crate::services::port_owners(p4).contains(&std::process::id()));
        assert!(port_listener_is_mine(p4));
        if let Ok(v6) = std::net::TcpListener::bind("[::1]:0") {
            let p6 = v6.local_addr().unwrap().port();
            assert!(crate::services::port_owners(p6).contains(&std::process::id()));
        }
        // A free port: nothing foreign.
        drop(v4);
        assert!(port_listener_is_mine(p4));
    }

    #[test]
    fn own_process_is_mine() {
        assert_eq!(process_is_mine(std::process::id()), Some(true));
        // PID 4 is the System process: never this account's.
        assert_ne!(process_is_mine(4), Some(true));
    }
}
