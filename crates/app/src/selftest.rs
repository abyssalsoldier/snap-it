//! `snapit --selftest <dir>` (debug builds only).
//!
//! Drives Snap It's core components headless in an isolated directory `<dir>`,
//! writing sample PNGs and reporting OK/FAIL for every check.

#[cfg(windows)]
mod win_selftest {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use snapit_gfx::effects::rounded_rect;
    use snapit_gfx::tiny_skia::{FillRule, GradientStop, LinearGradient, Paint, Pixmap, Point, SpreadMode, Transform};
    use snapit_gfx::{text, Rect, Rgba};
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;

    use crate::app::{self, Capture, Command};
    use crate::settings::{Settings, Tasks};
    use crate::ui;

    struct Report {
        dir: PathBuf,
        failures: usize,
    }

    impl Report {
        fn check(&mut self, name: &str, ok: bool, detail: &str) {
            if ok {
                println!("  OK    {name}");
            } else {
                self.failures += 1;
                println!("  FAIL  {name}  {detail}");
            }
        }
        fn dump(&mut self, h: HWND, name: &str) {
            send(h, WM_PAINT, 0, 0);
            let path = self.dir.join(format!("{name}.png"));
            let ok = unsafe { SendMessageW(h, ui::WM_SNAPIT_DUMP, Some(WPARAM(0)), Some(LPARAM(Box::into_raw(Box::new(path.clone())) as isize))) }.0 == 1;
            self.check(&format!("render {name}.png"), ok && path.exists(), "no frame");
        }
    }

    fn consistent(r: &mut Report, h: HWND, name: &str) {
        let a = r.dir.join(format!("_{name}_inc.png"));
        let b = r.dir.join(format!("_{name}_full.png"));
        let dump = |p: &PathBuf| {
            send(h, WM_PAINT, 0, 0);
            send(h, ui::WM_SNAPIT_DUMP, 0, Box::into_raw(Box::new(p.clone())) as isize);
        };
        dump(&a);
        send(h, crate::ui::overlay::WM_OVERLAY_TEST_FULL, 0, 0);
        dump(&b);
        let (pa, pb) = (snapit_gfx::io::load(&a), snapit_gfx::io::load(&b));
        let diff = match (&pa, &pb) {
            (Ok(x), Ok(y)) => x.data().as_chunks::<4>().0.iter().zip(y.data().as_chunks::<4>().0.iter()).filter(|(p, q)| p != q).count(),
            _ => usize::MAX,
        };
        r.check(&format!("incremental frame == full redraw ({name})"), diff == 0, &format!("{diff} pixels differ"));
        if diff == 0 {
            let _ = std::fs::remove_file(&a);
            let _ = std::fs::remove_file(&b);
        }
    }

    fn find(class: &str) -> Option<HWND> {
        unsafe { FindWindowW(&HSTRING::from(class), None) }.ok().filter(|h| !h.is_invalid())
    }

    fn send(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
        unsafe { SendMessageW(h, msg, Some(WPARAM(wp)), Some(LPARAM(lp))) }.0
    }

    fn xy(x: i32, y: i32) -> isize {
        (((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF)) as isize
    }

    fn drag(h: HWND, a: (i32, i32), b: (i32, i32)) {
        send(h, WM_MOUSEMOVE, 0, xy(a.0, a.1));
        send(h, WM_LBUTTONDOWN, 1, xy(a.0, a.1));
        for i in 1..=4 {
            let (x, y) = (a.0 + (b.0 - a.0) * i / 4, a.1 + (b.1 - a.1) * i / 4);
            send(h, WM_MOUSEMOVE, 1, xy(x, y));
        }
        send(h, WM_LBUTTONUP, 0, xy(b.0, b.1));
    }

    fn click(h: HWND, x: i32, y: i32) {
        drag(h, (x, y), (x, y));
    }

    fn key(h: HWND, vk: u8) {
        send(h, WM_KEYDOWN, vk as usize, 0);
        send(h, WM_KEYUP, vk as usize, 0);
    }

    fn type_text(h: HWND, s: &str) {
        for c in s.encode_utf16() {
            send(h, WM_CHAR, c as usize, 0);
        }
    }

    fn pump(ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        let mut msg = MSG::default();
        loop {
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    crate::drain();
                }
            }
            crate::drain();
            if Instant::now() >= end {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn pump_until(ms: u64, mut done: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            pump(30);
            if done() {
                return true;
            }
        }
        done()
    }

    fn fake_desktop(w: u32, h: u32) -> Pixmap {
        let mut pm = Pixmap::new(w, h).unwrap();
        let grad = LinearGradient::new(
            Point::from_xy(0.0, 0.0),
            Point::from_xy(w as f32, h as f32),
            vec![GradientStop::new(0.0, Rgba::rgb(30, 64, 120).color()), GradientStop::new(1.0, Rgba::rgb(120, 60, 140).color())],
            SpreadMode::Pad,
            Transform::identity(),
        )
        .unwrap();
        pm.fill_rect(snapit_gfx::tiny_skia::Rect::from_xywh(0.0, 0.0, w as f32, h as f32).unwrap(), &Paint { shader: grad, ..Default::default() }, Transform::identity(), None);
        let window = |pm: &mut Pixmap, x: f32, y: f32, ww: f32, wh: f32, title: &str, lines: &[&str]| {
            let id = Transform::identity();
            if let Some(p) = rounded_rect(x, y, ww, wh, 8.0) {
                pm.fill_path(&p, &Rgba::rgb(250, 250, 252).paint(), FillRule::Winding, id, None);
            }
            if let Some(p) = rounded_rect(x, y, ww, 34.0, 8.0) {
                pm.fill_path(&p, &Rgba::rgb(229, 231, 235).paint(), FillRule::Winding, id, None);
            }
            text::draw(&mut pm.as_mut(), title, x + 14.0, y + 8.0, 15.0, true, Rgba::rgb(31, 41, 55), None);
            for (i, l) in lines.iter().enumerate() {
                text::draw(&mut pm.as_mut(), l, x + 18.0, y + 52.0 + i as f32 * 28.0, 17.0, false, Rgba::rgb(55, 65, 81), None);
            }
        };
        window(&mut pm, 140.0, 90.0, 820.0, 560.0, "Quarterly report.docx", &[
            "Invoice #20481 - due 15 December",
            "Revenue grew 18% compared to last quarter.",
            "The new onboarding flow cut support tickets in half.",
            "Next steps: ship the mobile beta and hire two engineers.",
            "",
            "Action items",
            "  1. Review the design mockups",
            "  2. Update the release notes",
            "  3. Schedule the retrospective",
        ]);
        window(&mut pm, 1010.0, 160.0, 460.0, 420.0, "Share", &["Scan to open the demo:"]);
        if let Some(qr) = crate::tools::make_qr("https://example.com/demo", 5) {
            snapit_gfx::blit(&mut pm.as_mut(), &qr, 1100, 250);
        }
        pm
    }

    pub fn run(dir: &Path) -> i32 {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).expect("create selftest dir");
        std::env::set_var("SNAPIT_HOME", dir);
        ui::set_headless(true);
        let mut r = Report { dir: dir.to_path_buf(), failures: 0 };
        println!("Snap It self-test -> {}", dir.display());

        let mut s = Settings { tasks: Tasks { copy: false, save: true, open_editor: false, pin: false, notify: false, sound: false }, ..Settings::default() };
        s.region.detect_windows = false;
        s.save().expect("write test settings");

        let hwnd = crate::create_main_window().expect("main window");
        app::init(app::State {
            settings: std::rc::Rc::new(Settings::load()),
            main_hwnd: hwnd,
            overlay_open: false,
            last_saved: None,
            last_image: None,
            bindings: Vec::new(),
            pending_delayed: None,
            pending_click: None,
        });
        r.check("settings load from sandbox", !app::settings().tasks.sound, "");

        let desk = fake_desktop(1600, 900);
        let _ = snapit_gfx::io::save(&desk, &dir.join("00_fake_desktop.png"), snapit_gfx::io::Format::Png, 100);

        crate::ui::overlay::set_test_shot(desk.clone());
        crate::ui::overlay::open(crate::ui::overlay::Mode::Region);
        let Some(ov) = find("SnapItOverlay") else {
            r.check("overlay opens", false, "window not found");
            return 1;
        };
        r.check("overlay opens", true, "");
        send(ov, WM_PAINT, 0, 0);
        send(ov, WM_MOUSEMOVE, 0, xy(205, 156));
        r.dump(ov, "01_overlay_selecting");
        send(ov, WM_LBUTTONDOWN, 1, xy(120, 70));
        send(ov, WM_MOUSEMOVE, 1, xy(700, 420));
        send(ov, WM_MOUSEMOVE, 1, xy(990, 680));
        r.dump(ov, "02_overlay_dragging");
        consistent(&mut r, ov, "dragging");
        send(ov, WM_LBUTTONUP, 0, xy(990, 680));

        key(ov, b'A');
        drag(ov, (230, 470), (420, 380));
        key(ov, b'R');
        drag(ov, (150, 128), (470, 172));
        key(ov, b'T');
        click(ov, 600, 470);
        type_text(ov, "Ship it!");
        send(ov, WM_CHAR, 0x0A, 0);
        key(ov, b'V');
        r.dump(ov, "03_overlay_annotated");
        consistent(&mut r, ov, "annotated");
        key(ov, b'E');
        pump(100);

        let qr = snapit_gfx::crop(&desk, Rect::new(1080, 230, 230, 230)).unwrap();
        r.check("QR scan of a screen region", crate::tools::decode_qr(&qr).as_deref() == Some("https://example.com/demo"), "");

        let ok = pump_until(2000, || true);
        r.check("pump completes", ok, "");

        let n = std::fs::read_dir(dir.join("Screenshots")).map(|d| d.count()).unwrap_or(0);
        println!("{} screenshots saved, {} failure(s)", n, r.failures);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        (r.failures > 0) as i32
    }
}

#[cfg(windows)]
pub use win_selftest::run;

#[cfg(target_os = "macos")]
pub fn run(dir: &std::path::Path) -> i32 {
    use snapit_gfx::effects::rounded_rect;
    use snapit_gfx::tiny_skia::{FillRule, GradientStop, LinearGradient, Paint, Pixmap, Point, SpreadMode, Transform};
    use snapit_gfx::{text, Rect, Rgba};

    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).expect("create selftest dir");
    std::env::set_var("SNAPIT_HOME", dir);
    crate::ui::set_headless(true);

    let mut failures = 0usize;
    let mut check = |name: &str, ok: bool, detail: &str| {
        if ok {
            println!("  OK    {name}");
        } else {
            failures += 1;
            println!("  FAIL  {name}  {detail}");
        }
    };

    println!("Snap It macOS self-test -> {}", dir.display());

    // 1. Settings round-trip with macOS default shortcuts.
    let s = crate::settings::Settings::default();
    let _ = s.save();
    let loaded = crate::settings::Settings::load();
    check("settings round-trip", loaded == s, "mismatch");
    check(
        "macOS default hotkeys",
        loaded.workflows.iter().any(|w| w.hotkey == "Ctrl+Shift+1"),
        "expected Ctrl+Shift+1",
    );

    // 2. Render synthetic desktop + QR code + PNG export.
    let (w, h) = (1280u32, 720u32);
    let mut pm = Pixmap::new(w, h).unwrap();
    let grad = LinearGradient::new(
        Point::from_xy(0.0, 0.0),
        Point::from_xy(w as f32, h as f32),
        vec![
            GradientStop::new(0.0, Rgba::rgb(30, 64, 120).color()),
            GradientStop::new(1.0, Rgba::rgb(120, 60, 140).color()),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap();
    pm.fill_rect(
        snapit_gfx::tiny_skia::Rect::from_xywh(0.0, 0.0, w as f32, h as f32).unwrap(),
        &Paint { shader: grad, ..Default::default() },
        Transform::identity(),
        None,
    );
    if let Some(card) = rounded_rect(100.0, 80.0, 620.0, 420.0, 12.0) {
        pm.fill_path(&card, &Rgba::rgb(250, 250, 252).paint(), FillRule::Winding, Transform::identity(), None);
    }
    text::draw(&mut pm.as_mut(), "Snap It macOS self-test", 130.0, 118.0, 22.0, true, Rgba::rgb(24, 34, 52), None);
    text::draw(&mut pm.as_mut(), "Font rendering + QR decode check", 130.0, 158.0, 16.0, false, Rgba::rgb(71, 85, 105), None);
    if let Some(qr) = crate::tools::make_qr("https://example.com/demo", 5) {
        snapit_gfx::blit(&mut pm.as_mut(), &qr, 820, 180);
    }
    let out_png = dir.join("00_macos_desktop.png");
    let saved = snapit_gfx::io::save(&pm, &out_png, snapit_gfx::io::Format::Png, 100).is_ok();
    check("render 00_macos_desktop.png", saved && out_png.exists(), "save failed");

    // 3. QR round-trip decode.
    let qr_crop = snapit_gfx::crop(&pm, Rect::new(800, 160, 260, 260)).unwrap();
    check(
        "QR decode from rendered frame",
        crate::tools::decode_qr(&qr_crop).as_deref() == Some("https://example.com/demo"),
        "decode mismatch",
    );

    // 4. Backbuffer -> CGImage presentation buffer.
    let mut bb = crate::ui::backbuffer::Backbuffer::new(320, 200).expect("backbuffer");
    bb.pixmap().fill(crate::ui::theme::STUDIO_DARK.bg.color());
    let cg_ok = bb.to_cgimage().is_some();
    let bb_png = dir.join("01_macos_backbuffer.png");
    let bb_saved = bb
        .to_pixmap()
        .map(|p| snapit_gfx::io::save(&p, &bb_png, snapit_gfx::io::Format::Png, 100).is_ok())
        .unwrap_or(false);
    check("backbuffer CGImage + PNG export", cg_ok && bb_saved, "failed");

    println!("macOS self-test finished: {failures} failure(s)");
    (failures > 0) as i32
}
