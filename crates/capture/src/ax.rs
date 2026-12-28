//! macOS Accessibility (AX) element snapshots for control-level snapping.
//!
//! Matches the exact public API of `uia.rs` on Windows so the overlay works
//! unchanged on both platforms. When Accessibility permission is not granted,
//! all queries degrade gracefully (`Fetch::Failed` / `None`).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

use objc2_core_foundation::{CFArray, CFString, CGPoint, CGSize};
use snapit_gfx::Rect;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: *const c_void);
}

/// Hard cap on elements kept per window.
const MAX_ELEMENTS: usize = 20_000;
/// Elements smaller than this on either side count as fine.
const FINE_SIDE: i32 = 12;

type AXUIElementRef = *const c_void;
type AXValueRef = *const c_void;
type AXError = i32;

const K_AX_ERROR_SUCCESS: AXError = 0;
const K_AX_VALUE_CGPOINT_TYPE: u32 = 1;
const K_AX_VALUE_CGSIZE_TYPE: u32 = 2;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    fn AXUIElementCopyElementAtPosition(
        application: AXUIElementRef,
        x: f32,
        y: f32,
        element: *mut AXUIElementRef,
    ) -> AXError;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: *const c_void,
        value: *mut *const c_void,
    ) -> AXError;
    fn AXValueGetValue(value: AXValueRef, the_type: u32, value_ptr: *mut c_void) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Element {
    /// Screen coordinates (physical pixels).
    pub rect: Rect,
    /// A text label or a tiny part that usually sits inside the control you want.
    pub fine: bool,
    /// A title bar (apps that draw their own frame expose it here).
    pub title: bool,
}

#[derive(Clone, Debug)]
pub enum Fetch {
    Pending,
    /// Elements, smallest first.
    Ready(Vec<Element>),
    Failed,
}

/// Returns `true` if Accessibility permission is currently granted to this process.
pub fn has_ax_permission() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Returns the Accessibility element under global top-left point `(x, y)`, or `None`
/// if Accessibility permission is not granted or no element is found.
pub fn element_at(x: i32, y: i32) -> Option<Element> {
    if !has_ax_permission() {
        return None;
    }
    let scale = primary_scale();
    let px = x as f32 / scale as f32;
    let py = y as f32 / scale as f32;
    unsafe {
        let sys = AXUIElementCreateSystemWide();
        if sys.is_null() {
            return None;
        }
        let mut el: AXUIElementRef = std::ptr::null();
        let err = AXUIElementCopyElementAtPosition(sys, px, py, &mut el);
        CFRelease(sys.cast());
        if err != K_AX_ERROR_SUCCESS || el.is_null() {
            return None;
        }
        let out = read_element(el, scale);
        CFRelease(el.cast());
        out
    }
}

/// A background AX fetcher, alive as long as the overlay that owns it.
pub struct Fetcher {
    tx: Option<Sender<isize>>,
    results: Arc<Mutex<HashMap<isize, Fetch>>>,
}

impl Fetcher {
    /// Starts the worker. On macOS, `notify`/`msg` are accepted for API parity
    /// with Windows; results are polled via `get()`.
    pub fn new(_notify: isize, _msg: u32) -> Self {
        let (tx, rx) = channel::<isize>();
        let results: Arc<Mutex<HashMap<isize, Fetch>>> = Arc::default();
        let out = results.clone();
        let spawned = std::thread::Builder::new()
            .name("snapit-ax".into())
            .spawn(move || {
                while let Ok(hwnd) = rx.recv() {
                    let res = if has_ax_permission() {
                        elements_of_window(hwnd).map_or(Fetch::Failed, Fetch::Ready)
                    } else {
                        Fetch::Failed
                    };
                    if let Ok(mut m) = out.lock() {
                        m.insert(hwnd, res);
                    }
                }
            });
        Self {
            tx: spawned.ok().map(|_| tx),
            results,
        }
    }

    /// The elements of `hwnd`, queuing a fetch the first time it is asked for.
    pub fn get(&self, hwnd: isize) -> Fetch {
        if !has_ax_permission() {
            return Fetch::Failed;
        }
        let Ok(mut m) = self.results.lock() else {
            return Fetch::Failed;
        };
        if let Some(f) = m.get(&hwnd) {
            return f.clone();
        }
        match &self.tx {
            Some(tx) if tx.send(hwnd).is_ok() => {
                m.insert(hwnd, Fetch::Pending);
                Fetch::Pending
            }
            _ => Fetch::Failed,
        }
    }
}

impl Drop for Fetcher {
    fn drop(&mut self) {
        self.tx = None;
    }
}

fn primary_scale() -> f64 {
    let mons = crate::monitors();
    mons.iter()
        .find(|m| m.primary)
        .or_else(|| mons.first())
        .map(|m| m.scale() as f64)
        .unwrap_or(1.0)
}

fn elements_of_window(hwnd: isize) -> Option<Vec<Element>> {
    let pid = crate::mac::window_owner_pid(hwnd)?;
    let scale = primary_scale();
    unsafe {
        let app = AXUIElementCreateApplication(pid);
        if app.is_null() {
            return None;
        }
        let mut out = Vec::new();
        let attr = CFString::from_str("AXWindows");
        let mut val: *const c_void = std::ptr::null();
        let err = AXUIElementCopyAttributeValue(app, (&*attr as *const CFString).cast(), &mut val);
        if err == K_AX_ERROR_SUCCESS && !val.is_null() {
            let arr = &*(val as *const CFArray);
            let n = arr.count();
            for i in 0..n {
                if out.len() >= MAX_ELEMENTS {
                    break;
                }
                let el = arr.value_at_index(i);
                if !el.is_null() {
                    collect_ax(el, scale, &mut out);
                }
            }
            CFRelease(val.cast());
        }
        CFRelease(app.cast());
        out.sort_by_key(|e| e.rect.area());
        out.dedup();
        Some(out)
    }
}

unsafe fn collect_ax(el: AXUIElementRef, scale: f64, out: &mut Vec<Element>) {
    if out.len() >= MAX_ELEMENTS {
        return;
    }
    if let Some(info) = read_element(el, scale) {
        out.push(info);
    }
    let attr = CFString::from_str("AXChildren");
    let mut val: *const c_void = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(el, (&*attr as *const CFString).cast(), &mut val);
    if err != K_AX_ERROR_SUCCESS || val.is_null() {
        return;
    }
    let arr = &*(val as *const CFArray);
    let n = arr.count();
    for i in 0..n {
        if out.len() >= MAX_ELEMENTS {
            break;
        }
        let child = arr.value_at_index(i);
        if !child.is_null() {
            collect_ax(child, scale, out);
        }
    }
    CFRelease(val.cast());
}

unsafe fn read_element(el: AXUIElementRef, scale: f64) -> Option<Element> {
    let pos = read_cgpoint_attr(el, "AXPosition")?;
    let size = read_cgsize_attr(el, "AXSize")?;
    let r = crate::mac::points_to_physical_rect(pos.x, pos.y, size.width, size.height, scale);
    if r.w <= 4 || r.h <= 4 {
        return None;
    }
    let role = read_string_attr(el, "AXRole").unwrap_or_default();
    let text = role == "AXStaticText";
    let title = role == "AXTitleBar";
    Some(Element {
        rect: r,
        fine: text || r.w < FINE_SIDE || r.h < FINE_SIDE,
        title,
    })
}

unsafe fn read_cgpoint_attr(el: AXUIElementRef, name: &str) -> Option<CGPoint> {
    let attr = CFString::from_str(name);
    let mut val: *const c_void = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(el, (&*attr as *const CFString).cast(), &mut val);
    if err != K_AX_ERROR_SUCCESS || val.is_null() {
        return None;
    }
    let mut pt = CGPoint::new(0.0, 0.0);
    let ok = AXValueGetValue(val, K_AX_VALUE_CGPOINT_TYPE, (&mut pt as *mut CGPoint).cast());
    CFRelease(val.cast());
    ok.then_some(pt)
}

unsafe fn read_cgsize_attr(el: AXUIElementRef, name: &str) -> Option<CGSize> {
    let attr = CFString::from_str(name);
    let mut val: *const c_void = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(el, (&*attr as *const CFString).cast(), &mut val);
    if err != K_AX_ERROR_SUCCESS || val.is_null() {
        return None;
    }
    let mut sz = CGSize::new(0.0, 0.0);
    let ok = AXValueGetValue(val, K_AX_VALUE_CGSIZE_TYPE, (&mut sz as *mut CGSize).cast());
    CFRelease(val.cast());
    ok.then_some(sz)
}

unsafe fn read_string_attr(el: AXUIElementRef, name: &str) -> Option<String> {
    let attr = CFString::from_str(name);
    let mut val: *const c_void = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(el, (&*attr as *const CFString).cast(), &mut val);
    if err != K_AX_ERROR_SUCCESS || val.is_null() {
        return None;
    }
    let s = (*(val as *const CFString)).to_string();
    CFRelease(val.cast());
    Some(s)
}
