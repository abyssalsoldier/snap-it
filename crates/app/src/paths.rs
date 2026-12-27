//! Where Snap It keeps its settings, history and screenshots.
//!
//! Portable mode: if a file named `portable` sits next to the executable, everything
//! lives beside the exe instead of in the OS app-data / Pictures folders.

use std::path::PathBuf;
use std::sync::OnceLock;

#[cfg(windows)]
use windows::Win32::System::Com::CoTaskMemFree;
#[cfg(windows)]
use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn portable() -> bool {
    static P: OnceLock<bool> = OnceLock::new();
    *P.get_or_init(|| exe_dir().join("portable").exists())
}

/// `SNAPIT_HOME` (used by the self-test) redirects all data into one folder.
fn home_override() -> Option<PathBuf> {
    std::env::var_os("SNAPIT_HOME").map(PathBuf::from)
}

#[cfg(windows)]
pub fn config_dir() -> PathBuf {
    if let Some(h) = home_override() {
        return h.join("data");
    }
    if portable() {
        return exe_dir().join("data");
    }
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(exe_dir);
    base.join("SnapIt")
}

#[cfg(target_os = "macos")]
pub fn config_dir() -> PathBuf {
    if let Some(h) = home_override() {
        return h.join("data");
    }
    if portable() {
        return exe_dir().join("data");
    }
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
        .unwrap_or_else(exe_dir)
        .join("SnapIt")
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn config_dir() -> PathBuf {
    if let Some(h) = home_override() {
        return h.join("data");
    }
    if portable() {
        return exe_dir().join("data");
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(exe_dir)
        .join("SnapIt")
}

/// Per-user cache directory (used for IPC socket and single-instance lockfile on macOS).
#[cfg(target_os = "macos")]
pub fn cache_dir() -> PathBuf {
    if let Some(h) = home_override() {
        return h.join("cache");
    }
    if portable() {
        return exe_dir().join("cache");
    }
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Library").join("Caches"))
        .unwrap_or_else(std::env::temp_dir)
        .join("SnapIt")
}

pub fn settings_file() -> PathBuf {
    config_dir().join("settings.toml")
}

pub fn history_file() -> PathBuf {
    config_dir().join("history.jsonl")
}

#[cfg(windows)]
fn pictures_dir() -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

#[cfg(windows)]
pub fn default_save_dir() -> PathBuf {
    if let Some(h) = home_override() {
        return h.join("Screenshots");
    }
    if portable() {
        return exe_dir().join("Screenshots");
    }
    pictures_dir()
        .or_else(|| std::env::var_os("USERPROFILE").map(|u| PathBuf::from(u).join("Pictures")))
        .unwrap_or_else(exe_dir)
        .join("Snap It")
}

#[cfg(target_os = "macos")]
pub fn default_save_dir() -> PathBuf {
    if let Some(h) = home_override() {
        return h.join("Screenshots");
    }
    if portable() {
        return exe_dir().join("Screenshots");
    }
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Pictures"))
        .unwrap_or_else(exe_dir)
        .join("Snap It")
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn default_save_dir() -> PathBuf {
    if let Some(h) = home_override() {
        return h.join("Screenshots");
    }
    if portable() {
        return exe_dir().join("Screenshots");
    }
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Pictures"))
        .unwrap_or_else(exe_dir)
        .join("Snap It")
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn macos_paths_follow_apple_conventions() {
        // Only check structure when SNAPIT_HOME is unset.
        if std::env::var_os("SNAPIT_HOME").is_none() && !portable() {
            let cfg = config_dir();
            assert!(cfg.ends_with("Library/Application Support/SnapIt"), "got {cfg:?}");
            let cache = cache_dir();
            assert!(cache.ends_with("Library/Caches/SnapIt"), "got {cache:?}");
            let pics = default_save_dir();
            assert!(pics.ends_with("Pictures/Snap It"), "got {pics:?}");
        }
    }
}
