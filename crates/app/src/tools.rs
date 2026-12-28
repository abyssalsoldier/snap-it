//! On-device OCR and QR codes.
//! - Windows: `Windows.Media.Ocr` (fully on-device).
//! - macOS: Apple `Vision` (`VNImageRequestHandler` + `VNRecognizeTextRequest`, accurate
//!   level with automatic language detection supporting English + Spanish).
//! - QR scanning/generation: shared `rqrr` + `qrcode`.
//! Both run on worker threads and report back through the command queue.

use snapit_gfx::tiny_skia::Pixmap;
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::app::{self, Command};

#[cfg(windows)]
pub const WM_TOOL_RESULT: u32 = WM_APP + 4;

pub enum ToolResult {
    Ocr(Result<String, String>),
    Qr(Option<String>),
}

#[cfg(windows)]
fn post_result(r: ToolResult) {
    let hwnd = app::main_hwnd().0 as isize;
    let raw = Box::into_raw(Box::new(r));
    unsafe {
        if PostMessageW(Some(HWND(hwnd as *mut _)), WM_TOOL_RESULT, WPARAM(0), LPARAM(raw as isize)).is_err() {
            drop(Box::from_raw(raw));
        }
    }
}

#[cfg(target_os = "macos")]
static RESULT_HANDLER: std::sync::OnceLock<std::sync::Mutex<Option<Box<dyn Fn(ToolResult) + Send + Sync + 'static>>>> =
    std::sync::OnceLock::new();

#[cfg(target_os = "macos")]
#[allow(dead_code)]
pub fn set_result_handler(f: impl Fn(ToolResult) + Send + Sync + 'static) {
    let cell = RESULT_HANDLER.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut g) = cell.lock() {
        *g = Some(Box::new(f));
    }
}

#[cfg(target_os = "macos")]
fn post_result(r: ToolResult) {
    if let Some(cell) = RESULT_HANDLER.get() {
        if let Ok(g) = cell.lock() {
            if let Some(cb) = g.as_ref() {
                cb(r);
                return;
            }
        }
    }
    // Safe fallback if no handler is registered yet.
    on_result(r);
}

pub fn ocr(img: Pixmap) {
    std::thread::spawn(move || {
        let r = recognize(&img);
        post_result(ToolResult::Ocr(r));
    });
}

pub fn scan_qr(img: Pixmap) {
    std::thread::spawn(move || post_result(ToolResult::Qr(decode_qr(&img))));
}

fn preview(s: &str) -> String {
    let one_line: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() > 120 {
        format!("{}…", one_line.chars().take(120).collect::<String>())
    } else {
        one_line
    }
}

pub fn on_result(r: ToolResult) {
    match r {
        ToolResult::Ocr(Ok(text)) if text.trim().is_empty() => {
            app::post(Command::Notify { title: "No text found".into(), body: "Try selecting a larger or sharper area.".into() })
        }
        ToolResult::Ocr(Ok(text)) => {
            let _ = crate::clipboard::set_text(&text);
            app::post(Command::Notify { title: "Text copied".into(), body: preview(&text) });
        }
        ToolResult::Ocr(Err(e)) => app::post(Command::Notify { title: "Text recognition failed".into(), body: e }),
        ToolResult::Qr(Some(content)) => {
            let _ = crate::clipboard::set_text(&content);
            let is_link = content.starts_with("https://");
            if is_link {
                app::with(|s| s.pending_click = Some(crate::app::Click::Url(content.clone())));
            }
            let body = if is_link { format!("{}\nCopied. Click to open the link.", preview(&content)) } else { format!("{}\nCopied to the clipboard.", preview(&content)) };
            app::post(Command::Notify { title: "QR code found".into(), body });
        }
        ToolResult::Qr(None) => app::post(Command::Notify { title: "No QR code found".into(), body: "Select the code a little more generously and try again.".into() }),
    }
}

// ---------------- OCR (Windows) ----------------

#[cfg(windows)]
fn recognize(img: &Pixmap) -> Result<String, String> {
    use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let err = |e: windows::core::Error| e.message().to_string();
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| "No OCR language is installed. Add a language with OCR support in Windows Settings > Time & language.".to_string())?;

    // Small text recognises far better when upscaled; very large images must be shrunk.
    let max = OcrEngine::MaxImageDimension().unwrap_or(10_000) as f32;
    let (w, h) = (img.width() as f32, img.height() as f32);
    let k = if h < 120.0 { (3.0f32).min(max / w.max(h)) } else if w.max(h) > max { max / w.max(h) } else { 1.0 };
    let scaled;
    let src = if (k - 1.0).abs() > 0.01 {
        scaled = snapit_gfx::effects::resize(img, (w * k).round() as u32, (h * k).round() as u32).ok_or("resize failed")?;
        &scaled
    } else {
        img
    };

    let writer = DataWriter::new().map_err(err)?;
    writer.WriteBytes(src.data()).map_err(err)?;
    let buffer = writer.DetachBuffer().map_err(err)?;
    let bmp = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(&buffer, BitmapPixelFormat::Bgra8, src.width() as i32, src.height() as i32, BitmapAlphaMode::Premultiplied).map_err(err)?;
    let result = engine.RecognizeAsync(&bmp).map_err(err)?.get().map_err(err)?;
    let mut out = Vec::new();
    for line in result.Lines().map_err(err)? {
        out.push(line.Text().map_err(err)?.to_string());
    }
    Ok(out.join("\n"))
}

// ---------------- OCR (macOS Apple Vision) ----------------

#[cfg(target_os = "macos")]
#[link(name = "Vision", kind = "framework")]
extern "C" {}

#[cfg(target_os = "macos")]
pub fn recognize(img: &Pixmap) -> Result<String, String> {
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{msg_send, sel};
    use objc2_core_foundation::{CFData, CFRetained};
    use objc2_core_graphics::{
        CGBitmapInfo, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
        CGColorRenderingIntent,
    };
    use objc2_foundation::{NSArray, NSDictionary, NSString};

    // Small text recognises far better when upscaled.
    let (w, h) = (img.width() as f32, img.height() as f32);
    let max = 8192.0f32;
    let k = if h < 120.0 {
        (3.0f32).min(max / w.max(h))
    } else if w.max(h) > max {
        max / w.max(h)
    } else {
        1.0
    };
    let scaled;
    let src = if (k - 1.0).abs() > 0.01 {
        scaled = snapit_gfx::effects::resize(img, (w * k).round() as u32, (h * k).round() as u32)
            .ok_or("resize failed")?;
        &scaled
    } else {
        img
    };

    let (pw, ph) = (src.width() as usize, src.height() as usize);
    let bytes_per_row = pw * 4;
    let cf_data: CFRetained<CFData> = CFData::from_bytes(src.data());
    let provider = CGDataProvider::with_cf_data(Some(&cf_data))
        .ok_or_else(|| "could not create CGDataProvider".to_string())?;
    let color_space = CGColorSpace::new_device_rgb()
        .ok_or_else(|| "could not create CGColorSpace".to_string())?;
    // Snap It Pixmap stores premultiplied BGRA in memory -> 32-bit little-endian, alpha first.
    let bitmap_info = CGBitmapInfo(
        CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0,
    );
    let cg_image = unsafe {
        CGImage::new(
            pw,
            ph,
            8,
            32,
            bytes_per_row,
            Some(&color_space),
            bitmap_info,
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
    .ok_or_else(|| "could not create CGImage for OCR".to_string())?;

    objc2::rc::autoreleasepool(|_| unsafe {
        let request_cls = AnyClass::get(c"VNRecognizeTextRequest")
            .ok_or_else(|| "Vision framework unavailable".to_string())?;
        let handler_cls = AnyClass::get(c"VNImageRequestHandler")
            .ok_or_else(|| "VNImageRequestHandler unavailable".to_string())?;

        let req: *mut AnyObject = msg_send![request_cls, new];
        if req.is_null() {
            return Err("could not allocate VNRecognizeTextRequest".into());
        }
        // VNRequestTextRecognitionLevelAccurate == 0
        let _: () = msg_send![req, setRecognitionLevel: 0isize];
        let _: () = msg_send![req, setUsesLanguageCorrection: Bool::YES];
        // Automatic language detection (macOS 13+).
        let responds_auto: Bool = msg_send![req, respondsToSelector: sel!(setAutomaticallyDetectsLanguage:)];
        if responds_auto.as_bool() {
            let _: () = msg_send![req, setAutomaticallyDetectsLanguage: Bool::YES];
        }
        // Explicitly include English + Spanish.
        let en = NSString::from_str("en-US");
        let es = NSString::from_str("es-ES");
        let langs = NSArray::from_slice(&[&*en, &*es]);
        let _: () = msg_send![req, setRecognitionLanguages: &*langs];

        let opts = NSDictionary::<NSString, AnyObject>::new();
        let handler_alloc: *mut AnyObject = msg_send![handler_cls, alloc];
        let cg_ptr = CFRetained::as_ptr(&cg_image).as_ptr();
        let handler: *mut AnyObject = msg_send![handler_alloc, initWithCGImage: cg_ptr, options: &*opts];
        if handler.is_null() {
            let _: () = msg_send![req, release];
            return Err("could not create VNImageRequestHandler".into());
        }

        let req_array: *mut AnyObject = msg_send![
            AnyClass::get(c"NSArray").unwrap(),
            arrayWithObject: req
        ];
        let mut ns_err: *mut AnyObject = std::ptr::null_mut();
        let ok: Bool = msg_send![handler, performRequests: req_array, error: &mut ns_err];
        if !ok.as_bool() {
            let msg = if !ns_err.is_null() {
                let desc: *const NSString = msg_send![ns_err, localizedDescription];
                if !desc.is_null() {
                    (*desc).to_string()
                } else {
                    "Vision OCR failed".into()
                }
            } else {
                "Vision OCR failed".into()
            };
            let _: () = msg_send![handler, release];
            let _: () = msg_send![req, release];
            return Err(msg);
        }

        let mut lines = Vec::new();
        let results: *mut AnyObject = msg_send![req, results];
        if !results.is_null() {
            let count: usize = msg_send![results, count];
            for i in 0..count {
                let obs: *mut AnyObject = msg_send![results, objectAtIndex: i];
                if obs.is_null() {
                    continue;
                }
                let candidates: *mut AnyObject = msg_send![obs, topCandidates: 1usize];
                if candidates.is_null() {
                    continue;
                }
                let c_count: usize = msg_send![candidates, count];
                if c_count == 0 {
                    continue;
                }
                let top: *mut AnyObject = msg_send![candidates, objectAtIndex: 0usize];
                if top.is_null() {
                    continue;
                }
                let ns_str: *const NSString = msg_send![top, string];
                if !ns_str.is_null() {
                    lines.push((*ns_str).to_string());
                }
            }
        }

        let _: () = msg_send![handler, release];
        let _: () = msg_send![req, release];
        Ok(lines.join("\n"))
    })
}

// ---------------- QR ----------------

fn luma(pm: &Pixmap) -> Vec<u8> {
    pm.data().as_chunks::<4>().0.iter().map(|p| ((p[2] as u32 * 299 + p[1] as u32 * 587 + p[0] as u32 * 114) / 1000) as u8).collect()
}

pub fn decode_qr(pm: &Pixmap) -> Option<String> {
    let attempt = |pm: &Pixmap| -> Option<String> {
        let (w, h) = (pm.width() as usize, pm.height() as usize);
        let g = luma(pm);
        let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| g[y * w + x]);
        prepared.detect_grids().into_iter().find_map(|grid| grid.decode().ok().map(|(_, s)| s))
    };
    attempt(pm).or_else(|| {
        // Tiny codes: try again at 3x.
        if pm.width().max(pm.height()) < 600 {
            let big = snapit_gfx::effects::resize(pm, pm.width() * 3, pm.height() * 3)?;
            attempt(&big)
        } else {
            None
        }
    })
}

/// Renders `text` as a QR code with a 4-module quiet zone, `module` pixels per module.
pub fn make_qr(text: &str, module: u32) -> Option<Pixmap> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let n = code.width() as u32;
    let quiet = 4;
    let size = (n + quiet * 2) * module;
    let mut pm = Pixmap::new(size, size)?;
    pm.fill(snapit_gfx::Rgba::WHITE.color());
    let colors = code.to_colors();
    let black = snapit_gfx::Rgba::BLACK.paint();
    for (i, c) in colors.iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (x, y) = ((i as u32 % n + quiet) * module, (i as u32 / n + quiet) * module);
            if let Some(r) = snapit_gfx::tiny_skia::Rect::from_xywh(x as f32, y as f32, module as f32, module as f32) {
                let mut p = black.clone();
                p.anti_alias = false;
                pm.fill_rect(r, &p, snapit_gfx::tiny_skia::Transform::identity(), None);
            }
        }
    }
    Some(pm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_round_trip() {
        let text = "https://example.com/snap-it?q=1";
        let img = make_qr(text, 4).unwrap();
        assert_eq!(decode_qr(&img).as_deref(), Some(text));
        // Embedded in a larger, noisy-ish canvas.
        let mut canvas = Pixmap::new(img.width() + 80, img.height() + 60).unwrap();
        canvas.fill(snapit_gfx::Rgba::rgb(230, 230, 230).color());
        snapit_gfx::blit(&mut canvas.as_mut(), &img, 40, 30);
        assert_eq!(decode_qr(&canvas).as_deref(), Some(text));
        assert!(decode_qr(&Pixmap::new(50, 50).unwrap()).is_none());
    }

    #[test]
    fn ocr_reads_rendered_text() {
        // Uses the on-device OS OCR engine (Windows.Media.Ocr / Apple Vision).
        let mut pm = Pixmap::new(420, 80).unwrap();
        pm.fill(snapit_gfx::Rgba::WHITE.color());
        snapit_gfx::text::draw(&mut pm.as_mut(), "Snap It reads text", 12.0, 18.0, 36.0, false, snapit_gfx::Rgba::BLACK, None);
        match recognize(&pm) {
            Ok(t) => assert!(t.to_lowercase().contains("snap"), "got {t:?}"),
            Err(e) => eprintln!("OCR unavailable here: {e}"),
        }
    }
}
