//! Windows windowing helpers complementing `ui/mod.rs`.

use super::event::{CursorKind, Key, Modifiers};

pub fn current_modifiers() -> Modifiers {
    Modifiers {
        ctrl: super::key_down(0x11),
        shift: super::key_down(0x10),
        alt: super::key_down(0x12),
        meta: super::key_down(0x5B) || super::key_down(0x5C),
    }
}

pub fn cursor_resource(kind: CursorKind) -> windows::core::PCWSTR {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS,
        IDC_SIZENWSE, IDC_SIZEWE,
    };
    match kind {
        CursorKind::Arrow => IDC_ARROW,
        CursorKind::Cross => IDC_CROSS,
        CursorKind::Hand => IDC_HAND,
        CursorKind::IBeam => IDC_IBEAM,
        CursorKind::SizeWE => IDC_SIZEWE,
        CursorKind::SizeNS => IDC_SIZENS,
        CursorKind::SizeNWSE => IDC_SIZENWSE,
        CursorKind::SizeNESW => IDC_SIZENESW,
        CursorKind::SizeAll => IDC_SIZEALL,
    }
}

pub fn key_from_wparam(wp: usize) -> Key {
    Key::from_vk(wp as u32)
}
