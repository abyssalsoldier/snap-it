//! Runtime icons for the tray and windows, rendered from the shared brand art.

/// Builds a straight-alpha BGRA pixel buffer at `size` pixels.
#[allow(dead_code)]
pub fn bgra_straight(size: u32) -> Vec<u8> {
    let pm = snapit_gfx::brand::icon(size);
    let mut dst = vec![0u8; (size * size * 4) as usize];
    for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(pm.data().as_chunks::<4>().0) {
        let a = s[3] as u32;
        let un = |c: u8| (c as u32 * 255).checked_div(a).unwrap_or(0).min(255) as u8;
        d.copy_from_slice(&[un(s[0]), un(s[1]), un(s[2]), s[3]]);
    }
    dst
}

/// Builds a Windows HICON (straight-alpha BGRA) at `size` pixels.
#[cfg(windows)]
pub fn hicon(size: u32) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::Graphics::Gdi::{
        CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

    let pm = snapit_gfx::brand::icon(size);
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
        for (d, s) in dst.as_chunks_mut::<4>().0.iter_mut().zip(pm.data().as_chunks::<4>().0) {
            let a = s[3] as u32;
            let un = |c: u8| (c as u32 * 255).checked_div(a).unwrap_or(0).min(255) as u8;
            d.copy_from_slice(&[un(s[0]), un(s[1]), un(s[2]), s[3]]);
        }
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() };
        let icon: Option<HICON> = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// Builds a macOS `NSImage` rendered from the shared brand icon art.
#[cfg(target_os = "macos")]
#[allow(dead_code)]
pub fn nsimage(size: u32) -> Option<objc2::rc::Retained<objc2_app_kit::NSImage>> {
    use objc2::AnyThread;
    use objc2_app_kit::NSImage;
    use objc2_foundation::{NSData, NSSize};

    let pm = snapit_gfx::brand::icon(size);
    let png = snapit_gfx::io::encode(&pm, snapit_gfx::io::Format::Png, 100).ok()?;
    let data = NSData::with_bytes(&png);
    let img = NSImage::initWithData(NSImage::alloc(), &data)?;
    img.setSize(NSSize::new(18.0, 18.0));
    img.setTemplate(false);
    Some(img)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn nsimage_returns_18pt_color_icon() {
        let img = nsimage(36).expect("nsimage(36) should build from brand icon");
        let sz = img.size();
        assert_eq!((sz.width, sz.height), (18.0, 18.0));
        assert!(!img.isTemplate(), "brand gradient icon must not be marked as template");
    }
}
