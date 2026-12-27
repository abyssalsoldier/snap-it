//! Screen capture.
//!
//! Still screenshots capture once per explicit user action (GDI `BitBlt` on
//! Windows, ScreenCaptureKit / CoreGraphics on macOS). Continuous capture for
//! recording lives in the `record` crate.
//!
//! All coordinates are physical pixels in virtual-screen space (origin at the
//! primary monitor's top-left, +X right, +Y down).

use snapit_gfx::{tiny_skia::Pixmap, Rect};

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;
#[cfg(windows)]
pub mod uia;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(target_os = "macos")]
pub mod ax;
#[cfg(target_os = "macos")]
pub use ax as uia;

pub type Error = String;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub rect: Rect,
    pub work: Rect,
    pub primary: bool,
    pub dpi: u32,
    pub handle: isize,
}

impl Monitor {
    pub fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }
}

#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub rect: Rect,
    pub title: String,
    /// The client area (screen coordinates). Inside `rect` but outside this is
    /// the title bar and frame. Empty when unknown.
    pub client: Rect,
    /// Visible child-control rectangles, used for control-level snapping.
    pub children: Vec<Rect>,
}

pub fn monitor_at(mons: &[Monitor], x: i32, y: i32) -> Option<&Monitor> {
    mons.iter().find(|m| m.rect.contains(x, y)).or_else(|| mons.iter().find(|m| m.primary))
}

pub fn capture_fullscreen(cursor: bool) -> Result<(Pixmap, Rect), Error> {
    let r = virtual_screen();
    capture_rect(r, cursor).map(|p| (p, r))
}

/// The rectangle under (x, y): the topmost window containing it, or with
/// `controls` its smallest child control containing it.
pub fn pick_at(wins: &[WindowInfo], x: i32, y: i32, controls: bool) -> Option<Rect> {
    let w = wins.iter().find(|w| w.rect.contains(x, y))?;
    if controls {
        if let Some(c) = w.children.iter().find(|c| c.contains(x, y)) {
            return c.intersect(w.rect);
        }
    }
    Some(w.rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_monitors_and_virtual_screen() {
        let mons = monitors();
        assert!(!mons.is_empty());
        let vs = virtual_screen();
        for m in &mons {
            assert_eq!(m.rect.union(vs), vs);
        }
    }

    #[cfg(windows)]
    #[test]
    fn captures_a_small_rect() {
        let pm = capture_rect(Rect::new(0, 0, 32, 16), true).unwrap();
        assert_eq!((pm.width(), pm.height()), (32, 16));
        assert!(pm.data().as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    }

    #[test]
    fn pick_prefers_children_when_asked() {
        let w = WindowInfo {
            hwnd: 1,
            rect: Rect::new(0, 0, 100, 100),
            title: String::new(),
            client: Rect::new(0, 0, 100, 100),
            children: vec![Rect::new(10, 10, 20, 20)],
        };
        let wins = [w];
        assert_eq!(pick_at(&wins, 15, 15, true), Some(Rect::new(10, 10, 20, 20)));
        assert_eq!(pick_at(&wins, 15, 15, false), Some(Rect::new(0, 0, 100, 100)));
        assert_eq!(pick_at(&wins, 200, 15, false), None);
    }

    #[test]
    fn monitor_at_falls_back_to_primary() {
        let mons = [
            Monitor { rect: Rect::new(0, 0, 1920, 1080), work: Rect::new(0, 24, 1920, 1056), primary: true, dpi: 192, handle: 1 },
            Monitor { rect: Rect::new(1920, 0, 1920, 1080), work: Rect::new(1920, 0, 1920, 1080), primary: false, dpi: 96, handle: 2 },
        ];
        assert_eq!(monitor_at(&mons, 100, 100).unwrap().handle, 1);
        assert_eq!(monitor_at(&mons, 2000, 100).unwrap().handle, 2);
        assert_eq!(monitor_at(&mons, -500, -500).unwrap().handle, 1);
    }
}
