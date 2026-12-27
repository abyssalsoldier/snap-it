//! Pin to screen: an always-on-top floating copy of an image.
//! Drag to move · wheel to zoom · Ctrl+wheel for opacity · double-click or Esc to close.

use snapit_gfx::tiny_skia::{FilterQuality, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};
use snapit_gfx::{Rect, Rgba};
#[cfg(windows)]
use windows::core::HSTRING;
#[cfg(windows)]
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetWindowRect, LoadCursorW, SetCursor,
    SetLayeredWindowAttributes, SetWindowPos, TrackPopupMenu, HTCLIENT, IDC_SIZEALL,
    LWA_ALPHA, MF_POPUP, MF_SEPARATOR, MF_STRING, SWP_NOACTIVATE, SWP_NOZORDER,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_CHAR, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_SIZE, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

#[cfg(windows)]
use super::{backbuffer, Handler};
use super::backbuffer::Backbuffer;
use super::Win;
#[cfg(target_os = "macos")]
use super::event::{CursorKind, Key, MouseButton, UiEvent, WindowStyle};
#[cfg(target_os = "macos")]
use super::platform::mac::{self, MacHandler, WinHandle};
use crate::app::{self, Command};

#[cfg(windows)]
type Owner = HWND;
#[cfg(not(windows))]
type Owner = isize;

struct Pin {
    img: Pixmap,
    zoom: f32,
    opacity: u8,
    bb: Option<Backbuffer>,
    size: (i32, i32),
    #[cfg(windows)]
    drag: Option<(POINT, RECT)>,
    #[cfg(not(windows))]
    drag: Option<((i32, i32), Rect)>,
}

pub fn open(image: Pixmap, at: Option<Rect>) {
    let (w, h) = (image.width() as i32, image.height() as i32);
    let r = match at {
        Some(r) => Rect::new(r.x, r.y, w, h),
        None => {
            #[cfg(windows)]
            let (cx, cy) = {
                let mut p = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut p);
                }
                (p.x, p.y)
            };
            #[cfg(not(windows))]
            let (cx, cy) = crate::commands::cursor();
            Rect::new(cx - w / 2, cy - h / 2, w, h)
        }
    };
    // Keep at least part of it on a monitor.
    let vs = snapit_capture::virtual_screen();
    let r = Rect::new(r.x.clamp(vs.x - w + 40, vs.right() - 40), r.y.clamp(vs.y, vs.bottom() - 40), w, h);
    let pin = Pin { img: image, zoom: 1.0, opacity: 255, bb: None, size: (w, h), drag: None };
    #[cfg(windows)]
    match super::create("SnapItPin", WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED, WS_POPUP, "Snap It pin", r, None, Box::new(pin)) {
        Ok(hwnd) => {
            unsafe {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            }
            super::show(hwnd, false);
        }
        Err(e) => crate::log(&format!("pin: {e}")),
    }
    #[cfg(target_os = "macos")]
    {
        let style = WindowStyle {
            class: "SnapItPin",
            title: "Snap It pin".into(),
            rect: r,
            borderless: true,
            floating: true,
            topmost: true,
            resizable: false,
            minimizable: false,
            ..Default::default()
        };
        match mac::create_window(style, Box::new(pin)) {
            Ok(h) => {
                mac::set_window_opacity(h, 1.0);
                mac::show(h, true);
            }
            Err(e) => crate::log(&format!("pin: {e}")),
        }
    }
}

const M_COPY: usize = 1;
const M_SAVE: usize = 2;
const M_EDIT: usize = 3;
const M_ACTUAL: usize = 4;
const M_CLOSE: usize = 5;
const M_OPACITY: usize = 10; // + percent/10

impl Pin {
    #[cfg(windows)]
    fn resize(&mut self, hwnd: Owner, zoom: f32, anchor: Option<POINT>) {
        let zoom = zoom.clamp(0.1, 8.0);
        let (w, h) = (((self.img.width() as f32) * zoom).round().max(16.0) as i32, ((self.img.height() as f32) * zoom).round().max(16.0) as i32);
        let mut wr = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut wr);
        }
        // Zoom around the cursor (or the centre).
        let (ax, ay) = anchor.map(|p| (p.x, p.y)).unwrap_or(((wr.left + wr.right) / 2, (wr.top + wr.bottom) / 2));
        let fx = (ax - wr.left) as f32 / (wr.right - wr.left).max(1) as f32;
        let fy = (ay - wr.top) as f32 / (wr.bottom - wr.top).max(1) as f32;
        let x = ax - (w as f32 * fx) as i32;
        let y = ay - (h as f32 * fy) as i32;
        self.zoom = zoom;
        unsafe {
            let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    #[cfg(target_os = "macos")]
    fn resize(&mut self, hwnd: Owner, zoom: f32, anchor: Option<(i32, i32)>) {
        let zoom = zoom.clamp(0.1, 8.0);
        let (w, h) = (((self.img.width() as f32) * zoom).round().max(16.0) as i32, ((self.img.height() as f32) * zoom).round().max(16.0) as i32);
        let Some(wr) = mac::window_frame(WinHandle(hwnd)) else { return };
        let (ax, ay) = anchor.unwrap_or((wr.x + wr.w / 2, wr.y + wr.h / 2));
        let fx = (ax - wr.x) as f32 / wr.w.max(1) as f32;
        let fy = (ay - wr.y) as f32 / wr.h.max(1) as f32;
        let x = ax - (w as f32 * fx) as i32;
        let y = ay - (h as f32 * fy) as i32;
        self.zoom = zoom;
        self.size = (w, h);
        mac::set_window_frame(WinHandle(hwnd), Rect::new(x, y, w, h));
    }

    fn set_opacity(&mut self, hwnd: Owner, a: u8) {
        self.opacity = a.max(30);
        #[cfg(windows)]
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), self.opacity, LWA_ALPHA);
        }
        #[cfg(target_os = "macos")]
        mac::set_window_opacity(WinHandle(hwnd), self.opacity as f64 / 255.0);
    }

    fn render(&mut self) {
        let (w, h) = (self.size.0.max(1) as u32, self.size.1.max(1) as u32);
        Backbuffer::ensure(&mut self.bb, w, h);
        let Some(bb) = self.bb.as_mut() else { return };
        let mut pm = bb.pixmap();
        pm.fill(Rgba::rgb(40, 40, 40).color());
        let (sx, sy) = (w as f32 / self.img.width() as f32, h as f32 / self.img.height() as f32);
        let q = if self.zoom >= 1.5 { FilterQuality::Nearest } else { FilterQuality::Bicubic };
        pm.draw_pixmap(0, 0, self.img.as_ref(), &PixmapPaint { quality: q, ..Default::default() }, Transform::from_scale(sx, sy), None);
        if let Some(r) = snapit_gfx::tiny_skia::Rect::from_xywh(0.5, 0.5, w as f32 - 1.0, h as f32 - 1.0) {
            pm.stroke_path(&PathBuilder::from_rect(r), &Rgba::rgb(56, 152, 248).with_alpha(200).paint(), &Stroke { width: 1.0, ..Default::default() }, Transform::identity(), None);
        }
    }

    #[cfg(windows)]
    fn owner(w: &Win) -> Owner { w.hwnd }
    #[cfg(not(windows))]
    fn owner(w: &Win) -> Owner { w.handle.0 }

    fn menu(&mut self, w: &mut Win) {
        let owner = Self::owner(w);
        #[cfg(windows)]
        let id = unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            let add = |m, id: usize, s: &str| {
                let _ = AppendMenuW(m, MF_STRING, id, &HSTRING::from(s));
            };
            add(m, M_COPY, "Copy\tCtrl+C");
            add(m, M_SAVE, "Save as…");
            add(m, M_EDIT, "Open in editor");
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            add(m, M_ACTUAL, "Actual size");
            if let Ok(o) = CreatePopupMenu() {
                for pct in [100, 80, 60, 40] {
                    add(o, M_OPACITY + pct / 10, &format!("{pct}%"));
                }
                let _ = AppendMenuW(m, MF_POPUP, o.0 as usize, &HSTRING::from("Opacity"));
            }
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            add(m, M_CLOSE, "Close\tEsc");
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let r = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, owner, None);
            let _ = DestroyMenu(m);
            r.0 as usize
        };
        #[cfg(target_os = "macos")]
        let id = mac::popup_menu(&[
            (M_COPY, "Copy (Cmd+C)"),
            (M_SAVE, "Save as…"),
            (M_EDIT, "Open in editor"),
            (0, "---"),
            (M_ACTUAL, "Actual size"),
            (M_OPACITY + 10, "Opacity: 100%"),
            (M_OPACITY + 8, "Opacity: 80%"),
            (M_OPACITY + 6, "Opacity: 60%"),
            (M_OPACITY + 4, "Opacity: 40%"),
            (0, "---"),
            (M_CLOSE, "Close (Esc)"),
        ]);
        match id {
            M_COPY => {
                let _ = crate::clipboard::set_image(&self.img);
            }
            M_SAVE => {
                let s = app::settings();
                if let Some(p) = super::dialogs::save_image(Some(owner), &s.save_dir().join(format!("Pinned.{}", s.format.ext()))) {
                    let fmt = snapit_gfx::io::Format::from_path(&p).unwrap_or(s.format);
                    if let Err(e) = snapit_gfx::io::save(&self.img, &p, fmt, s.jpeg_quality) {
                        super::dialogs::info(Some(owner), "Snap It", &e);
                    }
                }
            }
            M_EDIT => app::post(Command::OpenEditor { image: self.img.clone(), path: None }),
            M_ACTUAL => self.resize(owner, 1.0, None),
            M_CLOSE => w.close(),
            i if (M_OPACITY + 4..=M_OPACITY + 10).contains(&i) => self.set_opacity(owner, (((i - M_OPACITY) * 10) as f32 * 2.55) as u8),
            _ => {}
        }
    }
}

#[cfg(windows)]
impl Handler for Pin {
    fn snapshot(&self) -> Option<Pixmap> {
        self.bb.as_ref()?.to_pixmap()
    }

    fn message(&mut self, w: &mut Win, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => {
                let (cw, ch) = ((lp.0 & 0xFFFF) as i32, ((lp.0 >> 16) & 0xFFFF) as i32);
                self.size = (cw, ch);
                w.invalidate();
                Some(LRESULT(0))
            }
            WM_PAINT => {
                self.render();
                backbuffer::paint(w.hwnd, self.bb.as_ref());
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
                unsafe {
                    if let Ok(c) = LoadCursorW(None, IDC_SIZEALL) {
                        SetCursor(Some(c));
                    }
                }
                Some(LRESULT(1))
            }
            WM_LBUTTONDOWN => {
                let mut p = POINT::default();
                let mut r = RECT::default();
                unsafe {
                    let _ = GetCursorPos(&mut p);
                    let _ = GetWindowRect(w.hwnd, &mut r);
                    SetCapture(w.hwnd);
                }
                self.drag = Some((p, r));
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                if let Some((p0, r0)) = self.drag {
                    let mut p = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut p);
                        let _ = SetWindowPos(w.hwnd, None, r0.left + p.x - p0.x, r0.top + p.y - p0.y, 0, 0, SWP_NOZORDER | SWP_NOACTIVATE | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE);
                    }
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                self.drag = None;
                unsafe {
                    let _ = ReleaseCapture();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDBLCLK | WM_MBUTTONUP => {
                w.close();
                Some(LRESULT(0))
            }
            WM_RBUTTONUP => {
                self.menu(w);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
                if super::ctrl() {
                    let a = self.opacity as i32 + if delta > 0 { 20 } else { -20 };
                    self.set_opacity(w.hwnd, a.clamp(30, 255) as u8);
                } else {
                    let mut p = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut p);
                    }
                    let z = self.zoom * if delta > 0 { 1.15 } else { 1.0 / 1.15 };
                    self.resize(w.hwnd, z, Some(p));
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                match wp.0 as u16 {
                    0x1B => w.close(),
                    0x43 if super::ctrl() => {
                        let _ = crate::clipboard::set_image(&self.img);
                    }
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_CHAR => Some(LRESULT(0)),
            WM_DESTROY => None,
            _ => None,
        }
    }
}

#[cfg(target_os = "macos")]
impl MacHandler for Pin {
    fn snapshot(&self) -> Option<Pixmap> {
        self.bb.as_ref()?.to_pixmap()
    }

    fn event(&mut self, w: &mut Win, ev: UiEvent) {
        match ev {
            UiEvent::Create | UiEvent::Show | UiEvent::Paint | UiEvent::Resize { .. } => {
                self.size = w.client_size();
                self.render();
                if let Some(bb) = self.bb.as_ref() {
                    w.present(bb);
                }
            }
            UiEvent::MouseDown { button: MouseButton::Left, clicks, .. } => {
                if clicks >= 2 {
                    w.close();
                    return;
                }
                if let Some(wr) = mac::window_frame(w.handle) {
                    self.drag = Some((crate::commands::cursor(), wr));
                }
            }
            UiEvent::MouseMove { .. } => {
                w.set_cursor(CursorKind::SizeAll);
                if let Some((p0, r0)) = self.drag {
                    let p = crate::commands::cursor();
                    mac::set_window_frame(w.handle, Rect::new(r0.x + p.0 - p0.0, r0.y + p.1 - p0.1, r0.w, r0.h));
                }
            }
            UiEvent::MouseUp { button: MouseButton::Left, .. } => {
                self.drag = None;
            }
            UiEvent::MouseDown { button: MouseButton::Middle, .. } => {
                w.close();
            }
            UiEvent::MouseDown { button: MouseButton::Right, .. } => {
                self.menu(w);
            }
            UiEvent::Wheel { delta, mods, .. } => {
                if mods.primary() {
                    let a = self.opacity as i32 + if delta > 0 { 20 } else { -20 };
                    self.set_opacity(w.handle.0, a.clamp(30, 255) as u8);
                } else {
                    let p = crate::commands::cursor();
                    let z = self.zoom * if delta > 0 { 1.15 } else { 1.0 / 1.15 };
                    self.resize(w.handle.0, z, Some(p));
                    w.invalidate();
                }
            }
            UiEvent::KeyDown { key: Key::Escape, .. } => w.close(),
            UiEvent::KeyDown { key: Key::C, mods, .. } if mods.primary() => {
                let _ = crate::clipboard::set_image(&self.img);
            }
            _ => {}
        }
    }
}
