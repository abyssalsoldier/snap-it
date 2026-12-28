//! Off-screen BGRA pixel buffer whose memory tiny-skia draws into directly.
//!
//! - On Windows: a GDI DIB section presented via `BitBlt` with no pixel conversion.
//! - On macOS: an aligned `Vec<u8>` BGRA buffer wrapped in a `CGImage` and presented
//!   on the view's `CALayer`.

use snapit_gfx::tiny_skia::PixmapMut;
#[cfg(windows)]
use snapit_gfx::Rect;

#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, SRCCOPY,
};

#[cfg(windows)]
pub struct Backbuffer {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    pub w: u32,
    pub h: u32,
}

#[cfg(windows)]
impl Backbuffer {
    pub fn new(w: u32, h: u32) -> Option<Backbuffer> {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, bmp.into());
            Some(Backbuffer { dc, bmp, old, bits: bits as *mut u8, w, h })
        }
    }

    /// Recreates the buffer if the size changed. Contents are not preserved.
    pub fn ensure(slot: &mut Option<Backbuffer>, w: u32, h: u32) {
        if slot.as_ref().is_none_or(|b| b.w != w.max(1) || b.h != h.max(1)) {
            *slot = Backbuffer::new(w, h);
        }
    }

    pub fn pixmap(&mut self) -> PixmapMut<'_> {
        let len = self.w as usize * self.h as usize * 4;
        let data = unsafe { std::slice::from_raw_parts_mut(self.bits, len) };
        PixmapMut::from_bytes(data, self.w, self.h).expect("valid size")
    }

    /// A copy of the current contents (opaque).
    pub fn to_pixmap(&self) -> Option<snapit_gfx::tiny_skia::Pixmap> {
        let len = self.w as usize * self.h as usize * 4;
        let data = unsafe { std::slice::from_raw_parts(self.bits, len) }.to_vec();
        snapit_gfx::io::from_bgra_opaque(self.w, self.h, data)
    }

    pub fn present(&self, hdc: HDC, r: Rect) {
        unsafe {
            let _ = BitBlt(hdc, r.x, r.y, r.w, r.h, Some(self.dc), r.x, r.y, SRCCOPY);
        }
    }
}

#[cfg(windows)]
impl Drop for Backbuffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Handles WM_PAINT by blitting only the rectangles of the update region (not its
/// bounding box), so two small changes far apart don't copy the space between them.
#[cfg(windows)]
pub fn paint_region(hwnd: windows::Win32::Foundation::HWND, bb: Option<&Backbuffer>) {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateRectRgn, DeleteObject, EndPaint, GetRegionData, GetUpdateRgn, PAINTSTRUCT, RGNDATA, RGNDATAHEADER,
    };
    unsafe {
        let mut rects: Vec<Rect> = Vec::new();
        let rgn = CreateRectRgn(0, 0, 0, 0);
        if GetUpdateRgn(hwnd, rgn, false).0 > 1 {
            let size = GetRegionData(rgn, 0, None);
            if size as usize >= std::mem::size_of::<RGNDATAHEADER>() {
                let mut buf = vec![0u8; size as usize];
                if GetRegionData(rgn, size, Some(buf.as_mut_ptr() as *mut RGNDATA)) == size {
                    let hdr = &*(buf.as_ptr() as *const RGNDATAHEADER);
                    let n = hdr.nCount as usize;
                    if n <= 256 {
                        let first = buf.as_ptr().add(hdr.dwSize as usize) as *const RECT;
                        for i in 0..n {
                            let r = *first.add(i);
                            rects.push(Rect::from_ltrb(r.left, r.top, r.right, r.bottom));
                        }
                    }
                }
            }
        }
        let _ = DeleteObject(rgn.into());
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        if let Some(bb) = bb {
            if rects.is_empty() {
                let r = ps.rcPaint;
                rects.push(Rect::from_ltrb(r.left, r.top, r.right, r.bottom));
            }
            for r in rects {
                bb.present(hdc, r);
            }
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

/// Handles WM_PAINT by blitting the dirty part of `bb`.
#[cfg(windows)]
pub fn paint(hwnd: windows::Win32::Foundation::HWND, bb: Option<&Backbuffer>) {
    use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        if let Some(bb) = bb {
            let r = ps.rcPaint;
            bb.present(hdc, Rect::from_ltrb(r.left, r.top, r.right, r.bottom));
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

#[cfg(target_os = "macos")]
pub struct Backbuffer {
    buf: Vec<u8>,
    pub w: u32,
    pub h: u32,
}

#[cfg(target_os = "macos")]
impl Backbuffer {
    pub fn new(w: u32, h: u32) -> Option<Backbuffer> {
        let (w, h) = (w.max(1), h.max(1));
        let len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        Some(Backbuffer { buf: vec![0u8; len], w, h })
    }

    /// Recreates the buffer if the size changed. Contents are not preserved.
    pub fn ensure(slot: &mut Option<Backbuffer>, w: u32, h: u32) {
        if slot.as_ref().is_none_or(|b| b.w != w.max(1) || b.h != h.max(1)) {
            *slot = Backbuffer::new(w, h);
        }
    }

    pub fn pixmap(&mut self) -> PixmapMut<'_> {
        PixmapMut::from_bytes(&mut self.buf, self.w, self.h).expect("valid size")
    }

    /// A copy of the current contents (opaque).
    pub fn to_pixmap(&self) -> Option<snapit_gfx::tiny_skia::Pixmap> {
        snapit_gfx::io::from_bgra_opaque(self.w, self.h, self.buf.clone())
    }

    /// Builds a `CGImage` from the BGRA pixel buffer for presentation via `CALayer`.
    pub fn to_cgimage(&self) -> Option<objc2_core_foundation::CFRetained<objc2_core_graphics::CGImage>> {
        use objc2_core_foundation::CFData;
        use objc2_core_graphics::{
            CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage,
            CGImageAlphaInfo, CGImageByteOrderInfo,
        };
        let cs = CGColorSpace::new_device_rgb()?;
        let data = CFData::from_bytes(&self.buf);
        let provider = CGDataProvider::with_cf_data(Some(&data))?;
        let bitmap_info = CGBitmapInfo(
            CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0,
        );
        let bytes_per_row = (self.w as usize) * 4;
        unsafe {
            CGImage::new(
                self.w as usize,
                self.h as usize,
                8,
                32,
                bytes_per_row,
                Some(&cs),
                bitmap_info,
                Some(&provider),
                std::ptr::null(),
                false,
                CGColorRenderingIntent::RenderingIntentDefault,
            )
        }
    }

    pub fn present(&self, handle: super::platform::mac::WinHandle) {
        super::platform::mac::present_backbuffer(handle, self);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn mac_backbuffer_creates_bgra_and_cgimage() {
        let mut bb = Backbuffer::new(16, 12).expect("backbuffer");
        bb.pixmap().fill(snapit_gfx::Rgba::rgb(255, 0, 0).color());
        let pm = bb.to_pixmap().expect("to_pixmap");
        assert_eq!((pm.width(), pm.height()), (16, 12));
        let img = bb.to_cgimage().expect("cgimage");
        assert_eq!(objc2_core_graphics::CGImage::width(Some(&img)), 16);
        assert_eq!(objc2_core_graphics::CGImage::height(Some(&img)), 12);
    }
}
