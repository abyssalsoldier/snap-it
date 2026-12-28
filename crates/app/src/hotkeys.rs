//! Global hotkeys via OS registration APIs only.
//!
//! EDR rule: never install low-level keyboard hooks (`SetWindowsHookEx` with
//! `WH_KEYBOARD_LL` on Windows, or `CGEventTap` / Accessibility listeners on macOS),
//! because those are classic keylogger signatures.
//! - Windows: `RegisterHotKey` delivers only registered chords as `WM_HOTKEY`.
//! - macOS: Carbon `RegisterEventHotKey` delivers only registered chords via
//!   `kEventHotKeyPressed` — requires zero Accessibility permissions.

#[cfg(windows)]
use windows::Win32::Foundation::HWND;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN,
};

// Cross-platform modifier bitflags (values match Win32 HOT_KEY_MODIFIERS).
pub const MOD_ALT_BIT: u32 = 0x0001;
pub const MOD_CTRL_BIT: u32 = 0x0002;
pub const MOD_SHIFT_BIT: u32 = 0x0004;
pub const MOD_SUPER_BIT: u32 = 0x0008;

/// A parsed chord such as `Ctrl+Shift+PrintScreen` or `Cmd+Shift+4`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub mods: u32,
    pub vk: u32,
}

const KEYS: &[(&str, u32)] = &[
    ("PrintScreen", 0x2C),
    ("Pause", 0x13),
    ("ScrollLock", 0x91),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Space", 0x20),
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Backspace", 0x08),
    ("Escape", 0x1B),
    ("Up", 0x26),
    ("Down", 0x28),
    ("Left", 0x25),
    ("Right", 0x27),
    ("`", 0xC0),
    ("-", 0xBD),
    ("=", 0xBB),
    ("[", 0xDB),
    ("]", 0xDD),
    (";", 0xBA),
    ("'", 0xDE),
    (",", 0xBC),
    (".", 0xBE),
    ("/", 0xBF),
    ("\\", 0xDC),
];

fn key_from_name(s: &str) -> Option<u32> {
    let up = s.to_ascii_uppercase();
    if let Some(&(_, vk)) = KEYS.iter().find(|(n, _)| n.eq_ignore_ascii_case(s)) {
        return Some(vk);
    }
    match up.as_str() {
        "PRTSC" | "PRINT" => return Some(0x2C),
        "ESC" => return Some(0x1B),
        "DEL" => return Some(0x2E),
        "INS" => return Some(0x2D),
        "RETURN" => return Some(0x0D),
        _ => {}
    }
    if up.len() == 1 {
        let c = up.as_bytes()[0];
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(c as u32);
        }
    }
    if let Some(n) = up.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    if let Some(n) = up.strip_prefix("NUMPAD").and_then(|n| n.parse::<u32>().ok()) {
        if n <= 9 {
            return Some(0x60 + n);
        }
    }
    None
}

pub fn key_name(vk: u32) -> String {
    if let Some((n, _)) = KEYS.iter().find(|(_, v)| *v == vk) {
        return n.to_string();
    }
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0x60..=0x69 => format!("Numpad{}", vk - 0x60),
        _ => format!("0x{vk:02X}"),
    }
}

impl Chord {
    pub fn parse(s: &str) -> Option<Chord> {
        let mut mods = 0;
        let mut vk = None;
        for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => mods |= MOD_CTRL_BIT,
                "alt" | "option" | "opt" => mods |= MOD_ALT_BIT,
                "shift" => mods |= MOD_SHIFT_BIT,
                "win" | "super" | "cmd" | "command" | "meta" => mods |= MOD_SUPER_BIT,
                _ => {
                    if vk.is_some() {
                        return None; // two non-modifier keys
                    }
                    vk = Some(key_from_name(part)?);
                }
            }
        }
        Some(Chord { mods, vk: vk? })
    }

    pub fn display(&self) -> String {
        #[cfg(target_os = "macos")]
        let names = [
            (MOD_CTRL_BIT, "Ctrl+"),
            (MOD_ALT_BIT, "Option+"),
            (MOD_SHIFT_BIT, "Shift+"),
            (MOD_SUPER_BIT, "Cmd+"),
        ];
        #[cfg(not(target_os = "macos"))]
        let names = [
            (MOD_CTRL_BIT, "Ctrl+"),
            (MOD_ALT_BIT, "Alt+"),
            (MOD_SHIFT_BIT, "Shift+"),
            (MOD_SUPER_BIT, "Win+"),
        ];
        let mut s = String::new();
        for (bit, name) in names {
            if self.mods & bit != 0 {
                s.push_str(name);
            }
        }
        s.push_str(&key_name(self.vk));
        s
    }
}

// ---------------- Windows ----------------

/// Registers each `(id, chord)`, returning the chords that failed
/// (usually because another app already owns them).
#[cfg(windows)]
pub fn register_all(hwnd: HWND, bindings: &[(u16, Chord)]) -> Vec<Chord> {
    let mut failed = Vec::new();
    for (id, c) in bindings {
        let mut mods = MOD_NOREPEAT;
        if c.mods & MOD_ALT_BIT != 0 {
            mods |= MOD_ALT;
        }
        if c.mods & MOD_CTRL_BIT != 0 {
            mods |= MOD_CONTROL;
        }
        if c.mods & MOD_SHIFT_BIT != 0 {
            mods |= MOD_SHIFT;
        }
        if c.mods & MOD_SUPER_BIT != 0 {
            mods |= MOD_WIN;
        }
        let ok = unsafe { RegisterHotKey(Some(hwnd), *id as i32, HOT_KEY_MODIFIERS(mods.0), c.vk) };
        if ok.is_err() {
            failed.push(*c);
        }
    }
    failed
}

#[cfg(windows)]
pub fn unregister_all(hwnd: HWND, bindings: &[(u16, Chord)]) {
    for (id, _) in bindings {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), *id as i32);
        }
    }
}

// ---------------- macOS (Carbon RegisterEventHotKey) ----------------

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock};

    type OSStatus = i32;
    type EventTargetRef = *mut c_void;
    type EventHandlerRef = *mut c_void;
    type EventHandlerCallRef = *mut c_void;
    type EventRef = *mut c_void;
    type EventHotKeyRef = *mut c_void;
    type EventHandlerUPP = extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OSStatus;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct EventTypeSpec {
        event_class: u32,
        event_kind: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct EventHotKeyID {
        signature: u32,
        id: u32,
    }

    const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
    const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
    const K_EVENT_PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
    const TYPE_EVENT_HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
    const HOTKEY_SIGNATURE: u32 = u32::from_be_bytes(*b"SNAP");

    // Carbon HIToolbox modifier masks.
    const CMD_KEY: u32 = 1 << 8;
    const SHIFT_KEY: u32 = 1 << 9;
    const OPTION_KEY: u32 = 1 << 11;
    const CONTROL_KEY: u32 = 1 << 12;

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        fn GetApplicationEventTarget() -> EventTargetRef;
        fn InstallEventHandler(
            target: EventTargetRef,
            handler: EventHandlerUPP,
            num_types: usize,
            list: *const EventTypeSpec,
            user_data: *mut c_void,
            out_ref: *mut EventHandlerRef,
        ) -> OSStatus;
        fn GetEventParameter(
            event: EventRef,
            name: u32,
            desired_type: u32,
            actual_type: *mut u32,
            buffer_size: usize,
            actual_size: *mut usize,
            data: *mut c_void,
        ) -> OSStatus;
        fn RegisterEventHotKey(
            hot_key_code: u32,
            hot_key_modifiers: u32,
            hot_key_id: EventHotKeyID,
            target: EventTargetRef,
            options: u32,
            out_ref: *mut EventHotKeyRef,
        ) -> OSStatus;
        fn UnregisterEventHotKey(hot_key: EventHotKeyRef) -> OSStatus;
    }

    type Callback = Box<dyn Fn(u16) + Send + Sync + 'static>;

    struct Registered {
        id: u16,
        href: usize,
    }

    static CALLBACK: OnceLock<Mutex<Option<Callback>>> = OnceLock::new();
    static HANDLER_INSTALLED: OnceLock<bool> = OnceLock::new();
    static REGISTERED: OnceLock<Mutex<Vec<Registered>>> = OnceLock::new();

    fn registered() -> &'static Mutex<Vec<Registered>> {
        REGISTERED.get_or_init(|| Mutex::new(Vec::new()))
    }

    pub fn set_callback(cb: impl Fn(u16) + Send + Sync + 'static) {
        let cell = CALLBACK.get_or_init(|| Mutex::new(None));
        if let Ok(mut g) = cell.lock() {
            *g = Some(Box::new(cb));
        }
    }

    extern "C" fn hotkey_handler(
        _next: EventHandlerCallRef,
        event: EventRef,
        _user_data: *mut c_void,
    ) -> OSStatus {
        let mut hk_id = EventHotKeyID { signature: 0, id: 0 };
        let status = unsafe {
            GetEventParameter(
                event,
                K_EVENT_PARAM_DIRECT_OBJECT,
                TYPE_EVENT_HOT_KEY_ID,
                std::ptr::null_mut(),
                std::mem::size_of::<EventHotKeyID>(),
                std::ptr::null_mut(),
                &mut hk_id as *mut _ as *mut c_void,
            )
        };
        if status == 0 && hk_id.signature == HOTKEY_SIGNATURE {
            if let Some(cell) = CALLBACK.get() {
                if let Ok(g) = cell.lock() {
                    if let Some(cb) = g.as_ref() {
                        cb(hk_id.id as u16);
                    }
                }
            }
        }
        0
    }

    fn ensure_handler() {
        HANDLER_INSTALLED.get_or_init(|| {
            let spec = EventTypeSpec {
                event_class: K_EVENT_CLASS_KEYBOARD,
                event_kind: K_EVENT_HOT_KEY_PRESSED,
            };
            let mut href: EventHandlerRef = std::ptr::null_mut();
            let status = unsafe {
                InstallEventHandler(
                    GetApplicationEventTarget(),
                    hotkey_handler,
                    1,
                    &spec,
                    std::ptr::null_mut(),
                    &mut href,
                )
            };
            status == 0
        });
    }

    fn carbon_mods(mods: u32) -> u32 {
        let mut out = 0;
        if mods & MOD_CTRL_BIT != 0 {
            out |= CONTROL_KEY;
        }
        if mods & MOD_ALT_BIT != 0 {
            out |= OPTION_KEY;
        }
        if mods & MOD_SHIFT_BIT != 0 {
            out |= SHIFT_KEY;
        }
        if mods & MOD_SUPER_BIT != 0 {
            out |= CMD_KEY;
        }
        out
    }

    /// Maps canonical virtual-key codes (Win32 VK) to macOS Carbon virtual key codes.
    pub fn vk_to_mac_keycode(vk: u32) -> Option<u32> {
        let code = match vk {
            // Letters (US ANSI layout key codes)
            0x41 => 0x00, // A
            0x53 => 0x01, // S
            0x44 => 0x02, // D
            0x46 => 0x03, // F
            0x48 => 0x04, // H
            0x47 => 0x05, // G
            0x5A => 0x06, // Z
            0x58 => 0x07, // X
            0x43 => 0x08, // C
            0x56 => 0x09, // V
            0x42 => 0x0B, // B
            0x51 => 0x0C, // Q
            0x57 => 0x0D, // W
            0x45 => 0x0E, // E
            0x52 => 0x0F, // R
            0x59 => 0x10, // Y
            0x54 => 0x11, // T
            0x4F => 0x1F, // O
            0x55 => 0x20, // U
            0x49 => 0x22, // I
            0x50 => 0x23, // P
            0x4C => 0x25, // L
            0x4A => 0x26, // J
            0x4B => 0x28, // K
            0x4E => 0x2D, // N
            0x4D => 0x2E, // M
            // Digits
            0x31 => 0x12, // 1
            0x32 => 0x13, // 2
            0x33 => 0x14, // 3
            0x34 => 0x15, // 4
            0x36 => 0x16, // 6
            0x35 => 0x17, // 5
            0x39 => 0x19, // 9
            0x37 => 0x1A, // 7
            0x38 => 0x1C, // 8
            0x30 => 0x1D, // 0
            // Punctuation
            0xBB => 0x18, // =
            0xBD => 0x1B, // -
            0xDD => 0x1E, // ]
            0xDB => 0x21, // [
            0xDE => 0x27, // '
            0xBA => 0x29, // ;
            0xDC => 0x2A, // \
            0xBC => 0x2B, // ,
            0xBF => 0x2C, // /
            0xBE => 0x2F, // .
            0xC0 => 0x32, // `
            // Control / nav keys
            0x0D => 0x24, // Enter/Return
            0x09 => 0x30, // Tab
            0x20 => 0x31, // Space
            0x08 => 0x33, // Backspace/Delete
            0x1B => 0x35, // Escape
            0x2E => 0x75, // Forward Delete
            0x24 => 0x73, // Home
            0x23 => 0x77, // End
            0x21 => 0x74, // PageUp
            0x22 => 0x79, // PageDown
            0x25 => 0x7B, // Left
            0x27 => 0x7C, // Right
            0x28 => 0x7D, // Down
            0x26 => 0x7E, // Up
            // Function keys (F1-F20)
            0x70 => 0x7A, // F1
            0x71 => 0x78, // F2
            0x72 => 0x63, // F3
            0x73 => 0x76, // F4
            0x74 => 0x60, // F5
            0x75 => 0x61, // F6
            0x76 => 0x62, // F7
            0x77 => 0x64, // F8
            0x78 => 0x65, // F9
            0x79 => 0x6D, // F10
            0x7A => 0x67, // F11
            0x7B => 0x6F, // F12
            0x7C => 0x69, // F13 (PrintScreen on Apple keyboards)
            0x7D => 0x6B, // F14
            0x7E => 0x71, // F15
            0x7F => 0x6A, // F16
            0x80 => 0x40, // F17
            0x81 => 0x4F, // F18
            0x82 => 0x50, // F19
            0x83 => 0x5A, // F20
            // Numpad
            0x60 => 0x52, // Numpad0
            0x61 => 0x53, // Numpad1
            0x62 => 0x54, // Numpad2
            0x63 => 0x55, // Numpad3
            0x64 => 0x56, // Numpad4
            0x65 => 0x57, // Numpad5
            0x66 => 0x58, // Numpad6
            0x67 => 0x59, // Numpad7
            0x68 => 0x5B, // Numpad8
            0x69 => 0x5C, // Numpad9
            // Map PrintScreen to F13 on macOS if a user kept the default Windows chord.
            0x2C => 0x69, // PrintScreen -> F13
            _ => return None,
        };
        Some(code)
    }

    pub fn register_all(bindings: &[(u16, Chord)]) -> Vec<Chord> {
        ensure_handler();
        let mut failed = Vec::new();
        let mut reg = registered().lock().unwrap_or_else(|e| e.into_inner());
        for (id, c) in bindings {
            let Some(kc) = vk_to_mac_keycode(c.vk) else {
                failed.push(*c);
                continue;
            };
            let hk_id = EventHotKeyID {
                signature: HOTKEY_SIGNATURE,
                id: *id as u32,
            };
            let mut href: EventHotKeyRef = std::ptr::null_mut();
            let status = unsafe {
                RegisterEventHotKey(
                    kc,
                    carbon_mods(c.mods),
                    hk_id,
                    GetApplicationEventTarget(),
                    0,
                    &mut href,
                )
            };
            if status == 0 && !href.is_null() {
                reg.push(Registered {
                    id: *id,
                    href: href as usize,
                });
            } else {
                failed.push(*c);
            }
        }
        failed
    }

    pub fn unregister_all(bindings: &[(u16, Chord)]) {
        let mut reg = registered().lock().unwrap_or_else(|e| e.into_inner());
        reg.retain(|entry| {
            let remove = bindings.is_empty() || bindings.iter().any(|(id, _)| *id == entry.id);
            if remove {
                unsafe {
                    let _ = UnregisterEventHotKey(entry.href as EventHotKeyRef);
                }
                false
            } else {
                true
            }
        });
    }
}

#[cfg(target_os = "macos")]
#[allow(dead_code)]
pub fn set_callback(cb: impl Fn(u16) + Send + Sync + 'static) {
    mac::set_callback(cb);
}

#[cfg(target_os = "macos")]
pub fn register_all(bindings: &[(u16, Chord)]) -> Vec<Chord> {
    mac::register_all(bindings)
}

#[cfg(target_os = "macos")]
pub fn unregister_all(bindings: &[(u16, Chord)]) {
    mac::unregister_all(bindings);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_chords() {
        let c = Chord::parse("ctrl + shift + prtsc").unwrap();
        assert_eq!(c.vk, 0x2C);
        assert_eq!(c.display(), "Ctrl+Shift+PrintScreen");
        assert_eq!(Chord::parse("Alt+F12").unwrap().mods, MOD_ALT_BIT);
        assert_eq!(Chord::parse("Option+F12").unwrap().mods, MOD_ALT_BIT);
        assert_eq!(Chord::parse("Cmd+Shift+4").unwrap().mods, MOD_SUPER_BIT | MOD_SHIFT_BIT);
        assert_eq!(Chord::parse("Super+Shift+S").unwrap().vk, b'S' as u32);
        assert_eq!(Chord::parse("Win+Shift+S").unwrap().vk, b'S' as u32);
        assert_eq!(Chord::parse("PrintScreen").unwrap().mods, 0);
        assert!(Chord::parse("Ctrl+").is_none());
        assert!(Chord::parse("A+B").is_none());
        assert!(Chord::parse("Ctrl+Nope").is_none());

        #[cfg(target_os = "macos")]
        {
            assert_eq!(Chord::parse("Option+F12").unwrap().display(), "Option+F12");
            assert_eq!(Chord::parse("Cmd+Shift+4").unwrap().display(), "Shift+Cmd+4");
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(Chord::parse("Alt+F12").unwrap().display(), "Alt+F12");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_keycode_mapping() {
        assert_eq!(mac::vk_to_mac_keycode(b'1' as u32), Some(0x12));
        assert_eq!(mac::vk_to_mac_keycode(b'4' as u32), Some(0x15));
        assert_eq!(mac::vk_to_mac_keycode(b'A' as u32), Some(0x00));
        assert_eq!(mac::vk_to_mac_keycode(0x70), Some(0x7A)); // F1
        assert_eq!(mac::vk_to_mac_keycode(0x7B), Some(0x6F)); // F12
        assert_eq!(mac::vk_to_mac_keycode(0x2C), Some(0x69)); // PrintScreen -> F13
        assert_eq!(mac::vk_to_mac_keycode(0xFF), None);
    }
}
