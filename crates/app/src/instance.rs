//! Coordination between copies of Snap It.
//!
//! - Windows: named kernel objects (`Local\SnapIt.SingleInstance` mutex,
//!   `Local\SnapIt.Instance` shared memory, `Local\SnapIt.Quit` and
//!   `Local\SnapIt.Activate` events).
//! - macOS: `flock` lockfile + `instance.json` info file + Unix domain socket
//!   (`~/Library/Caches/SnapIt/ipc.sock`) for quit/activate/CLI-arg forwarding.
//!
//! A second launch without arguments therefore never just vanishes: it reminds the
//! user that Snap It is running, or, if it is a newer or different copy, takes over.

#[cfg(windows)]
use windows::core::{w, PCWSTR};
#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM};
#[cfg(windows)]
use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, FILE_MAP_WRITE, PAGE_READWRITE};
#[cfg(windows)]
use windows::Win32::System::Threading::{CreateEventW, OpenEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

#[cfg(windows)]
const QUIT_EVENT: PCWSTR = w!("Local\\SnapIt.Quit");
#[cfg(windows)]
const ACTIVATE_EVENT: PCWSTR = w!("Local\\SnapIt.Activate");
#[cfg(windows)]
const INFO_MAP: PCWSTR = w!("Local\\SnapIt.Instance");
/// Room for "version\0exe path\0" in UTF-16.
#[cfg(windows)]
const INFO_BYTES: usize = 4096;

#[cfg(windows)]
pub const WM_APP_QUIT: u32 = WM_APP + 7;
#[cfg(windows)]
pub const WM_APP_ACTIVATE: u32 = WM_APP + 9;

/// The copy that is already running, as it described itself.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Running {
    pub version: String,
    pub exe: String,
}

fn this_exe() -> String {
    std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// What a second launch without arguments should do.
#[derive(Clone, Debug, PartialEq)]
pub enum SecondLaunch {
    /// Remind the user that the running copy is there.
    Activate,
    /// Replace the running copy without asking (this one is a newer version).
    TakeOver { updated_from: String },
    /// A different copy, not newer (or an older copy that can't say): ask first.
    Ask { running: Option<Running> },
}

pub fn decide(running: Option<Running>, me_exe: &str, me_version: &str) -> SecondLaunch {
    #[cfg(windows)]
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    #[cfg(not(windows))]
    let same = |a: &str, b: &str| a == b;
    match running {
        Some(r) if crate::integration::is_newer(me_version, &r.version) => SecondLaunch::TakeOver { updated_from: r.version },
        Some(r) if same(&r.exe, me_exe) => SecondLaunch::Activate,
        other => SecondLaunch::Ask { running: other },
    }
}

pub fn decide_now() -> SecondLaunch {
    decide(running(), &this_exe(), env!("CARGO_PKG_VERSION"))
}

// ---------------- Windows ----------------

#[cfg(windows)]
fn signal(name: PCWSTR) -> bool {
    match unsafe { OpenEventW(EVENT_MODIFY_STATE, false, name) } {
        Ok(ev) => unsafe {
            let ok = SetEvent(ev).is_ok();
            let _ = CloseHandle(ev);
            ok
        },
        // Nothing running (or a copy too old to listen): nothing to signal.
        Err(_) => false,
    }
}

/// Asks the running copy to exit cleanly (as the tray's Exit does).
#[cfg(windows)]
pub fn signal_quit() -> bool {
    signal(QUIT_EVENT)
}

/// Tells the running copy that the user started Snap It again (it shows Settings).
#[cfg(windows)]
pub fn signal_activate() -> bool {
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(windows::Win32::UI::WindowsAndMessaging::ASFW_ANY);
    }
    signal(ACTIVATE_EVENT)
}

/// Turns the quit and activate events into messages for the main window.
#[cfg(windows)]
pub fn watch(main: HWND) {
    let (Ok(quit), Ok(activate)) = (unsafe { CreateEventW(None, false, false, QUIT_EVENT) }, unsafe { CreateEventW(None, false, false, ACTIVATE_EVENT) }) else { return };
    let (quit, activate, main) = (quit.0 as isize, activate.0 as isize, main.0 as isize);
    let _ = std::thread::Builder::new().name("snapit-instance".into()).spawn(move || {
        let handles = [HANDLE(quit as *mut _), HANDLE(activate as *mut _)];
        loop {
            let r = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
            let msg = match r.0.wrapping_sub(WAIT_OBJECT_0.0) {
                0 => WM_APP_QUIT,
                1 => WM_APP_ACTIVATE,
                _ => return,
            };
            if unsafe { PostMessageW(Some(HWND(main as *mut _)), msg, WPARAM(0), LPARAM(0)) }.is_err() || msg == WM_APP_QUIT {
                return;
            }
        }
    });
}

/// Publishes this copy's version and exe path for later launches (call once it owns the mutex).
#[cfg(windows)]
pub fn publish() {
    let text = format!("{}\0{}\0", env!("CARGO_PKG_VERSION"), this_exe());
    let words: Vec<u16> = text.encode_utf16().take(INFO_BYTES / 2).collect();
    unsafe {
        let Ok(map) = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, INFO_BYTES as u32, INFO_MAP) else { return };
        let view = MapViewOfFile(map, FILE_MAP_WRITE, 0, 0, INFO_BYTES);
        if view.Value.is_null() {
            return;
        }
        std::ptr::copy_nonoverlapping(words.as_ptr(), view.Value as *mut u16, words.len());
        let _ = UnmapViewOfFile(view);
    }
}

/// Reads what the running copy published.
#[cfg(windows)]
pub fn running() -> Option<Running> {
    unsafe {
        let map = OpenFileMappingW(FILE_MAP_READ.0, false, INFO_MAP).ok()?;
        let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, INFO_BYTES);
        let out = (!view.Value.is_null()).then(|| {
            let words = std::slice::from_raw_parts(view.Value as *const u16, INFO_BYTES / 2);
            parse_info(words)
        });
        if !view.Value.is_null() {
            let _ = UnmapViewOfFile(view);
        }
        let _ = CloseHandle(map);
        out.flatten()
    }
}

#[cfg(windows)]
fn parse_info(words: &[u16]) -> Option<Running> {
    let mut parts = words.split(|&c| c == 0).map(String::from_utf16_lossy);
    let version = parts.next().filter(|v| !v.is_empty())?;
    let exe = parts.next().unwrap_or_default();
    Some(Running { version, exe })
}

/// Asks the running copy to exit and waits (up to `ms`) to inherit the single-instance
/// mutex. Returns true once this copy owns it.
#[cfg(windows)]
pub fn take_over(mutex: HANDLE, ms: u32) -> bool {
    signal_quit();
    let r = unsafe { WaitForSingleObject(mutex, ms) };
    r == WAIT_OBJECT_0 || r == WAIT_ABANDONED
}

// ---------------- macOS (flock + Unix domain socket) ----------------

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::fs::{File, OpenOptions};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    pub fn lock_path() -> PathBuf {
        crate::paths::cache_dir().join("instance.lock")
    }

    pub fn socket_path() -> PathBuf {
        crate::paths::cache_dir().join("ipc.sock")
    }

    pub fn info_path() -> PathBuf {
        crate::paths::cache_dir().join("instance.json")
    }

    /// Holds the exclusive `flock` on `instance.lock` for the lifetime of the process.
    pub struct InstanceLock {
        _file: File,
    }

    impl Drop for InstanceLock {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(socket_path());
            let _ = std::fs::remove_file(info_path());
        }
    }

    pub fn try_acquire() -> Option<InstanceLock> {
        let dir = crate::paths::cache_dir();
        std::fs::create_dir_all(&dir).ok()?;
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(lock_path())
            .ok()?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            Some(InstanceLock { _file: file })
        } else {
            None
        }
    }

    pub fn publish() {
        let dir = crate::paths::cache_dir();
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let info = Running {
            version: env!("CARGO_PKG_VERSION").to_string(),
            exe: this_exe(),
        };
        let Ok(json) = serde_json::to_vec(&info) else { return };
        let path = info_path();
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    pub fn running() -> Option<Running> {
        let data = std::fs::read(info_path()).ok()?;
        serde_json::from_slice(&data).ok()
    }

    #[derive(Debug, PartialEq)]
    pub enum IpcMsg {
        Quit,
        Activate,
        Args(Vec<String>),
    }

    pub fn format_ipc(msg: &IpcMsg) -> String {
        match msg {
            IpcMsg::Quit => "QUIT\n".to_string(),
            IpcMsg::Activate => "ACTIVATE\n".to_string(),
            IpcMsg::Args(args) => {
                let json = serde_json::to_string(args).unwrap_or_else(|_| "[]".to_string());
                format!("ARGS {json}\n")
            }
        }
    }

    pub fn parse_ipc(line: &str) -> Option<IpcMsg> {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "QUIT" {
            Some(IpcMsg::Quit)
        } else if trimmed == "ACTIVATE" {
            Some(IpcMsg::Activate)
        } else if let Some(rest) = trimmed.strip_prefix("ARGS ") {
            serde_json::from_str::<Vec<String>>(rest).ok().map(IpcMsg::Args)
        } else {
            None
        }
    }

    fn send(msg: &IpcMsg) -> bool {
        let Ok(mut stream) = UnixStream::connect(socket_path()) else {
            return false;
        };
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        stream.write_all(format_ipc(msg).as_bytes()).is_ok()
    }

    pub fn signal_quit() -> bool {
        send(&IpcMsg::Quit)
    }

    pub fn signal_activate() -> bool {
        send(&IpcMsg::Activate)
    }

    pub fn forward_args(args: &[String]) -> bool {
        send(&IpcMsg::Args(args.to_vec()))
    }

    pub fn take_over(ms: u32) -> Option<InstanceLock> {
        signal_quit();
        let deadline = Instant::now() + Duration::from_millis(ms as u64);
        while Instant::now() < deadline {
            if let Some(lock) = try_acquire() {
                return Some(lock);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }

    pub fn watch(
        on_quit: impl Fn() + Send + 'static,
        on_activate: impl Fn() + Send + 'static,
        on_args: impl Fn(Vec<String>) + Send + 'static,
    ) {
        let sock = socket_path();
        if let Some(dir) = sock.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::remove_file(&sock);
        let Ok(listener) = UnixListener::bind(&sock) else {
            crate::log(&format!("instance: could not bind {}", sock.display()));
            return;
        };
        let _ = std::thread::Builder::new().name("snapit-instance".into()).spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).is_ok() {
                    match parse_ipc(&line) {
                        Some(IpcMsg::Quit) => {
                            on_quit();
                            return;
                        }
                        Some(IpcMsg::Activate) => on_activate(),
                        Some(IpcMsg::Args(args)) => on_args(args),
                        None => {}
                    }
                }
            }
        });
    }
}

#[cfg(target_os = "macos")]
#[allow(unused_imports)]
pub use mac::{forward_args, publish, running, signal_activate, signal_quit, take_over, try_acquire, watch, InstanceLock};

#[cfg(test)]
mod tests {
    use super::*;

    fn r(v: &str, exe: &str) -> Option<Running> {
        Some(Running { version: v.into(), exe: exe.into() })
    }

    #[test]
    fn second_launch_decisions() {
        #[cfg(windows)]
        let me = r"C:\Users\x\AppData\Local\Programs\Snap It\snapit.exe";
        #[cfg(not(windows))]
        let me = "/Applications/Snap It.app/Contents/MacOS/snapit";
        #[cfg(windows)]
        assert_eq!(decide(r("0.3.0", &me.to_uppercase()), me, "0.3.0"), SecondLaunch::Activate);
        #[cfg(not(windows))]
        assert_eq!(decide(r("0.3.0", me), me, "0.3.0"), SecondLaunch::Activate);
        assert_eq!(decide(r("0.2.0", "/old/snapit"), me, "0.3.0"), SecondLaunch::TakeOver { updated_from: "0.2.0".into() });
        assert!(matches!(decide(r("0.3.0", "/other/snapit"), me, "0.3.0"), SecondLaunch::Ask { .. }));
        assert_eq!(decide(None, me, "0.3.0"), SecondLaunch::Ask { running: None });
    }

    #[cfg(windows)]
    #[test]
    fn info_round_trip() {
        let words: Vec<u16> = "0.3.0\0C:\\x\\snapit.exe\0\0\0".encode_utf16().collect();
        assert_eq!(parse_info(&words), r("0.3.0", r"C:\x\snapit.exe"));
        assert_eq!(parse_info(&[0, 0, 0]), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ipc_messages_round_trip() {
        use mac::{format_ipc, parse_ipc, IpcMsg};
        assert_eq!(parse_ipc(&format_ipc(&IpcMsg::Quit)), Some(IpcMsg::Quit));
        assert_eq!(parse_ipc(&format_ipc(&IpcMsg::Activate)), Some(IpcMsg::Activate));
        let args = IpcMsg::Args(vec!["--capture".into(), "region".into(), "/path/with spaces/a.png".into()]);
        assert_eq!(parse_ipc(&format_ipc(&args)), Some(args));
        assert_eq!(parse_ipc("UNKNOWN\n"), None);
    }
}
