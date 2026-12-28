//! Platform-neutral UI event, input, cursor, and window style types.
//!
//! Shared by both the Windows (`ui/platform/win.rs`) and macOS (`ui/platform/mac.rs`)
//! windowing backends so custom-drawn UI code never needs raw `WM_*` constants.

use snapit_gfx::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Modifiers {
    pub const NONE: Modifiers = Modifiers { ctrl: false, shift: false, alt: false, meta: false };

    /// Primary command shortcut modifier: `Cmd` (or `Ctrl`) on macOS, `Ctrl` on Windows/Linux.
    #[inline]
    pub fn primary(self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.meta || self.ctrl
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.ctrl
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    A, B, C, D, E, F, G, H, I, J, K, L, M,
    N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    Digit0, Digit1, Digit2, Digit3, Digit4,
    Digit5, Digit6, Digit7, Digit8, Digit9,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
    Enter,
    Escape,
    Tab,
    Space,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Left,
    Right,
    Up,
    Down,
    Plus,
    Minus,
    Comma,
    Period,
    BracketLeft,
    BracketRight,
    Unknown(u32),
}

impl Key {
    /// Converts a Win32 virtual-key code into a platform-neutral [`Key`].
    pub fn from_vk(vk: u32) -> Key {
        match vk {
            0x08 => Key::Backspace,
            0x09 => Key::Tab,
            0x0D => Key::Enter,
            0x1B => Key::Escape,
            0x20 => Key::Space,
            0x21 => Key::PageUp,
            0x22 => Key::PageDown,
            0x23 => Key::End,
            0x24 => Key::Home,
            0x25 => Key::Left,
            0x26 => Key::Up,
            0x27 => Key::Right,
            0x28 => Key::Down,
            0x2D => Key::Insert,
            0x2E => Key::Delete,
            0x30 => Key::Digit0,
            0x31 => Key::Digit1,
            0x32 => Key::Digit2,
            0x33 => Key::Digit3,
            0x34 => Key::Digit4,
            0x35 => Key::Digit5,
            0x36 => Key::Digit6,
            0x37 => Key::Digit7,
            0x38 => Key::Digit8,
            0x39 => Key::Digit9,
            0x41..=0x5A => Key::from_ascii_upper(vk as u8),
            0x70 => Key::F1,
            0x71 => Key::F2,
            0x72 => Key::F3,
            0x73 => Key::F4,
            0x74 => Key::F5,
            0x75 => Key::F6,
            0x76 => Key::F7,
            0x77 => Key::F8,
            0x78 => Key::F9,
            0x79 => Key::F10,
            0x7A => Key::F11,
            0x7B => Key::F12,
            0xBB | 0x6B => Key::Plus,
            0xBD | 0x6D => Key::Minus,
            0xBC => Key::Comma,
            0xBE => Key::Period,
            0xDB => Key::BracketLeft,
            0xDD => Key::BracketRight,
            other => Key::Unknown(other),
        }
    }

    fn from_ascii_upper(b: u8) -> Key {
        match b {
            b'A' => Key::A, b'B' => Key::B, b'C' => Key::C, b'D' => Key::D,
            b'E' => Key::E, b'F' => Key::F, b'G' => Key::G, b'H' => Key::H,
            b'I' => Key::I, b'J' => Key::J, b'K' => Key::K, b'L' => Key::L,
            b'M' => Key::M, b'N' => Key::N, b'O' => Key::O, b'P' => Key::P,
            b'Q' => Key::Q, b'R' => Key::R, b'S' => Key::S, b'T' => Key::T,
            b'U' => Key::U, b'V' => Key::V, b'W' => Key::W, b'X' => Key::X,
            b'Y' => Key::Y, b'Z' => Key::Z,
            _ => Key::Unknown(b as u32),
        }
    }

    /// Converts a macOS virtual key code (Carbon `kVK_*`) into a [`Key`].
    pub fn from_mac_keycode(code: u16) -> Key {
        match code {
            0x00 => Key::A,
            0x01 => Key::S,
            0x02 => Key::D,
            0x03 => Key::F,
            0x04 => Key::H,
            0x05 => Key::G,
            0x06 => Key::Z,
            0x07 => Key::X,
            0x08 => Key::C,
            0x09 => Key::V,
            0x0B => Key::B,
            0x0C => Key::Q,
            0x0D => Key::W,
            0x0E => Key::E,
            0x0F => Key::R,
            0x10 => Key::Y,
            0x11 => Key::T,
            0x12 => Key::Digit1,
            0x13 => Key::Digit2,
            0x14 => Key::Digit3,
            0x15 => Key::Digit4,
            0x16 => Key::Digit6,
            0x17 => Key::Digit5,
            0x18 => Key::Plus,
            0x19 => Key::Digit9,
            0x1A => Key::Digit7,
            0x1B => Key::Minus,
            0x1C => Key::Digit8,
            0x1D => Key::Digit0,
            0x1E => Key::BracketRight,
            0x1F => Key::O,
            0x20 => Key::U,
            0x21 => Key::BracketLeft,
            0x22 => Key::I,
            0x23 => Key::P,
            0x24 | 0x4C => Key::Enter,
            0x25 => Key::L,
            0x26 => Key::J,
            0x28 => Key::K,
            0x2B => Key::Comma,
            0x2D => Key::N,
            0x2E => Key::M,
            0x2F => Key::Period,
            0x30 => Key::Tab,
            0x31 => Key::Space,
            0x33 => Key::Backspace,
            0x35 => Key::Escape,
            0x60 => Key::F5,
            0x61 => Key::F6,
            0x62 => Key::F7,
            0x63 => Key::F3,
            0x64 => Key::F8,
            0x65 => Key::F9,
            0x67 => Key::F11,
            0x6D => Key::F10,
            0x6F => Key::F12,
            0x72 => Key::Insert,
            0x73 => Key::Home,
            0x74 => Key::PageUp,
            0x75 => Key::Delete,
            0x76 => Key::F4,
            0x77 => Key::End,
            0x78 => Key::F2,
            0x79 => Key::PageDown,
            0x7A => Key::F1,
            0x7B => Key::Left,
            0x7C => Key::Right,
            0x7D => Key::Down,
            0x7E => Key::Up,
            other => Key::Unknown(other as u32),
        }
    }

    /// Maps a [`Key`] to the closest Win32 virtual-key code (used by shared shortcut handlers).
    pub fn to_vk(self) -> u32 {
        match self {
            Key::A => b'A' as u32, Key::B => b'B' as u32, Key::C => b'C' as u32, Key::D => b'D' as u32,
            Key::E => b'E' as u32, Key::F => b'F' as u32, Key::G => b'G' as u32, Key::H => b'H' as u32,
            Key::I => b'I' as u32, Key::J => b'J' as u32, Key::K => b'K' as u32, Key::L => b'L' as u32,
            Key::M => b'M' as u32, Key::N => b'N' as u32, Key::O => b'O' as u32, Key::P => b'P' as u32,
            Key::Q => b'Q' as u32, Key::R => b'R' as u32, Key::S => b'S' as u32, Key::T => b'T' as u32,
            Key::U => b'U' as u32, Key::V => b'V' as u32, Key::W => b'W' as u32, Key::X => b'X' as u32,
            Key::Y => b'Y' as u32, Key::Z => b'Z' as u32,
            Key::Digit0 => b'0' as u32, Key::Digit1 => b'1' as u32, Key::Digit2 => b'2' as u32,
            Key::Digit3 => b'3' as u32, Key::Digit4 => b'4' as u32, Key::Digit5 => b'5' as u32,
            Key::Digit6 => b'6' as u32, Key::Digit7 => b'7' as u32, Key::Digit8 => b'8' as u32,
            Key::Digit9 => b'9' as u32,
            Key::F1 => 0x70, Key::F2 => 0x71, Key::F3 => 0x72, Key::F4 => 0x73,
            Key::F5 => 0x74, Key::F6 => 0x75, Key::F7 => 0x76, Key::F8 => 0x77,
            Key::F9 => 0x78, Key::F10 => 0x79, Key::F11 => 0x7A, Key::F12 => 0x7B,
            Key::Enter => 0x0D, Key::Escape => 0x1B, Key::Tab => 0x09, Key::Space => 0x20,
            Key::Backspace => 0x08, Key::Delete => 0x2E, Key::Insert => 0x2D,
            Key::Home => 0x24, Key::End => 0x23, Key::PageUp => 0x21, Key::PageDown => 0x22,
            Key::Left => 0x25, Key::Up => 0x26, Key::Right => 0x27, Key::Down => 0x28,
            Key::Plus => 0xBB, Key::Minus => 0xBD, Key::Comma => 0xBC, Key::Period => 0xBE,
            Key::BracketLeft => 0xDB, Key::BracketRight => 0xDD,
            Key::Char(c) => c.to_ascii_uppercase() as u32,
            Key::Unknown(v) => v,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorKind {
    #[default]
    Arrow,
    Cross,
    Hand,
    IBeam,
    SizeWE,
    SizeNS,
    SizeNWSE,
    SizeNESW,
    SizeAll,
}

/// Platform-neutral window creation options.
#[derive(Clone, Debug)]
pub struct WindowStyle {
    pub class: &'static str,
    pub title: String,
    /// Initial frame in top-left physical screen pixels.
    pub rect: Rect,
    pub borderless: bool,
    pub topmost: bool,
    /// Overlay above menu bar & Dock (`NSScreenSaverWindowLevel` on macOS).
    pub overlay: bool,
    /// Floating utility / pin window (`NSFloatingWindowLevel` on macOS).
    pub floating: bool,
    pub no_activate: bool,
    /// Passes all mouse events through to windows underneath (recording border).
    pub click_through: bool,
    pub resizable: bool,
    pub minimizable: bool,
    pub transparent: bool,
}

impl Default for WindowStyle {
    fn default() -> Self {
        Self {
            class: "SnapItWindow",
            title: "Snap It".into(),
            rect: Rect::new(100, 100, 800, 600),
            borderless: false,
            topmost: false,
            overlay: false,
            floating: false,
            no_activate: false,
            click_through: false,
            resizable: true,
            minimizable: true,
            transparent: false,
        }
    }
}

/// Platform-neutral event delivered to window handlers.
#[derive(Clone, Debug)]
pub enum UiEvent {
    Create,
    Show,
    Close,
    Destroy,
    Resize { w: i32, h: i32 },
    DpiChanged { scale: f32 },
    Paint,
    MouseMove { x: i32, y: i32, mods: Modifiers },
    MouseDown { button: MouseButton, x: i32, y: i32, mods: Modifiers, clicks: u8 },
    MouseUp { button: MouseButton, x: i32, y: i32, mods: Modifiers },
    MouseLeave,
    Wheel { delta: i32, x: i32, y: i32, mods: Modifiers },
    KeyDown { key: Key, vk: u32, mods: Modifiers, repeat: bool },
    KeyUp { key: Key, vk: u32, mods: Modifiers },
    Char { ch: char, mods: Modifiers },
    Timer { id: usize },
    FocusGained,
    FocusLost,
    ThemeChanged,
    ContextMenu { x: i32, y: i32 },
    Command { id: u16 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_mapping_roundtrip() {
        assert_eq!(Key::from_mac_keycode(0x00), Key::A);
        assert_eq!(Key::from_mac_keycode(0x00).to_vk(), b'A' as u32);
        assert_eq!(Key::from_mac_keycode(0x35), Key::Escape);
        assert_eq!(Key::from_mac_keycode(0x35).to_vk(), 0x1B);
        assert_eq!(Key::from_vk(0x0D), Key::Enter);
        assert_eq!(Key::from_vk(b'Z' as u32), Key::Z);
    }

    #[test]
    fn modifiers_primary_semantics() {
        let mut m = Modifiers::NONE;
        assert!(!m.primary());
        m.ctrl = true;
        assert!(m.primary());
        let mut cmd = Modifiers::NONE;
        cmd.meta = true;
        assert_eq!(cmd.primary(), cfg!(target_os = "macos"));
    }
}
