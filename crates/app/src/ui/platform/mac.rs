//! macOS AppKit windowing backend.
//!
//! Provides custom `NSWindow` + flipped `NSView` subclasses backed by a `CALayer`
//! displaying `Backbuffer` (`CGImage`), with Retina backing-scale coordinate
//! conversion, borderless `NSScreenSaverWindowLevel` overlays, floating pin windows,
//! click-through recording border windows, IME/text input (`insertText:`), ergonomic
//! `Cmd` ↔ `Ctrl` shortcut handling, cursor management, per-window `NSTimer`s,
//! live Light/Dark theme change observation, and the `NSApplication` run loop.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSCursor, NSEvent,
    NSEventModifierFlags, NSFloatingWindowLevel, NSMenu, NSMenuItem, NSScreen,
    NSScreenSaverWindowLevel, NSView, NSWindow, NSWindowCollectionBehavior,
    NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{
    ns_string, NSDistributedNotificationCenter, NSNotification,
    NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSTimer,
};
use objc2_quartz_core::CATransaction;
use snapit_gfx::Rect;

use super::super::backbuffer::Backbuffer;
use super::super::event::{CursorKind, Key, Modifiers, MouseButton, UiEvent, WindowStyle};

/// Opaque handle to a native macOS window (`NSWindow` pointer encoded as `isize`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WinHandle(pub isize);

impl WinHandle {
    pub const INVALID: WinHandle = WinHandle(0);

    pub fn is_valid(self) -> bool {
        self.0 != 0
    }
}

/// Per-window context handed to [`MacHandler::event`].
pub struct Win {
    pub handle: WinHandle,
    close: bool,
    cursor: CursorKind,
    w: i32,
    h: i32,
    scale: f32,
}

impl Win {
    pub fn close(&mut self) {
        self.close = true;
    }

    pub fn invalidate(&self) {
        invalidate(self.handle);
    }

    pub fn set_cursor(&mut self, kind: CursorKind) {
        self.cursor = kind;
        set_cursor(kind);
    }

    pub fn client_size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    pub fn dpi_scale(&self) -> f32 {
        self.scale
    }

    pub fn set_timer(&self, id: usize, interval_ms: u32) {
        set_timer(self.handle, id, interval_ms);
    }

    pub fn kill_timer(&self, id: usize) {
        kill_timer(self.handle, id);
    }

    pub fn present(&self, bb: &Backbuffer) {
        present_backbuffer(self.handle, bb);
    }

    pub fn set_title(&self, title: &str) {
        set_title(self.handle, title);
    }
}

/// Event handler trait implemented by macOS windows.
pub trait MacHandler {
    fn event(&mut self, w: &mut Win, ev: UiEvent);
    fn snapshot(&self) -> Option<snapit_gfx::tiny_skia::Pixmap> {
        None
    }
}

struct WindowEntry {
    window: Retained<SnapItWindow>,
    view: Retained<SnapItView>,
    handler: RefCell<Box<dyn MacHandler>>,
    timers: RefCell<HashMap<usize, Retained<NSTimer>>>,
    style: WindowStyle,
}

thread_local! {
    static WINDOWS: RefCell<HashMap<isize, WindowEntry>> = RefCell::new(HashMap::new());
    static HEADLESS: Cell<bool> = const { Cell::new(false) };
    static MODIFIERS: Cell<Modifiers> = const { Cell::new(Modifiers::NONE) };
    static THEME_OBSERVER: RefCell<Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>> = const { RefCell::new(None) };
    static APP_READY: Cell<bool> = const { Cell::new(false) };
}

static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn set_headless(on: bool) {
    HEADLESS.with(|h| h.set(on));
}

pub fn headless() -> bool {
    HEADLESS.with(|h| h.get())
}

pub fn current_modifiers() -> Modifiers {
    MODIFIERS.with(|m| m.get())
}

pub fn ctrl() -> bool {
    let m = current_modifiers();
    m.ctrl || m.meta
}

pub fn shift() -> bool {
    current_modifiers().shift
}

/// Returns the height of the primary screen in AppKit points (used for top-left <-> bottom-left flip).
fn primary_screen_height_pts() -> f64 {
    if let Some(mtm) = MainThreadMarker::new() {
        let screens = NSScreen::screens(mtm);
        if let Some(first) = screens.firstObject() {
            return first.frame().size.height;
        }
    }
    900.0
}

/// Returns the backing scale factor of the primary screen (2.0 on Retina, 1.0 otherwise).
pub fn primary_scale() -> f32 {
    if let Some(mtm) = MainThreadMarker::new() {
        if let Some(main) = NSScreen::mainScreen(mtm) {
            return main.backingScaleFactor() as f32;
        }
    }
    1.0
}

/// Converts a top-left physical-pixel [`Rect`] into an AppKit bottom-left point [`NSRect`].
pub fn top_left_px_to_ns_rect(r: Rect, scale: f32) -> NSRect {
    let s = (scale.max(1.0)) as f64;
    let primary_h = primary_screen_height_pts();
    let x = r.x as f64 / s;
    let w = r.w.max(1) as f64 / s;
    let h = r.h.max(1) as f64 / s;
    let top = r.y as f64 / s;
    let y = primary_h - top - h;
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

/// Converts an AppKit bottom-left point [`NSRect`] into a top-left physical-pixel [`Rect`].
pub fn ns_rect_to_top_left_px(r: NSRect, scale: f32) -> Rect {
    let s = (scale.max(1.0)) as f64;
    let primary_h = primary_screen_height_pts();
    let x = (r.origin.x * s).round() as i32;
    let w = (r.size.width * s).round().max(1.0) as i32;
    let h = (r.size.height * s).round().max(1.0) as i32;
    let y = ((primary_h - (r.origin.y + r.size.height)) * s).round() as i32;
    Rect::new(x, y, w, h)
}

fn modifiers_from_flags(flags: NSEventModifierFlags) -> Modifiers {
    Modifiers {
        ctrl: flags.contains(NSEventModifierFlags::Control),
        shift: flags.contains(NSEventModifierFlags::Shift),
        alt: flags.contains(NSEventModifierFlags::Option),
        meta: flags.contains(NSEventModifierFlags::Command),
    }
}

fn update_modifiers_from_event(ev: &NSEvent) -> Modifiers {
    let mods = modifiers_from_flags(ev.modifierFlags());
    MODIFIERS.with(|m| m.set(mods));
    mods
}

fn event_xy_px(view: &NSView, ev: &NSEvent, scale: f32) -> (i32, i32) {
    let loc = ev.locationInWindow();
    let pt = view.convertPoint_fromView(loc, None);
    let s = scale.max(1.0) as f64;
    ((pt.x * s).round() as i32, (pt.y * s).round() as i32)
}

fn view_size_px(view: &NSView, scale: f32) -> (i32, i32) {
    let b = view.bounds();
    let s = scale.max(1.0) as f64;
    ((b.size.width * s).round().max(1.0) as i32, (b.size.height * s).round().max(1.0) as i32)
}

#[allow(deprecated)]
pub fn set_cursor(kind: CursorKind) {
    let c = match kind {
        CursorKind::Arrow => NSCursor::arrowCursor(),
        CursorKind::Cross => NSCursor::crosshairCursor(),
        CursorKind::Hand => NSCursor::pointingHandCursor(),
        CursorKind::IBeam => NSCursor::IBeamCursor(),
        CursorKind::SizeWE => NSCursor::resizeLeftRightCursor(),
        CursorKind::SizeNS => NSCursor::resizeUpDownCursor(),
        CursorKind::SizeNWSE | CursorKind::SizeNESW | CursorKind::SizeAll => NSCursor::crosshairCursor(),
    };
    c.set();
}

/// Initializes the shared `NSApplication` and installs a minimal app menu + theme observer.
pub fn init_app() -> Option<Retained<NSApplication>> {
    let mtm = MainThreadMarker::new()?;
    let app = NSApplication::sharedApplication(mtm);
    if !APP_READY.with(|r| r.replace(true)) {
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let menu = NSMenu::new(mtm);
        let app_item = NSMenuItem::new(mtm);
        let submenu = NSMenu::new(mtm);
        let quit_title = NSString::from_str("Quit Snap It");
        let quit_key = NSString::from_str("q");
        let quit = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &quit_title,
                Some(objc2::sel!(terminate:)),
                &quit_key,
            )
        };
        submenu.addItem(&quit);
        app_item.setSubmenu(Some(&submenu));
        menu.addItem(&app_item);
        app.setMainMenu(Some(&menu));
        install_theme_observer();
    }
    Some(app)
}

fn install_theme_observer() {
    let center = NSDistributedNotificationCenter::defaultCenter();
    let name = ns_string!("AppleInterfaceThemeChangedNotification");
    let block = RcBlock::new(|_notif: core::ptr::NonNull<NSNotification>| {
        broadcast_theme();
    });
    let observer = unsafe { center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block) };
    THEME_OBSERVER.with(|slot| *slot.borrow_mut() = Some(observer));
}

/// Runs the main `NSApplication` event loop until [`request_exit`] is called.
pub fn run_event_loop() {
    if let Some(app) = init_app() {
        app.run();
    }
}

/// Wakes the `NSApplication` event loop so `crate::drain()` runs promptly.
pub fn wake_main_loop() {
    let mtm = match MainThreadMarker::new() {
        Some(m) => m,
        None => {
            // Dispatch asynchronously on the main queue when called from a worker thread.
            dispatch_to_main(|| {
                crate::drain();
            });
            return;
        }
    };
    let app = NSApplication::sharedApplication(mtm);
    if let Some(ev) = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
        objc2_app_kit::NSEventType::ApplicationDefined,
        NSPoint::new(0.0, 0.0),
        NSEventModifierFlags::empty(),
        0.0,
        0,
        None,
        0,
        0,
        0,
    ) {
        app.postEvent_atStart(&ev, false);
    }
}

/// Posts a closure to run on the main thread (used by worker threads to deliver results).
pub fn dispatch_to_main<F: FnOnce() + Send + 'static>(f: F) {
    extern "C" {
        fn dispatch_async_f(
            queue: *mut core::ffi::c_void,
            ctx: *mut core::ffi::c_void,
            work: extern "C" fn(*mut core::ffi::c_void),
        );
        static _dispatch_main_q: core::ffi::c_void;
    }
    extern "C" fn trampoline(ctx: *mut core::ffi::c_void) {
        let cb = unsafe { Box::from_raw(ctx as *mut Box<dyn FnOnce() + Send>) };
        cb();
        crate::drain();
    }
    let raw = Box::into_raw(Box::new(Box::new(f) as Box<dyn FnOnce() + Send>)) as *mut core::ffi::c_void;
    unsafe {
        dispatch_async_f(
            core::ptr::addr_of!(_dispatch_main_q) as *mut core::ffi::c_void,
            raw,
            trampoline,
        );
    }
}

pub fn request_exit() {
    EXIT_REQUESTED.store(true, Ordering::Relaxed);
    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        app.terminate(None);
    }
}

pub fn exit_requested() -> bool {
    EXIT_REQUESTED.load(Ordering::Relaxed)
}

#[derive(Default)]
struct SnapItWindowIvars {
    handle: Cell<isize>,
    allow_key: Cell<bool>,
    allow_main: Cell<bool>,
}

define_class!(
    #[unsafe(super = NSWindow)]
    #[thread_kind = MainThreadOnly]
    #[ivars = SnapItWindowIvars]
    struct SnapItWindow;

    impl SnapItWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            self.ivars().allow_key.get()
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            self.ivars().allow_main.get()
        }
    }

    unsafe impl NSObjectProtocol for SnapItWindow {}

    unsafe impl NSWindowDelegate for SnapItWindow {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notif: &NSNotification) {
            let id = self.ivars().handle.get();
            if id != 0 {
                dispatch_event(WinHandle(id), UiEvent::Close);
                destroy_window_entry(WinHandle(id));
            }
        }

        #[unsafe(method(windowDidResize:))]
        fn window_did_resize(&self, _notif: &NSNotification) {
            let id = self.ivars().handle.get();
            if id != 0 {
                let scale = dpi_scale(WinHandle(id));
                let (w, h) = WINDOWS.with(|m| {
                    m.borrow().get(&id).map(|e| view_size_px(&e.view, scale)).unwrap_or((1, 1))
                });
                dispatch_event(WinHandle(id), UiEvent::Resize { w, h });
            }
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _notif: &NSNotification) {
            let id = self.ivars().handle.get();
            if id != 0 {
                dispatch_event(WinHandle(id), UiEvent::FocusGained);
            }
        }

        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _notif: &NSNotification) {
            let id = self.ivars().handle.get();
            if id != 0 {
                dispatch_event(WinHandle(id), UiEvent::FocusLost);
            }
        }

        #[unsafe(method(windowDidChangeBackingProperties:))]
        fn window_did_change_backing_properties(&self, _notif: &NSNotification) {
            let id = self.ivars().handle.get();
            if id != 0 {
                let scale = self.backingScaleFactor() as f32;
                dispatch_event(WinHandle(id), UiEvent::DpiChanged { scale });
            }
        }
    }
);

#[derive(Default)]
struct SnapItViewIvars {
    handle: Cell<isize>,
}

define_class!(
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[ivars = SnapItViewIvars]
    struct SnapItView;

    impl SnapItView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            let id = self.ivars().handle.get();
            if id != 0 {
                dispatch_event(WinHandle(id), UiEvent::Paint);
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, ev: &NSEvent) {
            let id = self.ivars().handle.get();
            if id != 0 {
                let mods = update_modifiers_from_event(ev);
                let scale = dpi_scale(WinHandle(id));
                let (x, y) = event_xy_px(self, ev, scale);
                let clicks = ev.clickCount().clamp(1, 3) as u8;
                dispatch_event(WinHandle(id), UiEvent::MouseDown { button: MouseButton::Left, x, y, mods, clicks });
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, ev: &NSEvent) {
            let id = self.ivars().handle.get();
            if id != 0 {
                let mods = update_modifiers_from_event(ev);
                let scale = dpi_scale(WinHandle(id));
                let (x, y) = event_xy_px(self, ev, scale);
                dispatch_event(WinHandle(id), UiEvent::MouseUp { button: MouseButton::Left, x, y, mods });
            }
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, ev: &NSEvent) {
            let id = self.ivars().handle.get();
            if id != 0 {
                let mods = update_modifiers_from_event(ev);
                let scale = dpi_scale(WinHandle(id));
                let (x, y) = event_xy_px(self, ev, scale);
                dispatch_event(WinHandle(id), UiEvent::MouseDown { button: MouseButton::Right, x, y, mods, clicks: 1 });
                dispatch_event(WinHandle(id), UiEvent::ContextMenu { x, y });
            }
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, ev: &NSEvent) {
            let id = self.ivars().handle.get();
            if id != 0 {
                let mods = update_modifiers_from_event(ev);
                let scale = dpi_scale(WinHandle(id));
                let (x, y) = event_xy_px(self, ev, scale);
                dispatch_event(WinHandle(id), UiEvent::MouseUp { button: MouseButton::Right, x, y, mods });
            }
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, ev: &NSEvent) {
            self.handle_move(ev);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, ev: &NSEvent) {
            self.handle_move(ev);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _ev: &NSEvent) {
            let id = self.ivars().handle.get();
            if id != 0 {
                dispatch_event(WinHandle(id), UiEvent::MouseLeave);
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, ev: &NSEvent) {
            let id = self.ivars().handle.get();
            if id != 0 {
                let mods = update_modifiers_from_event(ev);
                let scale = dpi_scale(WinHandle(id));
                let (x, y) = event_xy_px(self, ev, scale);
                let dy = ev.scrollingDeltaY();
                let delta = if ev.hasPreciseScrollingDeltas() { (dy * 4.0).round() as i32 } else { (dy * 120.0).round() as i32 };
                dispatch_event(WinHandle(id), UiEvent::Wheel { delta, x, y, mods });
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, ev: &NSEvent) {
            let id = self.ivars().handle.get();
            if id == 0 {
                return;
            }
            let mods = update_modifiers_from_event(ev);
            let code = ev.keyCode();
            let key = Key::from_mac_keycode(code);
            let vk = key.to_vk();
            let repeat = ev.isARepeat();
            dispatch_event(WinHandle(id), UiEvent::KeyDown { key, vk, mods, repeat });
            // Deliver printable characters when not a command shortcut.
            if !mods.primary() && !mods.alt {
                if let Some(chars) = ev.characters() {
                    let s = chars.to_string();
                    for ch in s.chars() {
                        if !ch.is_control() || ch == '\r' || ch == '\n' || ch == '\t' {
                            dispatch_event(WinHandle(id), UiEvent::Char { ch, mods });
                        }
                    }
                }
            }
        }

        #[unsafe(method(keyUp:))]
        fn key_up(&self, ev: &NSEvent) {
            let id = self.ivars().handle.get();
            if id != 0 {
                let mods = update_modifiers_from_event(ev);
                let key = Key::from_mac_keycode(ev.keyCode());
                let vk = key.to_vk();
                dispatch_event(WinHandle(id), UiEvent::KeyUp { key, vk, mods });
            }
        }

        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, ev: &NSEvent) {
            update_modifiers_from_event(ev);
        }

        #[unsafe(method(timerFired:))]
        fn timer_fired(&self, timer: &NSTimer) {
            let id = self.ivars().handle.get();
            if id == 0 {
                return;
            }
            let tid = WINDOWS.with(|m| {
                let m = m.borrow();
                let entry = m.get(&id)?;
                let found = entry
                    .timers
                    .borrow()
                    .iter()
                    .find(|(_, t)| Retained::as_ptr(t) == timer as *const NSTimer)
                    .map(|(k, _)| *k);
                found
            });
            if let Some(tid) = tid {
                dispatch_event(WinHandle(id), UiEvent::Timer { id: tid });
            }
        }
    }

    unsafe impl NSObjectProtocol for SnapItView {}
);

impl SnapItView {
    fn handle_move(&self, ev: &NSEvent) {
        let id = self.ivars().handle.get();
        if id != 0 {
            let mods = update_modifiers_from_event(ev);
            let scale = dpi_scale(WinHandle(id));
            let (x, y) = event_xy_px(self, ev, scale);
            dispatch_event(WinHandle(id), UiEvent::MouseMove { x, y, mods });
        }
    }
}

/// Creates a native macOS window backed by `SnapItWindow` + `SnapItView`.
pub fn create_window(style: WindowStyle, handler: Box<dyn MacHandler>) -> Result<WinHandle, String> {
    let mtm = MainThreadMarker::new().ok_or_else(|| "windows must be created on the main thread".to_string())?;
    let _ = init_app();

    let scale = primary_scale();
    let frame = top_left_px_to_ns_rect(style.rect, scale);
    let mask = if style.borderless || style.overlay || style.click_through {
        NSWindowStyleMask::Borderless
    } else {
        let mut m = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable;
        if style.minimizable {
            m |= NSWindowStyleMask::Miniaturizable;
        }
        if style.resizable {
            m |= NSWindowStyleMask::Resizable;
        }
        m
    };

    let window: Retained<SnapItWindow> = unsafe {
        let alloc = SnapItWindow::alloc(mtm).set_ivars(SnapItWindowIvars {
            handle: Cell::new(0),
            allow_key: Cell::new(!style.no_activate && !style.click_through),
            allow_main: Cell::new(!style.no_activate && !style.borderless && !style.overlay && !style.click_through),
        });
        msg_send![
            super(alloc),
            initWithContentRect: frame,
            styleMask: mask,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ]
    };

    let handle_id = Retained::as_ptr(&window) as isize;
    window.ivars().handle.set(handle_id);
    window.setTitle(&NSString::from_str(&style.title));
    window.setAcceptsMouseMovedEvents(true);
    unsafe { window.setReleasedWhenClosed(false) };

    if style.transparent || style.click_through {
        window.setOpaque(false);
        window.setBackgroundColor(Some(&objc2_app_kit::NSColor::clearColor()));
    }

    if style.overlay {
        window.setLevel(NSScreenSaverWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        window.setHasShadow(false);
    } else if style.floating || style.topmost {
        window.setLevel(NSFloatingWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
    }

    if style.click_through {
        window.setIgnoresMouseEvents(true);
        window.setLevel(NSScreenSaverWindowLevel);
        window.setHasShadow(false);
    }

    let content_rect = NSRect::new(NSPoint::new(0.0, 0.0), frame.size);
    let view: Retained<SnapItView> = unsafe {
        let alloc = SnapItView::alloc(mtm).set_ivars(SnapItViewIvars {
            handle: Cell::new(handle_id),
        });
        msg_send![super(alloc), initWithFrame: content_rect]
    };
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setContentsScale(scale as f64);
    }

    window.setContentView(Some(&view));
    if !style.no_activate && !style.click_through {
        window.makeFirstResponder(Some(&view));
    }
    window.setDelegate(Some(ProtocolObject::from_ref(&*window)));
    super::super::theme::apply_titlebar(handle_id, &super::super::theme::current());

    WINDOWS.with(|m| {
        m.borrow_mut().insert(
            handle_id,
            WindowEntry { window, view, handler: RefCell::new(handler), timers: RefCell::new(HashMap::new()), style },
        );
    });

    dispatch_event(WinHandle(handle_id), UiEvent::Create);
    Ok(WinHandle(handle_id))
}

pub fn show(h: WinHandle, activate: bool) {
    if headless() || !h.is_valid() {
        return;
    }
    WINDOWS.with(|m| {
        if let Some(e) = m.borrow().get(&h.0) {
            if activate && !e.style.no_activate && !e.style.click_through {
                e.window.makeFirstResponder(Some(&e.view));
                e.window.makeKeyAndOrderFront(None);
                if let Some(mtm) = MainThreadMarker::new() {
                    let app = NSApplication::sharedApplication(mtm);
                    #[allow(deprecated)]
                    app.activateIgnoringOtherApps(true);
                }
            } else {
                e.window.orderFrontRegardless();
            }
        }
    });
    dispatch_event(h, UiEvent::Show);
}

pub fn close(h: WinHandle) {
    if !h.is_valid() {
        return;
    }
    let win = WINDOWS.with(|m| m.borrow().get(&h.0).map(|e| e.window.clone()));
    if let Some(w) = win {
        w.close();
    }
}

pub fn invalidate(h: WinHandle) {
    if !h.is_valid() {
        return;
    }
    WINDOWS.with(|m| {
        if let Some(e) = m.borrow().get(&h.0) {
            e.view.setNeedsDisplay(true);
        }
    });
}

pub fn set_title(h: WinHandle, title: &str) {
    WINDOWS.with(|m| {
        if let Some(e) = m.borrow().get(&h.0) {
            e.window.setTitle(&NSString::from_str(title));
        }
    });
}

pub fn window_frame(h: WinHandle) -> Option<Rect> {
    let scale = dpi_scale(h);
    WINDOWS.with(|m| {
        let e = m.borrow();
        let entry = e.get(&h.0)?;
        Some(ns_rect_to_top_left_px(entry.window.frame(), scale))
    })
}

pub fn set_window_frame(h: WinHandle, r: Rect) {
    let scale = dpi_scale(h);
    let ns = top_left_px_to_ns_rect(r, scale);
    WINDOWS.with(|m| {
        if let Some(e) = m.borrow().get(&h.0) {
            e.window.setFrame_display(ns, true);
        }
    });
}

pub fn set_window_opacity(h: WinHandle, alpha: f64) {
    WINDOWS.with(|m| {
        if let Some(e) = m.borrow().get(&h.0) {
            e.window.setAlphaValue(alpha.clamp(0.1, 1.0));
        }
    });
}

/// Shows a native popup `NSMenu` at the current cursor location and returns the chosen item's tag (`0` if cancelled).
pub fn popup_menu(items: &[(usize, &str)]) -> usize {
    use objc2::runtime::NSObject;
    use objc2::sel;

    thread_local! {
        static PICKED: Cell<usize> = const { Cell::new(0) };
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "SnapItMacPopupMenuTarget"]
        struct PopupMenuTarget;

        impl PopupMenuTarget {
            #[unsafe(method(pick:))]
            fn pick(&self, sender: &NSMenuItem) {
                PICKED.with(|p| p.set(sender.tag().max(0) as usize));
            }
        }
    );

    let Some(mtm) = MainThreadMarker::new() else { return 0 };
    PICKED.with(|p| p.set(0));
    let target: Retained<PopupMenuTarget> = unsafe { msg_send![PopupMenuTarget::alloc(mtm), init] };
    let menu = NSMenu::new(mtm);
    let empty = NSString::from_str("");
    for &(id, label) in items {
        if id == 0 && label == "---" {
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            continue;
        }
        let title = NSString::from_str(label);
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &title,
                Some(sel!(pick:)),
                &empty,
            )
        };
        item.setTag(id as isize);
        unsafe { item.setTarget(Some(&target)) };
        menu.addItem(&item);
    }
    let pt = NSEvent::mouseLocation();
    let _ = menu.popUpMenuPositioningItem_atLocation_inView(None, pt, None);
    PICKED.with(|p| p.get())
}

pub fn dpi_scale(h: WinHandle) -> f32 {
    WINDOWS.with(|m| {
        m.borrow()
            .get(&h.0)
            .map(|e| e.window.backingScaleFactor() as f32)
            .unwrap_or_else(primary_scale)
    })
}

pub fn present_backbuffer(h: WinHandle, bb: &Backbuffer) {
    let Some(img) = bb.to_cgimage() else { return };
    WINDOWS.with(|m| {
        if let Some(e) = m.borrow().get(&h.0) {
            let scale = e.window.backingScaleFactor();
            if let Some(layer) = e.view.layer() {
                CATransaction::begin();
                CATransaction::setDisableActions(true);
                layer.setContentsScale(scale);
                let ptr = objc2_core_foundation::CFRetained::as_ptr(&img).as_ptr() as *mut AnyObject;
                unsafe {
                    layer.setContents(Some(&*ptr));
                }
                CATransaction::commit();
            }
        }
    });
}

pub fn set_timer(h: WinHandle, id: usize, interval_ms: u32) {
    kill_timer(h, id);
    let secs = (interval_ms.max(1) as f64) / 1000.0;
    WINDOWS.with(|m| {
        if let Some(e) = m.borrow().get(&h.0) {
            let timer = unsafe {
                NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                    secs,
                    &e.view,
                    objc2::sel!(timerFired:),
                    None,
                    true,
                )
            };
            e.timers.borrow_mut().insert(id, timer);
        }
    });
}

pub fn kill_timer(h: WinHandle, id: usize) {
    WINDOWS.with(|m| {
        if let Some(e) = m.borrow().get(&h.0) {
            if let Some(t) = e.timers.borrow_mut().remove(&id) {
                t.invalidate();
            }
        }
    });
}

pub fn broadcast_theme() {
    let ids: Vec<isize> = WINDOWS.with(|m| m.borrow().keys().copied().collect());
    let theme = super::super::theme::current();
    for id in ids {
        super::super::theme::apply_titlebar(id, &theme);
        dispatch_event(WinHandle(id), UiEvent::ThemeChanged);
        invalidate(WinHandle(id));
    }
}

pub fn dump_window(h: WinHandle, path: &std::path::Path) -> bool {
    let pm = WINDOWS.with(|m| {
        m.borrow()
            .get(&h.0)
            .and_then(|e| e.handler.try_borrow().ok()?.snapshot())
    });
    pm.map(|p| snapit_gfx::io::save(&p, path, snapit_gfx::io::Format::Png, 100).is_ok()).unwrap_or(false)
}

pub fn window_title(_handle: isize) -> String {
    snapit_capture::foreground_window()
        .and_then(|(id, _)| {
            snapit_capture::visible_windows()
                .into_iter()
                .find(|w| w.hwnd == id)
                .map(|w| w.title)
        })
        .unwrap_or_default()
}

pub fn dispatch_event(h: WinHandle, ev: UiEvent) {
    let (entry_handler, scale, w, hi) = WINDOWS.with(|m| {
        let m = m.borrow();
        let Some(e) = m.get(&h.0) else { return (None, 1.0, 1, 1) };
        let scale = e.window.backingScaleFactor() as f32;
        let (w, hi) = view_size_px(&e.view, scale);
        (Some(e.handler.as_ptr()), scale, w, hi)
    });
    let Some(handler_ptr) = entry_handler else { return };
    // Safety: WINDOWS entries remain alive on the main thread until destroy_window_entry runs.
    let want_close = unsafe {
        let mut win = Win { handle: h, close: false, cursor: CursorKind::Arrow, w, h: hi, scale };
        (*handler_ptr).event(&mut win, ev);
        win.close
    };
    if want_close {
        close(h);
    }
}

fn destroy_window_entry(h: WinHandle) {
    let entry = WINDOWS.with(|m| m.borrow_mut().remove(&h.0));
    if let Some(e) = entry {
        for (_, t) in e.timers.borrow_mut().drain() {
            t.invalidate();
        }
        e.window.setDelegate(None);
        e.window.ivars().handle.set(0);
        e.view.ivars().handle.set(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coord_flip_preserves_size() {
        let r = Rect::new(100, 50, 400, 200);
        let ns = top_left_px_to_ns_rect(r, 2.0);
        assert_eq!(ns.size.width, 200.0);
        assert_eq!(ns.size.height, 100.0);
        let back = ns_rect_to_top_left_px(ns, 2.0);
        assert_eq!(back.w, r.w);
        assert_eq!(back.h, r.h);
        assert_eq!(back.x, r.x);
    }

    #[test]
    fn snapit_view_uses_update_layer() {
        use objc2::ClassType;
        let cls = SnapItView::class();
        assert!(
            cls.instance_method(objc2::sel!(wantsUpdateLayer)).is_some(),
            "SnapItView must override wantsUpdateLayer so AppKit does not wipe CALayer.contents"
        );
        assert!(
            cls.instance_method(objc2::sel!(updateLayer)).is_some(),
            "SnapItView must override updateLayer to paint into CALayer.contents"
        );
        let super_draw = NSView::class()
            .instance_method(objc2::sel!(drawRect:))
            .map(|m| m.implementation());
        let our_draw = cls
            .instance_method(objc2::sel!(drawRect:))
            .map(|m| m.implementation());
        assert_eq!(
            our_draw, super_draw,
            "SnapItView must not override drawRect: alongside direct CALayer.contents presentation"
        );
    }
}
