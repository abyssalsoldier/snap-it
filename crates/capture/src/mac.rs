//! macOS screen capture implementation.
//!
//! Coordinate conversion:
//! - AppKit (`NSScreen::frame` / `visibleFrame`) uses bottom-left origin in points (+Y up).
//! - CoreGraphics (`CGDisplayBounds`, `CGWindowListCopyWindowInfo`) uses top-left origin in points (+Y down).
//! - Snap It uses top-left origin in physical pixels (`scale * 96` DPI), matching Windows virtual-screen space.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{NSScreen, NSWorkspace};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFNumberType, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDirectDisplayID, CGDisplayBounds,
    CGDisplayIsMain, CGDisplayPixelsHigh, CGDisplayPixelsWide, CGGetActiveDisplayList, CGImage,
    CGImageAlphaInfo, CGImageByteOrderInfo, CGPreflightScreenCaptureAccess,
    CGRequestScreenCaptureAccess, CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID,
};
use objc2_foundation::{NSArray, NSError, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};
use snapit_gfx::{io::from_bgra_opaque, tiny_skia::Pixmap, Rect};

use crate::{Error, Monitor, WindowInfo};

/// Maximum displays queried from `CGGetActiveDisplayList`.
const MAX_DISPLAYS: u32 = 16;

/// System chrome owner names excluded from `visible_windows()`.
const SYSTEM_OWNERS: &[&str] = &[
    "Window Server",
    "Control Center",
    "Notification Center",
    "Dock",
    "Spotlight",
];

// --- Pure coordinate conversion helpers (unit-tested) ---

/// Converts an AppKit bottom-left rect `(x, y, w, h)` in points to top-left points
/// relative to the primary display's top-left corner.
#[cfg(test)]
pub(crate) fn appkit_to_top_left_points(
    frame: (f64, f64, f64, f64),
    primary_h: f64,
) -> (f64, f64, f64, f64) {
    let (x, y, w, h) = frame;
    (x, primary_h - (y + h), w, h)
}

/// Converts a top-left rect in points to physical pixels using `scale`.
pub(crate) fn points_to_physical_rect(x: f64, y: f64, w: f64, h: f64, scale: f64) -> Rect {
    let s = if scale > 0.0 { scale } else { 1.0 };
    Rect::new(
        (x * s).round() as i32,
        (y * s).round() as i32,
        (w * s).round().max(0.0) as i32,
        (h * s).round().max(0.0) as i32,
    )
}

/// Computes a monitor's usable work rect in physical pixels from AppKit `frame` and
/// `visibleFrame` insets so mixed-DPI monitors do not drift.
pub(crate) fn work_rect_from_insets(
    mon_phys: Rect,
    frame_pt: (f64, f64, f64, f64),
    visible_pt: (f64, f64, f64, f64),
    scale: f64,
) -> Rect {
    let (fx, fy, fw, fh) = frame_pt;
    let (vx, vy, vw, vh) = visible_pt;
    let s = if scale > 0.0 { scale } else { 1.0 };
    let left = (vx - fx).max(0.0);
    let bottom = (vy - fy).max(0.0);
    let right = ((fx + fw) - (vx + vw)).max(0.0);
    let top = ((fy + fh) - (vy + vh)).max(0.0);
    let dl = (left * s).round() as i32;
    let dt = (top * s).round() as i32;
    let dr = (right * s).round() as i32;
    let db = (bottom * s).round() as i32;
    Rect::new(
        mon_phys.x + dl,
        mon_phys.y + dt,
        (mon_phys.w - dl - dr).max(0),
        (mon_phys.h - dt - db).max(0),
    )
}

/// Computes the bounding union rect of all monitors.
pub(crate) fn virtual_screen_from_monitors(mons: &[Monitor]) -> Rect {
    mons.iter().fold(Rect::new(0, 0, 0, 0), |acc, m| acc.union(m.rect))
}

/// Maps a rect in global top-left points into physical pixels using the display
/// that contains the rect's center (falling back to the primary display).
pub(crate) fn points_rect_to_physical(
    pt: (f64, f64, f64, f64),
    mons_pt: &[(CGRect, Monitor)],
) -> Rect {
    let (px, py, pw, ph) = pt;
    let cx = px + pw * 0.5;
    let cy = py + ph * 0.5;
    let matched = mons_pt
        .iter()
        .find(|(b, _)| {
            cx >= b.origin.x
                && cy >= b.origin.y
                && cx < b.origin.x + b.size.width
                && cy < b.origin.y + b.size.height
        })
        .or_else(|| mons_pt.iter().find(|(_, m)| m.primary));
    if let Some((b, m)) = matched {
        let s = m.scale() as f64;
        Rect::new(
            m.rect.x + ((px - b.origin.x) * s).round() as i32,
            m.rect.y + ((py - b.origin.y) * s).round() as i32,
            (pw * s).round().max(0.0) as i32,
            (ph * s).round().max(0.0) as i32,
        )
    } else {
        points_to_physical_rect(px, py, pw, ph, 1.0)
    }
}

/// Maps a rect in global top-left physical pixels back to global top-left points.
pub(crate) fn physical_rect_to_points(r: Rect, mons_pt: &[(CGRect, Monitor)]) -> CGRect {
    let (cx, cy) = r.center();
    let matched = mons_pt
        .iter()
        .find(|(_, m)| m.rect.contains(cx, cy))
        .or_else(|| mons_pt.iter().find(|(_, m)| m.primary));
    if let Some((b, m)) = matched {
        let s = m.scale() as f64;
        let inv = if s > 0.0 { 1.0 / s } else { 1.0 };
        CGRect::new(
            CGPoint::new(b.origin.x + (r.x - m.rect.x) as f64 * inv, b.origin.y + (r.y - m.rect.y) as f64 * inv),
            CGSize::new(r.w as f64 * inv, r.h as f64 * inv),
        )
    } else {
        CGRect::new(
            CGPoint::new(r.x as f64, r.y as f64),
            CGSize::new(r.w as f64, r.h as f64),
        )
    }
}

// --- Screen Recording permissions ---

/// Returns `true` if Screen Recording permission is currently granted.
pub fn has_screen_permission() -> bool {
    CGPreflightScreenCaptureAccess()
}

/// Prompts the user for Screen Recording permission if not yet granted.
pub fn request_screen_permission() -> bool {
    CGRequestScreenCaptureAccess()
}

// --- Monitors & virtual screen ---

fn active_display_ids() -> Vec<CGDirectDisplayID> {
    let mut ids = [0 as CGDirectDisplayID; MAX_DISPLAYS as usize];
    let mut count: u32 = 0;
    let err = unsafe { CGGetActiveDisplayList(MAX_DISPLAYS, ids.as_mut_ptr(), &mut count) };
    if err.0 != 0 {
        return Vec::new();
    }
    ids[..count.min(MAX_DISPLAYS) as usize].to_vec()
}

fn ns_screen_info_map() -> Vec<(CGDirectDisplayID, f64, (f64, f64, f64, f64), (f64, f64, f64, f64))> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let screens = NSScreen::screens(mtm);
    let key = NSString::from_str("NSScreenNumber");
    let mut out = Vec::with_capacity(screens.count());
    for i in 0..screens.count() {
        let screen = screens.objectAtIndex(i);
        let desc = screen.deviceDescription();
        let Some(num_obj) = desc.objectForKey(&key) else { continue };
        let num_ptr = &*num_obj as *const _ as *const CFNumber;
        let mut id: u32 = 0;
        let ok = unsafe {
            (*num_ptr).value(CFNumberType::SInt32Type, &mut id as *mut u32 as *mut c_void)
        };
        if !ok {
            continue;
        }
        let scale = screen.backingScaleFactor().max(1.0);
        let f = screen.frame();
        let v = screen.visibleFrame();
        out.push((
            id,
            scale,
            (f.origin.x, f.origin.y, f.size.width, f.size.height),
            (v.origin.x, v.origin.y, v.size.width, v.size.height),
        ));
    }
    out
}

fn monitors_with_point_bounds() -> Vec<(CGRect, Monitor)> {
    let ids = active_display_ids();
    let ns_info = ns_screen_info_map();
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let b = CGDisplayBounds(id);
        let primary = CGDisplayIsMain(id);
        let matched = ns_info.iter().find(|(ns_id, _, _, _)| *ns_id == id);
        let scale = if let Some((_, s, _, _)) = matched {
            *s
        } else {
            let pw = CGDisplayPixelsWide(id) as f64;
            if b.size.width > 0.0 && pw > 0.0 {
                (pw / b.size.width).round().max(1.0)
            } else {
                1.0
            }
        };
        let dpi = (scale * 96.0).round() as u32;
        let rect = points_to_physical_rect(b.origin.x, b.origin.y, b.size.width, b.size.height, scale);
        let work = if let Some((_, _, f_pt, v_pt)) = matched {
            work_rect_from_insets(rect, *f_pt, *v_pt, scale)
        } else {
            rect
        };
        out.push((
            b,
            Monitor {
                rect,
                work,
                primary,
                dpi,
                handle: id as isize,
            },
        ));
    }
    out
}

pub fn monitors() -> Vec<Monitor> {
    monitors_with_point_bounds().into_iter().map(|(_, m)| m).collect()
}

pub fn virtual_screen() -> Rect {
    virtual_screen_from_monitors(&monitors())
}

// --- Still screen capture ---

/// Converts a `CGImage` into a premultiplied opaque BGRA `Pixmap`.
fn cg_image_to_pixmap(img: &CGImage) -> Result<Pixmap, Error> {
    let w = CGImage::width(Some(img));
    let h = CGImage::height(Some(img));
    if w == 0 || h == 0 {
        return Err("captured image has zero dimensions".into());
    }
    let bytes_per_row = w.checked_mul(4).ok_or_else(|| "image width overflow".to_string())?;
    let total = bytes_per_row.checked_mul(h).ok_or_else(|| "image size overflow".to_string())?;
    let mut buf = vec![0u8; total];

    let cs = CGColorSpace::new_device_rgb().ok_or_else(|| "CGColorSpace::new_device_rgb failed".to_string())?;
    let bitmap_info = CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0;

    let ctx = unsafe {
        CGBitmapContextCreate(
            buf.as_mut_ptr() as *mut c_void,
            w,
            h,
            8,
            bytes_per_row,
            Some(&cs),
            bitmap_info,
        )
    }
    .ok_or_else(|| "CGBitmapContextCreate failed".to_string())?;

    let target = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w as f64, h as f64));
    CGContext::draw_image(Some(&ctx), target, Some(img));

    from_bgra_opaque(w as u32, h as u32, buf).ok_or_else(|| "bad pixmap dimensions".to_string())
}

/// Wraps a `CFRetained<CGImage>` so it can cross the ScreenCaptureKit completion handler channel.
struct SendCGImage(CFRetained<CGImage>);
unsafe impl Send for SendCGImage {}

/// Wraps a `Retained<SCShareableContent>` for the completion handler channel.
struct SendContent(Retained<SCShareableContent>);
unsafe impl Send for SendContent {}

/// Captures a display-local rectangle in points using ScreenCaptureKit (`SCScreenshotManager`, macOS 14+).
fn capture_via_sck(
    display_id: CGDirectDisplayID,
    local_pt: CGRect,
    width: usize,
    height: usize,
    cursor: bool,
) -> Option<CFRetained<CGImage>> {
    if !has_screen_permission() {
        return None;
    }
    let timeout = Duration::from_secs(5);

    let (content_tx, content_rx) = mpsc::sync_channel::<Option<SendContent>>(1);
    let content_block = RcBlock::new(move |content: *mut SCShareableContent, _err: *mut NSError| {
        let wrapped = if content.is_null() {
            None
        } else {
            unsafe { Retained::retain(content) }.map(SendContent)
        };
        let _ = content_tx.try_send(wrapped);
    });
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false,
            true,
            &content_block,
        );
    }
    let content = content_rx.recv_timeout(timeout).ok()??.0;
    let displays = unsafe { content.displays() };
    let target_display = (0..displays.count())
        .map(|i| displays.objectAtIndex(i))
        .find(|d| unsafe { d.displayID() } == display_id)
        .or_else(|| (displays.count() > 0).then(|| displays.objectAtIndex(0)))?;

    let empty_windows: Retained<NSArray<objc2_screen_capture_kit::SCWindow>> = NSArray::new();
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &target_display,
            &empty_windows,
        )
    };
    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        config.setSourceRect(local_pt);
        config.setWidth(width);
        config.setHeight(height);
        config.setShowsCursor(cursor);
        config.setCapturesAudio(false);
    }

    let (img_tx, img_rx) = mpsc::sync_channel::<Option<SendCGImage>>(1);
    let img_block = RcBlock::new(move |img: *mut CGImage, _err: *mut NSError| {
        let wrapped = NonNull::new(img).map(|p| SendCGImage(unsafe { CFRetained::retain(p) }));
        let _ = img_tx.try_send(wrapped);
    });
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&img_block),
        );
    }
    img_rx.recv_timeout(timeout).ok()??.0.into()
}

#[allow(deprecated)]
fn capture_via_cg_fallback(
    display_id: CGDirectDisplayID,
    pt_rect: CGRect,
    local_pt: CGRect,
) -> Option<CFRetained<CGImage>> {
    objc2_core_graphics::CGWindowListCreateImage(
        pt_rect,
        CGWindowListOption::OptionOnScreenOnly,
        kCGNullWindowID,
        objc2_core_graphics::CGWindowImageOption::Default,
    )
    .or_else(|| objc2_core_graphics::CGDisplayCreateImageForRect(display_id, local_pt))
}

/// Captures a screen rectangle once using ScreenCaptureKit (`SCScreenshotManager`)
/// with a CoreGraphics (`CGWindowListCreateImage` / `CGDisplayCreateImageForRect`)
/// fallback. Returns a premultiplied opaque BGRA `Pixmap`.
///
/// Note: requires Screen Recording permission on macOS 10.15+.
pub fn capture_rect(r: Rect, cursor: bool) -> Result<Pixmap, Error> {
    if r.is_empty() {
        return Err("empty capture area".into());
    }
    let mons_pt = monitors_with_point_bounds();
    let pt_rect = physical_rect_to_points(r, &mons_pt);
    let (cx, cy) = r.center();
    let display_id = mons_pt
        .iter()
        .find(|(_, m)| m.rect.contains(cx, cy))
        .or_else(|| mons_pt.iter().find(|(_, m)| m.primary))
        .map(|(_, m)| m.handle as CGDirectDisplayID)
        .ok_or_else(|| "no active display found".to_string())?;
    let b = CGDisplayBounds(display_id);
    let local_pt = CGRect::new(
        CGPoint::new(pt_rect.origin.x - b.origin.x, pt_rect.origin.y - b.origin.y),
        pt_rect.size,
    );

    let img: Option<CFRetained<CGImage>> =
        capture_via_sck(display_id, local_pt, r.w as usize, r.h as usize, cursor)
            .or_else(|| capture_via_cg_fallback(display_id, pt_rect, local_pt));

    let Some(img) = img else {
        if !has_screen_permission() {
            return Err("Screen Recording permission is required".into());
        }
        return Err("screen capture returned null image".into());
    };

    let pm = cg_image_to_pixmap(&img)?;
    if pm.width() as i32 == r.w && pm.height() as i32 == r.h {
        Ok(pm)
    } else {
        // Resize/crop to exact requested physical pixel bounds if backing scale rounded differently.
        snapit_gfx::crop(&pm, Rect::new(0, 0, r.w, r.h)).ok_or_else(|| "capture crop failed".into())
    }
}

// --- Window enumeration ---

unsafe fn cf_dict_get_raw(dict: &CFDictionary, key: &str) -> Option<*const c_void> {
    let k = CFString::from_str(key);
    let mut val: *const c_void = std::ptr::null();
    let found = dict.value_if_present(&*k as *const CFString as *const c_void, &mut val);
    if found && !val.is_null() {
        Some(val)
    } else {
        None
    }
}

unsafe fn cf_dict_i64(dict: &CFDictionary, key: &str) -> Option<i64> {
    let ptr = cf_dict_get_raw(dict, key)?;
    let num = &*(ptr as *const CFNumber);
    let mut v: i64 = 0;
    num.value(CFNumberType::SInt64Type, &mut v as *mut i64 as *mut c_void).then_some(v)
}

unsafe fn cf_dict_f64(dict: &CFDictionary, key: &str) -> Option<f64> {
    let ptr = cf_dict_get_raw(dict, key)?;
    let num = &*(ptr as *const CFNumber);
    let mut v: f64 = 0.0;
    num.value(CFNumberType::Float64Type, &mut v as *mut f64 as *mut c_void).then_some(v)
}

unsafe fn cf_dict_string(dict: &CFDictionary, key: &str) -> Option<String> {
    let ptr = cf_dict_get_raw(dict, key)?;
    let s = &*(ptr as *const CFString);
    Some(s.to_string())
}

unsafe fn cf_dict_bounds(dict: &CFDictionary) -> Option<(f64, f64, f64, f64)> {
    let ptr = cf_dict_get_raw(dict, "kCGWindowBounds")?;
    let b = &*(ptr as *const CFDictionary);
    let x = cf_dict_f64(b, "X")?;
    let y = cf_dict_f64(b, "Y")?;
    let w = cf_dict_f64(b, "Width")?;
    let h = cf_dict_f64(b, "Height")?;
    Some((x, y, w, h))
}

pub(crate) fn window_owner_pid(hwnd: isize) -> Option<i32> {
    let opts = CGWindowListOption::OptionIncludingWindow;
    let list: CFRetained<CFArray> = CGWindowListCopyWindowInfo(opts, hwnd as u32)?;
    let n = list.count();
    for i in 0..n {
        let ptr = unsafe { list.value_at_index(i) };
        if ptr.is_null() {
            continue;
        }
        let dict = unsafe { &*(ptr as *const CFDictionary) };
        if let Some(pid) = unsafe { cf_dict_i64(dict, "kCGWindowOwnerPID") } {
            return Some(pid as i32);
        }
    }
    None
}

pub fn window_rect(hwnd: isize) -> Option<Rect> {
    let mons_pt = monitors_with_point_bounds();
    let list: CFRetained<CFArray> =
        CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, hwnd as u32)?;
    let n = list.count();
    for i in 0..n {
        let ptr = unsafe { list.value_at_index(i) };
        if ptr.is_null() {
            continue;
        }
        let dict = unsafe { &*(ptr as *const CFDictionary) };
        if let Some(bounds) = unsafe { cf_dict_bounds(dict) } {
            let r = points_rect_to_physical(bounds, &mons_pt);
            return (!r.is_empty()).then_some(r);
        }
    }
    None
}

pub fn foreground_window() -> Option<(isize, Rect)> {
    let front_pid = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier())?;
    let mons_pt = monitors_with_point_bounds();
    let opts = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let list: CFRetained<CFArray> = CGWindowListCopyWindowInfo(opts, kCGNullWindowID)?;
    let n = list.count();
    for i in 0..n {
        let ptr = unsafe { list.value_at_index(i) };
        if ptr.is_null() {
            continue;
        }
        let dict = unsafe { &*(ptr as *const CFDictionary) };
        let layer = unsafe { cf_dict_i64(dict, "kCGWindowLayer") }.unwrap_or(-1);
        if layer != 0 {
            continue;
        }
        let pid = unsafe { cf_dict_i64(dict, "kCGWindowOwnerPID") }.unwrap_or(-1) as i32;
        if pid != front_pid {
            continue;
        }
        let Some(win_id) = (unsafe { cf_dict_i64(dict, "kCGWindowNumber") }) else { continue };
        let Some(bounds) = (unsafe { cf_dict_bounds(dict) }) else { continue };
        let r = points_rect_to_physical(bounds, &mons_pt);
        if r.w >= 8 && r.h >= 8 {
            return Some((win_id as isize, r));
        }
    }
    None
}

pub fn visible_windows() -> Vec<WindowInfo> {
    let mons_pt = monitors_with_point_bounds();
    let own_pid = std::process::id() as i64;
    let opts = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) else {
        return Vec::new();
    };
    let n = list.count();
    let mut out = Vec::new();
    for i in 0..n {
        let ptr = unsafe { list.value_at_index(i) };
        if ptr.is_null() {
            continue;
        }
        let dict = unsafe { &*(ptr as *const CFDictionary) };
        let layer = unsafe { cf_dict_i64(dict, "kCGWindowLayer") }.unwrap_or(-1);
        if layer != 0 {
            continue;
        }
        let alpha = unsafe { cf_dict_f64(dict, "kCGWindowAlpha") }.unwrap_or(1.0);
        if alpha <= 0.0 {
            continue;
        }
        let owner = unsafe { cf_dict_string(dict, "kCGWindowOwnerName") }.unwrap_or_default();
        if SYSTEM_OWNERS.iter().any(|s| *s == owner) {
            continue;
        }
        let title = unsafe { cf_dict_string(dict, "kCGWindowName") }.unwrap_or_default();
        let pid = unsafe { cf_dict_i64(dict, "kCGWindowOwnerPID") }.unwrap_or(-1);
        if pid == own_pid && (title == "SnapItOverlay" || title.starts_with("SnapItRec")) {
            continue;
        }
        let Some(win_id) = (unsafe { cf_dict_i64(dict, "kCGWindowNumber") }) else { continue };
        let Some(bounds) = (unsafe { cf_dict_bounds(dict) }) else { continue };
        let rect = points_rect_to_physical(bounds, &mons_pt);
        if rect.w < 8 || rect.h < 8 {
            continue;
        }
        out.push(WindowInfo {
            hwnd: win_id as isize,
            rect,
            title: if title.is_empty() { owner } else { title },
            client: rect,
            children: Vec::new(),
        });
    }
    out
}

// Keep unused imports silent if feature flags vary.
#[allow(dead_code)]
fn _type_check_marker(_: Option<NonNull<CFType>>) {
    let _ = CGDisplayPixelsHigh;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appkit_to_top_left_flips_y_against_primary_height() {
        // Primary display 1440x900; window at bottom-left (100, 200), size 400x300
        // Top-left Y = 900 - (200 + 300) = 400.
        let r = appkit_to_top_left_points((100.0, 200.0, 400.0, 300.0), 900.0);
        assert_eq!(r, (100.0, 400.0, 400.0, 300.0));
    }

    #[test]
    fn points_to_physical_scales_retina_2x() {
        assert_eq!(
            points_to_physical_rect(10.0, 20.0, 100.0, 50.0, 2.0),
            Rect::new(20, 40, 200, 100)
        );
        assert_eq!(
            points_to_physical_rect(10.0, 20.0, 100.0, 50.0, 1.0),
            Rect::new(10, 20, 100, 50)
        );
    }

    #[test]
    fn work_rect_applies_menu_bar_and_dock_insets() {
        let mon_phys = Rect::new(0, 0, 2880, 1800); // 1440x900 @ 2x
        let frame = (0.0, 0.0, 1440.0, 900.0);
        let visible = (0.0, 70.0, 1440.0, 806.0); // 24pt menu bar top, 70pt dock bottom
        assert_eq!(
            work_rect_from_insets(mon_phys, frame, visible, 2.0),
            Rect::new(0, 48, 2880, 1612)
        );
    }

    #[test]
    fn virtual_screen_unions_multi_monitor_setup() {
        let mons = [
            Monitor { rect: Rect::new(0, 0, 2880, 1800), work: Rect::new(0, 48, 2880, 1752), primary: true, dpi: 192, handle: 1 },
            Monitor { rect: Rect::new(-1920, 0, 1920, 1080), work: Rect::new(-1920, 0, 1920, 1080), primary: false, dpi: 96, handle: 2 },
        ];
        assert_eq!(virtual_screen_from_monitors(&mons), Rect::new(-1920, 0, 4800, 1800));
    }

    #[test]
    fn mixed_dpi_round_trip_between_points_and_physical() {
        let mons_pt = vec![
            (
                CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1440.0, 900.0)),
                Monitor { rect: Rect::new(0, 0, 2880, 1800), work: Rect::new(0, 48, 2880, 1752), primary: true, dpi: 192, handle: 1 },
            ),
            (
                CGRect::new(CGPoint::new(1440.0, 0.0), CGSize::new(1920.0, 1080.0)),
                Monitor { rect: Rect::new(2880, 0, 1920, 1080), work: Rect::new(2880, 0, 1920, 1080), primary: false, dpi: 96, handle: 2 },
            ),
        ];
        let win_pt = (1540.0, 100.0, 400.0, 300.0);
        let phys = points_rect_to_physical(win_pt, &mons_pt);
        assert_eq!(phys, Rect::new(2980, 100, 400, 300));
        let back = physical_rect_to_points(phys, &mons_pt);
        assert_eq!(back.origin.x, 1540.0);
        assert_eq!(back.origin.y, 100.0);
        assert_eq!(back.size.width, 400.0);
        assert_eq!(back.size.height, 300.0);
    }
}
