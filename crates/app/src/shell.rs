//! Asking the OS shell to show things. We never launch arbitrary processes ourselves;
//! the OS opens folders, files, and URLs with the user's default handlers.

use std::path::Path;

#[cfg(windows)]
use windows::core::{HSTRING, PCWSTR};
#[cfg(windows)]
use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, ShellExecuteW};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Opens a folder in Explorer (Windows) or Finder (macOS). Refuses anything that isn't a
/// directory, so a hand-edited settings path can never turn "Open folder" into launching a file.
#[cfg(windows)]
pub fn open_folder(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    if !dir.is_dir() {
        crate::log(&format!("not a folder, refusing to open: {}", dir.display()));
        return;
    }
    let p = HSTRING::from(dir.as_os_str());
    unsafe {
        ShellExecuteW(None, &HSTRING::from("explore"), &p, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

#[cfg(target_os = "macos")]
pub fn open_folder(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    if !dir.is_dir() {
        crate::log(&format!("not a folder, refusing to open: {}", dir.display()));
        return;
    }
    let _ = std::process::Command::new("/usr/bin/open").arg(dir).spawn();
}

/// Opens Explorer / Finder with `file` selected.
#[cfg(windows)]
pub fn show_in_folder(file: &Path) {
    let p = HSTRING::from(file.as_os_str());
    unsafe {
        let pidl = ILCreateFromPathW(&p);
        if pidl.is_null() {
            if let Some(d) = file.parent() {
                open_folder(d);
            }
            return;
        }
        let _ = SHOpenFolderAndSelectItems(pidl, None, 0);
        ILFree(Some(pidl));
    }
}

#[cfg(target_os = "macos")]
pub fn show_in_folder(file: &Path) {
    if file.exists() {
        let _ = std::process::Command::new("/usr/bin/open").arg("-R").arg(file).spawn();
    } else if let Some(d) = file.parent() {
        open_folder(d);
    }
}

/// Opens a file with the user's default application.
#[cfg(target_os = "macos")]
#[allow(dead_code)]
pub fn open_file(file: &Path) {
    if !file.exists() {
        return;
    }
    let _ = std::process::Command::new("/usr/bin/open").arg(file).spawn();
}

/// Opens Windows Settings > Accessibility > Keyboard (where the Print Screen key can be
/// taken back from the Snipping Tool). A fixed URI; nothing user-supplied is passed.
#[cfg(windows)]
pub fn open_keyboard_settings() {
    unsafe {
        ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from("ms-settings:easeofaccess-keyboard"), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// Opens macOS System Settings > Keyboard Shortcuts.
#[cfg(target_os = "macos")]
pub fn open_keyboard_settings() {
    let _ = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.Keyboard-Settings.extension")
        .spawn();
}

/// Opens macOS System Settings > Privacy & Security > Screen Recording.
#[cfg(target_os = "macos")]
#[allow(dead_code)]
pub fn open_screen_recording_settings() {
    let _ = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
        .spawn();
}

/// Opens macOS System Settings > Privacy & Security > Accessibility.
#[cfg(target_os = "macos")]
#[allow(dead_code)]
pub fn open_accessibility_settings() {
    let _ = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn();
}

/// Opens an https URL in the default browser. Anything else is refused.
#[cfg(windows)]
pub fn open_url(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    unsafe {
        ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

#[cfg(target_os = "macos")]
pub fn open_url(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    let _ = std::process::Command::new("/usr/bin/open").arg(url).spawn();
}
