//! Window plumbing shared by every Snap It window.
//!
//! On Windows, [`create`] registers a class on first use and stores a boxed
//! [`Handler`] in the window's user data, routing messages through a `RefCell`.
//! On macOS, [`platform::mac`] provides the equivalent `NSWindow` + `NSView`
//! backend driven by [`event::UiEvent`].

pub mod backbuffer;
pub mod dialogs;
pub mod event;
pub mod icons;
pub mod platform;
pub mod editor;
pub mod history;
pub mod overlay;
pub mod pin;
pub mod qr_dialog;
pub mod settings_window;
pub mod text_caret;
pub mod text_input;
pub mod theme;
pub mod tool_options;
pub mod toolbar;
pub mod widgets;

#[cfg(windows)]
pub mod a11y;
#[cfg(windows)]
pub mod chrome;
#[cfg(windows)]
pub mod welcome;

/// Lightweight no-op accessibility stub for non-Windows builds.
#[cfg(not(windows))]
#[allow(dead_code)]
pub mod a11y {
    use snapit_gfx::Rect;

    pub mod vk {
        pub const VK_TAB: u32 = 0x09;
        pub const VK_RETURN: u32 = 0x0D;
        pub const VK_ESCAPE: u32 = 0x1B;
        pub const VK_SPACE: u32 = 0x20;
        pub const VK_PRIOR: u32 = 0x21;
        pub const VK_NEXT: u32 = 0x22;
        pub const VK_END: u32 = 0x23;
        pub const VK_HOME: u32 = 0x24;
        pub const VK_LEFT: u32 = 0x25;
        pub const VK_UP: u32 = 0x26;
        pub const VK_RIGHT: u32 = 0x27;
        pub const VK_DOWN: u32 = 0x28;
        pub const VK_DELETE: u32 = 0x2E;
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Role {
        Button,
        CheckBox,
        Edit,
        Hotkey,
        RadioButton,
        TabItem,
        ListItem,
        Text,
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct Node {
        pub key: u32,
        pub rect: Rect,
        pub role: Role,
        pub name: String,
        pub help: Option<String>,
        pub value: Option<String>,
        pub checked: Option<bool>,
        pub enabled: bool,
        pub offscreen: bool,
        pub tab_stop: bool,
        pub live: bool,
    }

    impl Node {
        pub fn new(key: u32, rect: Rect, role: Role, name: impl Into<String>) -> Node {
            Node {
                key,
                rect,
                role,
                name: name.into(),
                help: None,
                value: None,
                checked: None,
                enabled: true,
                offscreen: false,
                tab_stop: !matches!(role, Role::Text),
                live: false,
            }
        }
        pub fn help(mut self, s: impl Into<String>) -> Node { self.help = Some(s.into()); self }
        pub fn value(mut self, s: impl Into<String>) -> Node { self.value = Some(s.into()); self }
        pub fn checked(mut self, on: bool) -> Node { self.checked = Some(on); self }
        pub fn enabled(mut self, on: bool) -> Node { self.enabled = on; self }
        pub fn offscreen(mut self, on: bool) -> Node { self.offscreen = on; self }
        pub fn no_tab(mut self) -> Node { self.tab_stop = false; self }
        pub fn live(mut self) -> Node { self.live = true; self }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Action {
        Press,
        SetValue(String),
        Focus,
    }

    #[derive(Default)]
    pub struct Access {
        pub nodes: Vec<Node>,
        pub focus: Option<u32>,
        pub ring: bool,
    }

    impl Access {
        pub fn begin(&mut self) { self.nodes.clear(); }
        pub fn push(&mut self, n: Node) { self.nodes.push(n); }
        pub fn publish(&self, _hwnd: isize) {}
        pub fn set_focus(&mut self, key: Option<u32>) { self.focus = key; }
        pub fn get(&self, key: u32) -> Option<&Node> {
            self.nodes.iter().find(|n| n.key == key)
        }
        pub fn ring_rect(&self) -> Option<Rect> {
            if !self.ring {
                return None;
            }
            self.focus.and_then(|k| self.get(k)).filter(|n| !n.offscreen).map(|n| n.rect)
        }
        pub fn next(&self, back: bool) -> Option<u32> {
            let stops: Vec<u32> = self.nodes.iter().filter(|n| n.tab_stop && n.enabled).map(|n| n.key).collect();
            if stops.is_empty() {
                return None;
            }
            match self.focus.and_then(|k| stops.iter().position(|&x| x == k)) {
                Some(i) if back => Some(stops[(i + stops.len() - 1) % stops.len()]),
                Some(i) => Some(stops[(i + 1) % stops.len()]),
                None => Some(if back { *stops.last()? } else { stops[0] }),
            }
        }
    }

    pub fn forget(_hwnd: isize) {}
}

/// No-op custom titlebar chrome for platforms that use native window titlebars (macOS).
#[cfg(not(windows))]
#[allow(dead_code)]
pub mod chrome {
    use snapit_gfx::tiny_skia::PixmapMut;

    pub struct Chrome {
        pub hover: Option<u32>,
        pub reserve_right: i32,
    }

    impl Chrome {
        pub fn new(_max: bool, _min: bool, _pin: bool) -> Self { Self { hover: None, reserve_right: 0 } }
        pub fn init(_hwnd: isize) {}
        pub fn height(&self, _scale: f32) -> i32 { 0 }
        pub fn buttons_left(&self, w: i32, _scale: f32) -> i32 { w }
        pub fn draw(&self, _pm: &mut PixmapMut, _t: &super::theme::Theme, _hwnd: isize, _w: i32, _s: f32, _title: &str, _sub: Option<&str>, _badge: Option<&str>) {}
        pub fn a11y_nodes(&self, _hwnd: isize, _w: i32, _s: f32) -> Vec<super::a11y::Node> { Vec::new() }
        pub fn set_hover(&mut self, _hwnd: isize, _w: i32, _s: f32, _x: i32, _y: i32) -> bool { false }
        pub fn press(&mut self, _w: i32, _s: f32, _x: i32, _y: i32) -> bool { false }
        pub fn release(&mut self, _hwnd: isize, _w: i32, _s: f32, _x: i32, _y: i32) -> bool { false }
        pub fn mouse_leave(&mut self) {}
        pub fn a11y_invoke(_hwnd: isize, _k: u32) -> bool { false }
    }
}

#[cfg(target_os = "macos")]
pub mod welcome {
    pub const SETUP_VERSION: u32 = 1;

    pub fn is_first_run() -> bool {
        !crate::paths::settings_file().exists()
    }

    pub fn is_due(first_run: bool, s: &crate::settings::Settings) -> bool {
        first_run || s.setup_version < SETUP_VERSION
    }

    /// Screen Recording permission status on macOS.
    pub fn has_screen_permission() -> bool {
        snapit_capture::has_screen_permission()
    }

    /// Opens macOS System Settings -> Privacy & Security -> Screen Recording.
    pub fn open_screen_recording_settings() {
        crate::shell::open_screen_recording_settings();
    }

    pub fn open() {
        let s = crate::app::settings();
        if !has_screen_permission() {
            let _ = snapit_capture::request_screen_permission();
        }
        let body = if has_screen_permission() {
            "Screen Recording permission is granted.\n\nDefault shortcuts:\n• Ctrl+Shift+1 — Capture Region\n• Ctrl+Shift+2 — Capture Fullscreen\n• Ctrl+Shift+3 — Capture Active Window\n• Ctrl+Shift+4 — Record MP4\n\nUse the menu bar icon anytime to capture or open Settings."
        } else {
            "Snap It needs Screen Recording permission to capture your screen.\n\nOpen System Settings → Privacy & Security → Screen Recording, enable Snap It, then relaunch.\n\nDefault shortcuts:\n• Ctrl+Shift+1 — Capture Region\n• Ctrl+Shift+2 — Capture Fullscreen\n• Ctrl+Shift+3 — Capture Active Window\n• Ctrl+Shift+4 — Record MP4"
        };
        super::dialogs::info(None, "Welcome to Snap It", body);
        if s.setup_version < SETUP_VERSION {
            crate::app::update_settings(|st| st.setup_version = SETUP_VERSION);
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(unused_imports)]
pub use platform::mac::{
    broadcast_theme, close, create_window, dpi_scale, dump_window, headless, invalidate,
    set_headless, shift, show, window_title, ctrl, MacHandler, Win, WinHandle,
};

#[cfg(windows)]
mod win_impl {
    use std::cell::RefCell;
    use std::collections::HashSet;

    use snapit_gfx::Rect;
    use windows::core::{Result, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Accessibility::UiaRootObjectId;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, GetWindowTextW,
        LoadCursorW, RegisterClassExW, SetWindowLongPtrW, CREATESTRUCTW, CS_DBLCLKS, CS_HREDRAW,
        CS_VREDRAW, GWLP_USERDATA, IDC_ARROW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_GETOBJECT,
        WM_NCCREATE, WM_NCDESTROY, WNDCLASSEXW,
    };

    use super::{a11y, theme};

    pub use super::backbuffer::Backbuffer;

    pub struct Win {
        pub hwnd: HWND,
        close: bool,
    }

    impl Win {
        pub fn close(&mut self) {
            self.close = true;
        }
        pub fn invalidate(&self) {
            invalidate(self.hwnd, None);
        }
        pub fn dpi_scale(&self) -> f32 {
            dpi_scale(self.hwnd)
        }
    }

    pub trait Handler {
        /// Return `Some` to consume the message, `None` for default processing.
        fn message(&mut self, w: &mut Win, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT>;
        /// The last rendered frame, for the self-test's PNG dumps.
        fn snapshot(&self) -> Option<snapit_gfx::tiny_skia::Pixmap> {
            None
        }
        /// A screen reader (UI Automation) asked to operate the node `key` this window published
        /// with [`a11y::Access::publish`]. Delivered as a posted message, never re-entrantly.
        fn a11y_action(&mut self, _w: &mut Win, _key: u32, _action: a11y::Action) {}
    }

    /// Self-test: `lparam` is a `Box<PathBuf>`; the window saves its last frame there.
    pub const WM_SNAPIT_DUMP: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 90;

    /// Light/dark changed (Windows setting or Snap It's own). Every window gets it: the
    /// title bar is updated here, then the handler re-reads [`theme::current`].
    pub const WM_SNAPIT_THEME: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 94;

    /// Tells every Snap It window (all live on this thread) that the theme changed.
    pub fn broadcast_theme() {
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, PostMessageW};
        unsafe extern "system" fn post(h: HWND, _: LPARAM) -> windows::core::BOOL {
            unsafe {
                let _ = PostMessageW(Some(h), WM_SNAPIT_THEME, WPARAM(0), LPARAM(0));
            }
            windows::core::BOOL(1)
        }
        unsafe {
            let _ = EnumThreadWindows(GetCurrentThreadId(), Some(post), LPARAM(0));
        }
    }

    thread_local! {
        static HEADLESS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn set_headless(on: bool) {
        HEADLESS.with(|h| h.set(on));
    }

    pub fn headless() -> bool {
        HEADLESS.with(|h| h.get())
    }

    /// Shows a window (and optionally brings it to the front), unless running headless.
    pub fn show(hwnd: HWND, activate: bool) {
        use windows::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_SHOW, SW_SHOWNOACTIVATE};
        if headless() {
            return;
        }
        unsafe {
            let _ = ShowWindow(hwnd, if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
            if activate {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    type Slot = RefCell<Box<dyn Handler>>;

    thread_local! {
        static CLASSES: RefCell<HashSet<&'static str>> = RefCell::new(HashSet::new());
    }

    fn ensure_class(name: &'static str) -> Result<()> {
        if CLASSES.with(|c| c.borrow().contains(name)) {
            return Ok(());
        }
        let wname = HSTRING::from(name);
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: PCWSTR(wname.as_ptr()),
                hIcon: crate::app_icon(),
                hIconSm: crate::app_icon_small(),
                ..Default::default()
            };
            if RegisterClassExW(&wc) == 0 {
                return Err(windows::core::Error::from_win32());
            }
        }
        CLASSES.with(|c| c.borrow_mut().insert(name));
        Ok(())
    }

    pub fn create(
        class: &'static str,
        ex: WINDOW_EX_STYLE,
        style: WINDOW_STYLE,
        title: &str,
        r: Rect,
        owner: Option<HWND>,
        handler: Box<dyn Handler>,
    ) -> Result<HWND> {
        ensure_class(class)?;
        let slot: *mut Slot = Box::into_raw(Box::new(RefCell::new(handler)));
        let res = unsafe {
            CreateWindowExW(
                ex,
                &HSTRING::from(class),
                &HSTRING::from(title),
                style,
                r.x,
                r.y,
                r.w,
                r.h,
                owner,
                None,
                Some(GetModuleHandleW(None)?.into()),
                Some(slot as *const _),
            )
        };
        if let Ok(h) = res {
            theme::apply_titlebar(h, &theme::current());
        }
        if res.is_err() {
            crate::log("CreateWindowEx failed");
        }
        res
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_NCCREATE {
            let cs = lp.0 as *const CREATESTRUCTW;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Slot;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_SNAPIT_DUMP {
            let path = Box::from_raw(lp.0 as *mut std::path::PathBuf);
            let ok = (*ptr)
                .try_borrow()
                .ok()
                .and_then(|h| h.snapshot())
                .map(|pm| snapit_gfx::io::save(&pm, &path, snapit_gfx::io::Format::Png, 100).is_ok())
                .unwrap_or(false);
            return LRESULT(ok as isize);
        }
        if msg == WM_SNAPIT_THEME {
            theme::apply_titlebar(hwnd, &theme::current());
        }
        if msg == WM_GETOBJECT && lp.0 as i32 == UiaRootObjectId && a11y::registered(hwnd) {
            return a11y::root_response(hwnd, wp, lp);
        }
        let a11y_action = (msg == a11y::WM_SNAPIT_A11Y).then(|| *Box::from_raw(lp.0 as *mut a11y::Action));
        let mut want_close = false;
        let result = match (*ptr).try_borrow_mut() {
            Ok(mut h) => {
                let mut w = Win { hwnd, close: false };
                let r = match a11y_action {
                    Some(a) => {
                        h.a11y_action(&mut w, wp.0 as u32, a);
                        Some(LRESULT(0))
                    }
                    None => h.message(&mut w, msg, wp, lp),
                };
                want_close = w.close;
                r
            }
            Err(_) => None,
        };
        if msg == WM_NCDESTROY {
            a11y::forget(hwnd);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if (*ptr).try_borrow_mut().is_ok() {
                drop(Box::from_raw(ptr));
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if want_close {
            let _ = DestroyWindow(hwnd);
            return result.unwrap_or(LRESULT(0));
        }
        if msg == WM_SNAPIT_THEME {
            use windows::Win32::Graphics::Gdi::{RedrawWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE};
            let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN);
            return result.unwrap_or(LRESULT(0));
        }
        result.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
    }

    pub fn invalidate(hwnd: HWND, r: Option<Rect>) {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::InvalidateRect;
        unsafe {
            match r {
                Some(r) => {
                    let rc = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() };
                    let _ = InvalidateRect(Some(hwnd), Some(&rc), false);
                }
                None => {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
        }
    }

    pub fn dpi_scale(hwnd: HWND) -> f32 {
        let d = unsafe { GetDpiForWindow(hwnd) };
        if d == 0 { 1.0 } else { d as f32 / 96.0 }
    }

    pub fn window_title(hwnd: isize) -> String {
        let mut buf = [0u16; 256];
        let n = unsafe { GetWindowTextW(HWND(hwnd as *mut _), &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    /// Signed client coordinates packed in an LPARAM.
    pub fn lparam_xy(lp: LPARAM) -> (i32, i32) {
        ((lp.0 & 0xFFFF) as u16 as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32)
    }

    pub fn key_down(vk: u16) -> bool {
        unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(vk as i32) < 0 }
    }

    pub fn ctrl() -> bool {
        key_down(0x11)
    }
    pub fn shift() -> bool {
        key_down(0x10)
    }
}

#[cfg(windows)]
pub use win_impl::*;
