//! Control channel, used by `localwi --mcp` (mcp/) for actions and live state

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::settings::app_data_dir;

pub struct Request {
    pub method: String,
    pub params: Value,
    pub reply: mpsc::Sender<Result<Value, String>>,
}

pub type Queue = Arc<Mutex<VecDeque<Request>>>;

const REPLY_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_LINE: u64 = 1024 * 1024;

pub fn info_file() -> PathBuf {
    app_data_dir().join("control.json")
}

fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn new_token() -> String {
    use rand_core::{OsRng, RngCore};
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    crate::certs::hex(&b)
}

fn write_info(port: u16, token: &str) -> Result<(), String> {
    let protected = crate::certs::protect(token.as_bytes())?;
    let text = json!({"port": port, "pid": std::process::id(), "token": crate::certs::hex(&protected), "protected": cfg!(windows)}).to_string();
    std::fs::create_dir_all(app_data_dir()).map_err(|e| e.to_string())?;
    crate::platform::write_private(&info_file(), text.as_bytes()).map_err(|e| e.to_string())
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    s.len().is_multiple_of(2).then_some(())?;
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

fn read_info() -> Option<(u16, u32, String)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(info_file()).ok()?).ok()?;
    let port = u16::try_from(v.get("port")?.as_u64()?).ok()?;
    let pid = u32::try_from(v.get("pid")?.as_u64()?).ok()?;
    let token = crate::certs::unprotect(&unhex(v.get("token")?.as_str()?)?).ok()?;
    Some((port, pid, String::from_utf8(token).ok()?))
}

pub struct Channel {
    pub queue: Queue,
    closed: Arc<AtomicBool>,
}

impl Channel {
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        stop();
        if let Ok(mut q) = self.queue.lock() {
            for r in q.drain(..) {
                let _ = r.reply.send(Err(OFF.into()));
            }
        }
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.close();
    }
}

const OFF: &str = "AI tools (MCP) are turned off in Localwi.";

pub fn start(ctx: eframe::egui::Context) -> Option<Channel> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    listener.set_nonblocking(true).ok()?;
    let token = new_token();
    if let Err(e) = write_info(port, &token) {
        eprintln!("control channel not started: {e}");
        return None;
    }
    let queue: Queue = Default::default();
    let closed = Arc::new(AtomicBool::new(false));
    let (q, flag) = (queue.clone(), closed.clone());
    std::thread::spawn(move || {
        while !flag.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let (q, token, ctx, flag) = (q.clone(), token.clone(), ctx.clone(), flag.clone());
                    std::thread::spawn(move || serve(stream, &token, &q, &ctx, &flag));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(150)),
                Err(_) => std::thread::sleep(Duration::from_millis(500)),
            }
        }
    });
    Some(Channel { queue, closed })
}

pub fn stop() {
    if read_info().is_some_and(|(_, pid, _)| pid == std::process::id()) {
        let _ = std::fs::remove_file(info_file());
    }
}

fn serve(stream: TcpStream, token: &str, queue: &Queue, ctx: &eframe::egui::Context, closed: &AtomicBool) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Ok(mut out) = stream.try_clone() else { return };
    let mut line = String::new();
    if BufReader::new(stream.take(MAX_LINE)).read_line(&mut line).is_err() {
        return;
    }
    let r = if closed.load(Ordering::SeqCst) { Err(OFF.to_string()) } else { handle_raw(&line, token, queue, ctx) };
    let answer = match r {
        Ok(v) => json!({"ok": v}),
        Err(e) => json!({"error": e}),
    };
    let _ = writeln!(out, "{answer}");
}

fn handle_raw(line: &str, token: &str, queue: &Queue, ctx: &eframe::egui::Context) -> Result<Value, String> {
    let msg: Value = serde_json::from_str(line).map_err(|_| "not JSON".to_string())?;
    if !msg.get("token").and_then(Value::as_str).is_some_and(|t| same_token(t, token)) {
        return Err("wrong token".into());
    }
    let method = msg.get("method").and_then(Value::as_str).ok_or("no method")?.to_string();
    if method == "ping" {
        return Ok(json!({"pid": std::process::id()}));
    }
    let (tx, rx) = mpsc::channel();
    queue.lock().map_err(|_| "busy")?.push_back(Request { method, params: msg.get("params").cloned().unwrap_or(Value::Null), reply: tx });
    ctx.request_repaint();
    rx.recv_timeout(REPLY_TIMEOUT).map_err(|_| "Localwi didn't answer in time.".to_string())?
}

pub fn request(method: &str, params: Value) -> Result<Value, String> {
    let (port, _, token) = read_info().ok_or("Localwi isn't open.")?;
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|_| "Localwi isn't open.".to_string())?;
    let _ = s.set_read_timeout(Some(REPLY_TIMEOUT + Duration::from_secs(5)));
    writeln!(s, "{}", json!({"token": token, "method": method, "params": params})).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s.take(MAX_LINE)).read_line(&mut line).map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&line).map_err(|_| "Localwi gave no answer.".to_string())?;
    match (v.get("ok"), v.get("error").and_then(Value::as_str)) {
        (Some(ok), _) => Ok(ok.clone()),
        (_, Some(e)) => Err(e.to_string()),
        _ => Err("Localwi gave no answer.".into()),
    }
}

pub fn is_open() -> bool {
    request("ping", Value::Null).is_ok()
}

pub fn ensure_open() -> Result<(), String> {
    if is_open() {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let command = || {
        let mut cmd = std::process::Command::new(&exe);
        // Its own stdio: the MCP's stdout is the protocol.
        cmd.arg("--background").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        crate::platform::own_group(&mut cmd);
        cmd
    };
    // Windows: outlive the AI client's job object when it allows that (CREATE_BREAKAWAY_FROM_JOB
    // | CREATE_NEW_PROCESS_GROUP); otherwise start it plainly.
    #[cfg(windows)]
    let started = {
        use std::os::windows::process::CommandExt;
        keep_stdio_private();
        command().creation_flags(0x0100_0000 | 0x0000_0200).spawn().or_else(|_| command().creation_flags(0x0000_0200).spawn())
    };
    #[cfg(not(windows))]
    let started = command().spawn();
    started.map_err(|e| format!("Couldn't open Localwi: {e}"))?;
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(300));
        if is_open() {
            return Ok(());
        }
    }
    Err("Localwi was opened but didn't get ready within 20 seconds.".into())
}

/// Windows hands every inheritable handle to a new process. The app opened by the MCP would
/// keep the AI client's stdio pipes open (the client would wait for them to close), so this
/// process's own stdio stops being inheritable; the app gets NUL instead.
#[cfg(windows)]
fn keep_stdio_private() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    for h in [std::io::stdin().as_raw_handle(), std::io::stdout().as_raw_handle(), std::io::stderr().as_raw_handle()] {
        if !h.is_null() {
            unsafe {
                SetHandleInformation(h as _, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_hex() {
        assert!(same_token("abc", "abc"));
        assert!(!same_token("abc", "abd") && !same_token("abc", "abcd"));
        let t = new_token();
        assert_eq!(t.len(), 64);
        assert_ne!(t, new_token());
        assert_eq!(unhex(&crate::certs::hex(&[0, 15, 255])).unwrap(), [0, 15, 255]);
        assert!(unhex("abc").is_none() && unhex("zz").is_none());
    }

    /// Writes control.json in the app data folder of the test build: run alone.
    #[test]
    #[ignore = "binds a port and writes usr/control.json; run alone: cargo test closing_ -- --ignored"]
    fn closing_stops_listening() {
        let ch = start(eframe::egui::Context::default()).unwrap();
        let (port, pid, _) = read_info().unwrap();
        assert_eq!(pid, std::process::id());
        assert!(is_open());
        ch.close();
        assert!(read_info().is_none(), "control.json removed");
        std::thread::sleep(Duration::from_millis(400));
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err(), "port closed");
    }

    #[test]
    fn requests_need_the_token() {
        let ctx = eframe::egui::Context::default();
        let queue: Queue = Default::default();
        assert_eq!(handle_raw(r#"{"token":"x","method":"ping"}"#, "secret", &queue, &ctx).unwrap_err(), "wrong token");
        assert!(handle_raw("nope", "secret", &queue, &ctx).is_err());
        assert!(handle_raw(r#"{"token":"secret","method":"ping"}"#, "secret", &queue, &ctx).unwrap()["pid"].is_u64());
        // Other methods wait for the UI thread.
        let q = queue.clone();
        let worker = std::thread::spawn(move || loop {
            if let Some(r) = q.lock().unwrap().pop_front() {
                let _ = r.reply.send(Ok(json!({"method": r.method, "params": r.params})));
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        });
        let v = handle_raw(r#"{"token":"secret","method":"status","params":{"a":1}}"#, "secret", &queue, &ctx).unwrap();
        worker.join().unwrap();
        assert_eq!(v, json!({"method": "status", "params": {"a": 1}}));
    }
}
