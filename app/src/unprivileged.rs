//! Starts a program without administrator rights when Localwi
use std::ffi::OsStr;
use std::io;
use std::os::windows::{
    ffi::OsStrExt,
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use std::process::Command;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{LocalFree, GENERIC_ALL, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::Security::Authorization::{
    SetEntriesInAclW, EXPLICIT_ACCESS_W, GRANT_ACCESS, NO_MULTIPLE_TRUSTEE, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
};
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Environment::GetCommandLineW;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Threading::*;

pub const ARG: &str = "--unprivileged";

pub fn wrap(cmd: Command) -> io::Result<Command> {
    if is_admin() {
        through_localwi(&cmd, &std::env::current_exe()?)
    } else {
        Ok(cmd)
    }
}

fn through_localwi(cmd: &Command, localwi: &std::path::Path) -> io::Result<Command> {
    let mut out = Command::new(localwi);
    out.arg(ARG).arg(cmd.get_program()).args(cmd.get_args());
    if let Some(dir) = cmd.get_current_dir() {
        out.current_dir(dir);
    }
    for (k, v) in cmd.get_envs() {
        match v {
            Some(v) => out.env(k, v),
            None => out.env_remove(k),
        };
    }
    Ok(out)
}

pub fn run(exe: &str) -> i32 {
    match launch(OsStr::new(exe)) {
        Ok(code) => code as i32,
        Err(e) => {
            eprintln!("couldn't start {exe} without administrator rights: {e}");
            1
        }
    }
}

fn ok(r: i32) -> io::Result<()> {
    if r == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn well_known(kind: WELL_KNOWN_SID_TYPE) -> io::Result<[u32; 17]> {
    let mut sid = [0u32; 17];
    let mut len = size_of_val(&sid) as u32;
    ok(unsafe { CreateWellKnownSid(kind, null_mut(), sid.as_mut_ptr().cast(), &mut len) })?;
    Ok(sid)
}

fn is_admin() -> bool {
    let Ok(mut sid) = well_known(WinBuiltinAdministratorsSid) else { return false };
    let mut member = 0;
    unsafe { CheckTokenMembership(null_mut(), sid.as_mut_ptr().cast(), &mut member) != 0 && member != 0 }
}

fn reduced_token() -> io::Result<OwnedHandle> {
    unsafe {
        let mut raw: HANDLE = null_mut();
        ok(OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut raw))?;
        let mine = OwnedHandle::from_raw_handle(raw);
        let mut sids = [well_known(WinBuiltinAdministratorsSid)?, well_known(WinBuiltinPowerUsersSid)?];
        let drop = sids.each_mut().map(|s| SID_AND_ATTRIBUTES { Sid: s.as_mut_ptr().cast(), Attributes: 0 });
        let mut raw: HANDLE = null_mut();
        ok(CreateRestrictedToken(mine.as_raw_handle(), DISABLE_MAX_PRIVILEGE, drop.len() as u32, drop.as_ptr(), 0, null(), 0, null(), &mut raw))?;
        let token = OwnedHandle::from_raw_handle(raw);
        allow_user(&token)?;
        Ok(token)
    }
}

fn token_info(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<u64>> {
    unsafe {
        let mut len = 0u32;
        GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        ok(GetTokenInformation(token.as_raw_handle(), class, buf.as_mut_ptr().cast(), len, &mut len))?;
        Ok(buf)
    }
}

fn allow_user(token: &OwnedHandle) -> io::Result<()> {
    let user = token_info(token, TokenUser)?;
    let dacl = token_info(token, TokenDefaultDacl)?;
    unsafe {
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: GENERIC_ALL,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: NO_INHERITANCE,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_USER,
                ptstrName: (*(user.as_ptr() as *const TOKEN_USER)).User.Sid.cast(),
            },
        };
        let mut acl: *mut ACL = null_mut();
        let e = SetEntriesInAclW(1, &entry, (*(dacl.as_ptr() as *const TOKEN_DEFAULT_DACL)).DefaultDacl, &mut acl);
        if e != 0 {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
        let new = TOKEN_DEFAULT_DACL { DefaultDacl: acl };
        let set = ok(SetTokenInformation(token.as_raw_handle(), TokenDefaultDacl, (&raw const new).cast(), size_of_val(&new) as u32));
        LocalFree(acl.cast());
        set
    }
}

fn job() -> io::Result<OwnedHandle> {
    unsafe {
        let raw = CreateJobObjectW(null(), null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        ok(SetInformationJobObject(raw, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32))?;
        Ok(job)
    }
}

fn rest_of(line: &[u16]) -> Option<Vec<u16>> {
    let mark: Vec<u16> = format!(" {ARG} ").encode_utf16().collect();
    let at = line.windows(mark.len()).position(|w| w == mark)?;
    Some(line[at + mark.len()..].iter().copied().chain([0]).collect())
}

fn launch(exe: &OsStr) -> io::Result<u32> {
    let mut line = unsafe {
        let p = GetCommandLineW();
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        rest_of(std::slice::from_raw_parts(p, len)).ok_or(io::ErrorKind::InvalidInput)?
    };
    let exe: Vec<u16> = exe.encode_wide().chain([0]).collect();
    let token = reduced_token()?;
    let job = job()?;
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = size_of_val(&si) as u32;
        si.dwFlags = STARTF_USESTDHANDLES;
        si.hStdInput = io::stdin().as_raw_handle();
        si.hStdOutput = io::stdout().as_raw_handle();
        si.hStdError = io::stderr().as_raw_handle();
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let flags = CREATE_NO_WINDOW | CREATE_SUSPENDED;
        ok(CreateProcessAsUserW(token.as_raw_handle(), exe.as_ptr(), line.as_mut_ptr(), null(), null(), 1, flags, null(), null(), &si, &mut pi))?;
        let process = OwnedHandle::from_raw_handle(pi.hProcess);
        let thread = OwnedHandle::from_raw_handle(pi.hThread);
        if let Err(e) = ok(AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle())) {
            TerminateProcess(process.as_raw_handle(), 1);
            return Err(e);
        }
        if ResumeThread(thread.as_raw_handle()) == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        if WaitForSingleObject(process.as_raw_handle(), INFINITE) != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0;
        ok(GetExitCodeProcess(process.as_raw_handle(), &mut code))?;
        Ok(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_is_kept_as_quoted() {
        let line = r#""C:\My Apps\localwi.exe" --unprivileged "C:\a b\postgres.exe" -D "C:\a b\data" -p 5432"#;
        let rest = rest_of(&line.encode_utf16().collect::<Vec<_>>()).unwrap();
        assert_eq!(String::from_utf16(&rest).unwrap(), "\"C:\\a b\\postgres.exe\" -D \"C:\\a b\\data\" -p 5432\0");
        assert!(rest_of(&"localwi.exe --mcp".encode_utf16().collect::<Vec<_>>()).is_none());
    }

    #[test]
    fn goes_through_localwi_with_the_same_arguments_and_folder() {
        let mut cmd = Command::new(r"C:\pg\postgres.exe");
        cmd.args(["-p", "5432"]).current_dir(r"C:\pg").env("A", "1");
        let out = through_localwi(&cmd, std::path::Path::new(r"C:\localwi.exe")).unwrap();
        assert_eq!(out.get_program(), r"C:\localwi.exe");
        assert_eq!(out.get_args().collect::<Vec<_>>(), [ARG, r"C:\pg\postgres.exe", "-p", "5432"]);
        assert_eq!(out.get_current_dir(), Some(std::path::Path::new(r"C:\pg")));
        assert_eq!(out.get_envs().count(), 1);
    }

    #[test]
    fn reduced_token_is_no_administrator() {
        let token = reduced_token().unwrap();
        let mut sid = well_known(WinBuiltinAdministratorsSid).unwrap();
        let mut member = 1;
        unsafe {
            let mut raw: HANDLE = null_mut();
            ok(DuplicateToken(token.as_raw_handle(), SecurityIdentification, &mut raw)).unwrap();
            let check = OwnedHandle::from_raw_handle(raw);
            ok(CheckTokenMembership(check.as_raw_handle(), sid.as_mut_ptr().cast(), &mut member)).unwrap();
        }
        assert_eq!(member, 0);
    }
}
