//! Recording control: a small REC pill (timer, Stop, Cancel) and a red frame drawn
//! *outside* the recorded area so it never appears in the video.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Mp4,
    Gif,
}

impl Kind {
    fn ext(self) -> &'static str {
        match self {
            Kind::Mp4 => "mp4",
            Kind::Gif => "gif",
        }
    }
    fn history_kind(self) -> &'static str {
        match self {
            Kind::Mp4 => "record_mp4",
            Kind::Gif => "record_gif",
        }
    }
}

pub struct Done {
    pub result: Result<snapit_record::Stats, String>,
    pub kind: Kind,
    pub cancelled: bool,
}

#[cfg(windows)]
mod win_impl {
    use std::cell::RefCell;

    use snapit_gfx::effects::rounded_rect;
    use snapit_gfx::tiny_skia::{FillRule, PathBuilder, Transform};
    use snapit_gfx::{text, Rect, Rgba};
    use snapit_record::{Output, Recorder};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        KillTimer, LoadCursorW, PostMessageW, SetCursor, SetTimer, HTCLIENT,
        IDC_HAND, WM_APP, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
        WM_SETCURSOR, WM_TIMER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    use super::{Done, Kind};
    use crate::app::{self, Click, Command};
    use crate::ui::{backbuffer, Backbuffer, Handler, Win};

    pub const WM_RECORD_DONE: u32 = WM_APP + 5;

    struct Active {
        recorder: Recorder,
        kind: Kind,
        windows: Vec<HWND>,
    }

    thread_local! {
        static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
    }

    pub fn is_recording() -> bool {
        ACTIVE.with(|a| a.borrow().is_some())
    }

    /// Hotkey / menu entry point: stops a running recording, or starts choosing a region.
    pub fn toggle(kind: Kind) {
        if is_recording() {
            stop(false);
        } else {
            crate::ui::overlay::open(crate::ui::overlay::Mode::Record(kind));
        }
    }

    fn notify(title: &str, body: &str) {
        app::post(Command::Notify { title: title.into(), body: body.into() });
    }

    pub fn start(kind: Kind, region: Rect) {
        if is_recording() {
            return;
        }
        let s = app::settings();
        let mons = snapit_capture::monitors();
        let (cx, cy) = region.center();
        let Some(mon) = snapit_capture::monitor_at(&mons, cx, cy).cloned() else { return };
        let Some(region) = region.intersect(mon.rect) else { return };

        let name = crate::naming::expand(
            &s.filename_pattern,
            &crate::naming::Vars { stamp: crate::naming::Stamp::now(), width: region.w as u32, height: region.h as u32, title: "Recording" },
        );
        let path = crate::naming::unique_path(&s.save_dir(), &name, kind.ext());
        let r = &s.recording;
        let out = match kind {
            Kind::Mp4 => Output::Mp4 { path, fps: r.mp4_fps, bitrate_kbps: r.mp4_bitrate_kbps },
            Kind::Gif => Output::Gif { path, fps: r.gif_fps, max_seconds: r.gif_max_seconds },
        };
        let recorder = match Recorder::start(mon.handle, mon.rect, region, r.cursor, out) {
            Ok(rec) => rec,
            Err(e) => return notify("Could not start recording", &e),
        };

        let scale = mon.scale();
        let mut windows = Vec::new();
        let t = (3.0 * scale).max(2.0) as i32;
        let o = region.inflate(t + 1);
        for edge in [
            Rect::new(o.x, o.y, o.w, t),
            Rect::new(o.x, o.bottom() - t, o.w, t),
            Rect::new(o.x, o.y, t, o.h),
            Rect::new(o.right() - t, o.y, t, o.h),
        ] {
            if let Ok(h) = crate::ui::create("SnapItRecFrame", WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_POPUP, "", edge, None, Box::new(Solid(Rgba::rgb(239, 68, 68)))) {
                crate::ui::show(h, false);
                windows.push(h);
            }
        }
        let (pw, ph) = ((230.0 * scale) as i32, (40.0 * scale) as i32);
        let gap = (10.0 * scale) as i32;
        let px = (region.x + region.w / 2 - pw / 2).clamp(mon.work.x + 4, mon.work.right() - pw - 4);
        let py = if o.bottom() + gap + ph <= mon.work.bottom() {
            o.bottom() + gap
        } else if o.y - gap - ph >= mon.work.y {
            o.y - gap - ph
        } else {
            region.bottom() - ph - gap
        };
        let pill = Pill { scale, kind, bb: None, hover: None };
        if let Ok(h) = crate::ui::create("SnapItRecPill", WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_POPUP, "Snap It recording", Rect::new(px, py, pw, ph), None, Box::new(pill)) {
            crate::ui::show(h, false);
            unsafe {
                SetTimer(Some(h), 1, 250, None);
            }
            windows.push(h);
        }
        ACTIVE.with(|a| *a.borrow_mut() = Some(Active { recorder, kind, windows }));
    }

    pub fn stop(cancel: bool) {
        let Some(active) = ACTIVE.with(|a| a.borrow_mut().take()) else { return };
        for h in &active.windows {
            unsafe {
                let _ = PostMessageW(Some(*h), windows::Win32::UI::WindowsAndMessaging::WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        let kind = active.kind;
        let handle = active.recorder.stop();
        let main = app::main_hwnd().0 as isize;
        std::thread::spawn(move || {
            let result = handle.join().unwrap_or_else(|_| Err("recording thread crashed".into()));
            if cancel {
                if let Ok(st) = &result {
                    let _ = std::fs::remove_file(&st.path);
                }
            }
            let raw = Box::into_raw(Box::new(Done { result, kind, cancelled: cancel }));
            unsafe {
                if PostMessageW(Some(HWND(main as *mut _)), WM_RECORD_DONE, WPARAM(0), LPARAM(raw as isize)).is_err() {
                    drop(Box::from_raw(raw));
                }
            }
        });
    }

    pub fn on_done(d: Done) {
        if d.cancelled {
            return notify("Recording discarded", "Nothing was saved.");
        }
        match d.result {
            Ok(st) => {
                let e = crate::history::Entry::new(st.path.clone(), st.width, st.height, d.kind.history_kind());
                let _ = crate::history::append(&crate::paths::history_file(), &e);
                let size = std::fs::metadata(&st.path).map(|m| m.len()).unwrap_or(0);
                app::with(|s| s.pending_click = Some(Click::ShowFile(st.path.clone())));
                let name = st.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                notify(
                    &format!("Recording saved ({:.1} s)", st.seconds),
                    &format!("{name}\n{:.1} MB · click to show in folder", size as f64 / 1_048_576.0),
                );
            }
            Err(e) => notify("Recording failed", &e),
        }
    }

    struct Solid(Rgba);

    impl Handler for Solid {
        fn message(&mut self, w: &mut Win, msg: u32, _wp: WPARAM, _lp: LPARAM) -> Option<LRESULT> {
            match msg {
                WM_ERASEBKGND => Some(LRESULT(1)),
                WM_PAINT => {
                    let mut rc = Default::default();
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(w.hwnd, &mut rc);
                    }
                    let mut bb = Backbuffer::new(rc.right.max(1) as u32, rc.bottom.max(1) as u32);
                    if let Some(b) = bb.as_mut() {
                        b.pixmap().fill(self.0.color());
                    }
                    backbuffer::paint(w.hwnd, bb.as_ref());
                    Some(LRESULT(0))
                }
                _ => None,
            }
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum PillBtn {
        Stop,
        Cancel,
    }

    struct Pill {
        scale: f32,
        kind: Kind,
        bb: Option<Backbuffer>,
        hover: Option<PillBtn>,
    }

    impl Pill {
        fn buttons(&self, w: i32, h: i32) -> [(PillBtn, Rect); 2] {
            let b = h - (10.0 * self.scale) as i32;
            let y = (h - b) / 2;
            [(PillBtn::Stop, Rect::new(w - 2 * b - (14.0 * self.scale) as i32, y, b, b)), (PillBtn::Cancel, Rect::new(w - b - (8.0 * self.scale) as i32, y, b, b))]
        }
    }

    impl Handler for Pill {
        fn snapshot(&self) -> Option<snapit_gfx::tiny_skia::Pixmap> {
            self.bb.as_ref()?.to_pixmap()
        }

        fn message(&mut self, w: &mut Win, msg: u32, _wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
            let mut rc = Default::default();
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(w.hwnd, &mut rc);
            }
            let (cw, ch) = (rc.right, rc.bottom);
            match msg {
                WM_TIMER => {
                    if ACTIVE.with(|a| a.borrow().as_ref().is_some_and(|a| a.recorder.is_finished())) {
                        unsafe {
                            let _ = KillTimer(Some(w.hwnd), 1);
                        }
                        app::post(Command::StopRecording(false));
                    }
                    w.invalidate();
                    Some(LRESULT(0))
                }
                WM_ERASEBKGND => Some(LRESULT(1)),
                WM_PAINT => {
                    Backbuffer::ensure(&mut self.bb, cw.max(1) as u32, ch.max(1) as u32);
                    let s = self.scale;
                    let (secs, frames) = ACTIVE.with(|a| a.borrow().as_ref().map(|a| (a.recorder.elapsed().as_secs(), a.recorder.frames())).unwrap_or((0, 0)));
                    let buttons = self.buttons(cw, ch);
                    if let Some(bb) = self.bb.as_mut() {
                        let mut pm = bb.pixmap();
                        let id = Transform::identity();
                        let t = crate::ui::theme::current();
                        pm.fill(t.panel.color());
                        if let Some(border) = rounded_rect(0.5, 0.5, cw as f32 - 1.0, ch as f32 - 1.0, 8.0 * s) {
                            pm.stroke_path(
                                &border,
                                &t.border.paint(),
                                &snapit_gfx::tiny_skia::Stroke { width: 1.2, ..Default::default() },
                                id,
                                None,
                            );
                        }
                        let blink = secs % 2 == 0 || frames == 0;
                        if blink {
                            if let Some(halo) = PathBuilder::from_circle(18.0 * s, ch as f32 / 2.0, 9.0 * s) {
                                pm.fill_path(&halo, &t.danger.with_alpha(55).paint(), FillRule::Winding, id, None);
                            }
                        }
                        if let Some(dot) = PathBuilder::from_circle(18.0 * s, ch as f32 / 2.0, 5.5 * s) {
                            pm.fill_path(&dot, &t.danger.with_alpha(if blink { 255 } else { 110 }).paint(), FillRule::Winding, id, None);
                        }
                        let label = format!("{}  {:02}:{:02}", if self.kind == Kind::Gif { "GIF" } else { "REC" }, secs / 60, secs % 60);
                        let ts = 13.5 * s;
                        let l = text::layout(&label, ts, true);
                        text::draw(&mut pm, &label, 33.0 * s, (ch as f32 - l.height) / 2.0, ts, true, t.text, None);
                        for (b, r) in buttons {
                            let bg = if self.hover == Some(b) { t.hover } else { t.raised };
                            if let Some(p) = rounded_rect(r.x as f32, r.y as f32, r.w as f32, r.h as f32, 7.0 * s) {
                                pm.fill_path(&p, &bg.paint(), FillRule::Winding, id, None);
                                pm.stroke_path(
                                    &p,
                                    &t.border_subtle.paint(),
                                    &snapit_gfx::tiny_skia::Stroke { width: 1.0, ..Default::default() },
                                    id,
                                    None,
                                );
                            }
                            let inset = r.w as f32 * 0.3;
                            match b {
                                PillBtn::Stop => {
                                    if let Some(sq) = rounded_rect(r.x as f32 + inset, r.y as f32 + inset, r.w as f32 - inset * 2.0, r.h as f32 - inset * 2.0, 2.5) {
                                        pm.fill_path(&sq, &t.danger.paint(), FillRule::Winding, id, None);
                                    }
                                }
                                PillBtn::Cancel => crate::ui::icons::draw(&mut pm, crate::ui::icons::Icon::Close, r.x as f32 + r.w as f32 * 0.15, r.y as f32 + r.h as f32 * 0.15, r.w as f32 * 0.7, t.text),
                            }
                        }
                    }
                    backbuffer::paint(w.hwnd, self.bb.as_ref());
                    Some(LRESULT(0))
                }
                WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
                    unsafe {
                        if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                            SetCursor(Some(c));
                        }
                    }
                    Some(LRESULT(1))
                }
                WM_MOUSEMOVE => {
                    let (x, y) = crate::ui::lparam_xy(lp);
                    let h = self.buttons(cw, ch).iter().find(|(_, r)| r.contains(x, y)).map(|(b, _)| *b);
                    if h != self.hover {
                        self.hover = h;
                        w.invalidate();
                    }
                    Some(LRESULT(0))
                }
                WM_LBUTTONUP => {
                    let (x, y) = crate::ui::lparam_xy(lp);
                    if let Some((b, _)) = self.buttons(cw, ch).iter().find(|(_, r)| r.contains(x, y)) {
                        app::post(Command::StopRecording(*b == PillBtn::Cancel));
                    }
                    Some(LRESULT(0))
                }
                _ => None,
            }
        }
    }
}

#[cfg(windows)]
pub use win_impl::*;

#[cfg(target_os = "macos")]
mod mac_impl {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use snapit_gfx::effects::rounded_rect;
    use snapit_gfx::tiny_skia::{FillRule, PathBuilder, Stroke, Transform};
    use snapit_gfx::{text, Rect, Rgba};
    use snapit_record::{Output, Recorder};

    use super::{Done, Kind};
    use crate::app::{self, Click, Command};
    use crate::ui::backbuffer::Backbuffer;
    use crate::ui::event::{CursorKind, MouseButton, UiEvent, WindowStyle};
    use crate::ui::platform::mac::{self, MacHandler, Win, WinHandle};

    const AMBER: Rgba = Rgba::rgb(245, 158, 11);

    enum StartState {
        Starting { cancelled: Arc<AtomicBool>, ticks: u32 },
        Running(Recorder),
    }

    struct Active {
        state: StartState,
        kind: Kind,
        windows: Vec<WinHandle>,
    }

    thread_local! {
        static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
    }

    pub fn is_recording() -> bool {
        ACTIVE.with(|a| a.borrow().is_some())
    }

    pub fn toggle(kind: Kind) {
        if is_recording() {
            stop(false);
        } else {
            crate::ui::overlay::open(crate::ui::overlay::Mode::Record(kind));
        }
    }

    fn notify(title: &str, body: &str) {
        app::post(Command::Notify { title: title.into(), body: body.into() });
    }

    pub fn start(kind: Kind, region: Rect) {
        if is_recording() {
            return;
        }
        let s = app::settings();
        let mons = snapit_capture::monitors();
        let (cx, cy) = region.center();
        let Some(mon) = snapit_capture::monitor_at(&mons, cx, cy).cloned() else { return };
        let Some(region) = region.intersect(mon.rect) else { return };

        let name = crate::naming::expand(
            &s.filename_pattern,
            &crate::naming::Vars { stamp: crate::naming::Stamp::now(), width: region.w as u32, height: region.h as u32, title: "Recording" },
        );
        let path = crate::naming::unique_path(&s.save_dir(), &name, kind.ext());
        let out_path = path.clone();
        let r = &s.recording;
        let cursor = r.cursor;
        let out = match kind {
            Kind::Mp4 => Output::Mp4 { path, fps: r.mp4_fps, bitrate_kbps: r.mp4_bitrate_kbps },
            Kind::Gif => Output::Gif { path, fps: r.gif_fps, max_seconds: r.gif_max_seconds },
        };
        let mon_handle = mon.handle;
        let mon_rect = mon.rect;

        let scale = mon.scale();
        let mut windows = Vec::new();

        // Click-through red border frame drawn outside the captured region.
        let t = (3.0 * scale).max(2.0) as i32;
        let o = region.inflate(t + 1);
        let border_style = WindowStyle {
            class: "SnapItRecFrame",
            title: String::new(),
            rect: o,
            borderless: true,
            overlay: true,
            no_activate: true,
            click_through: true,
            transparent: true,
            resizable: false,
            minimizable: false,
            ..Default::default()
        };
        if let Ok(h) = mac::create_window(border_style, Box::new(BorderOverlay { thickness: t as f32, bb: None })) {
            mac::show(h, false);
            windows.push(h);
        }

        // Floating REC pill below the region (or above/inside if near screen edge).
        let (pw, ph) = ((230.0 * scale) as i32, (40.0 * scale) as i32);
        let gap = (10.0 * scale) as i32;
        let px = (region.x + region.w / 2 - pw / 2).clamp(mon.work.x + 4, mon.work.right() - pw - 4);
        let py = if o.bottom() + gap + ph <= mon.work.bottom() {
            o.bottom() + gap
        } else if o.y - gap - ph >= mon.work.y {
            o.y - gap - ph
        } else {
            region.bottom() - ph - gap
        };
        let pill_style = WindowStyle {
            class: "SnapItRecPill",
            title: "Snap It recording".into(),
            rect: Rect::new(px, py, pw, ph),
            borderless: true,
            overlay: true,
            floating: true,
            topmost: true,
            no_activate: true,
            resizable: false,
            minimizable: false,
            ..Default::default()
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Ok(h) = mac::create_window(pill_style, Box::new(Pill { scale, kind, bb: None, hover: None })) {
            mac::set_timer(h, 1, 250);
            mac::show(h, false);
            windows.push(h);
        }
        ACTIVE.with(|a| *a.borrow_mut() = Some(Active { state: StartState::Starting { cancelled: cancelled.clone(), ticks: 0 }, kind, windows }));

        let worker_cancelled = cancelled.clone();
        let spawn = std::thread::Builder::new().name("snapit-record-start".into()).spawn(move || {
            let result = Recorder::start(mon_handle, mon_rect, region, cursor, out);
            if worker_cancelled.load(Ordering::SeqCst) {
                if let Ok(rec) = result {
                    let _ = rec.stop().join();
                }
                let _ = std::fs::remove_file(&out_path);
                return;
            }
            let cancelled_for_main = worker_cancelled.clone();
            mac::dispatch_to_main(move || {
                let is_current = ACTIVE.with(|a| {
                    let borrow = a.borrow();
                    matches!(
                        borrow.as_ref().map(|a| &a.state),
                        Some(StartState::Starting { cancelled: c, .. }) if Arc::ptr_eq(c, &cancelled_for_main)
                    )
                });
                if !is_current || cancelled_for_main.load(Ordering::SeqCst) {
                    if let Ok(rec) = result {
                        std::thread::spawn(move || {
                            let _ = rec.stop().join();
                            let _ = std::fs::remove_file(&out_path);
                        });
                    } else {
                        let _ = std::fs::remove_file(&out_path);
                    }
                    return;
                }
                match result {
                    Ok(recorder) => {
                        ACTIVE.with(|a| {
                            if let Some(active) = a.borrow_mut().as_mut() {
                                active.state = StartState::Running(recorder);
                                for h in &active.windows {
                                    mac::invalidate(*h);
                                }
                            }
                        });
                    }
                    Err(e) => {
                        if let Some(active) = ACTIVE.with(|a| a.borrow_mut().take()) {
                            for h in &active.windows {
                                mac::kill_timer(*h, 1);
                                mac::close(*h);
                            }
                        }
                        let _ = std::fs::remove_file(&out_path);
                        notify("Could not start recording", &e);
                    }
                }
            });
        });
        if let Err(e) = spawn {
            if let Some(active) = ACTIVE.with(|a| a.borrow_mut().take()) {
                for h in &active.windows {
                    mac::kill_timer(*h, 1);
                    mac::close(*h);
                }
            }
            notify("Could not start recording", &e.to_string());
        }
    }

    pub fn stop(cancel: bool) {
        let Some(active) = ACTIVE.with(|a| a.borrow_mut().take()) else { return };
        for h in &active.windows {
            mac::kill_timer(*h, 1);
            mac::close(*h);
        }
        let recorder = match active.state {
            StartState::Starting { cancelled, .. } => {
                cancelled.store(true, Ordering::SeqCst);
                if cancel {
                    notify("Recording discarded", "Nothing was saved.");
                }
                return;
            }
            StartState::Running(rec) => rec,
        };
        let kind = active.kind;
        let handle = recorder.stop();
        std::thread::spawn(move || {
            let result = handle.join().unwrap_or_else(|_| Err("recording thread crashed".into()));
            if cancel {
                if let Ok(st) = &result {
                    let _ = std::fs::remove_file(&st.path);
                }
            }
            let done = Done { result, kind, cancelled: cancel };
            mac::dispatch_to_main(move || {
                on_done(done);
            });
        });
    }

    pub fn on_done(d: Done) {
        if d.cancelled {
            return notify("Recording discarded", "Nothing was saved.");
        }
        match d.result {
            Ok(st) => {
                let e = crate::history::Entry::new(st.path.clone(), st.width, st.height, d.kind.history_kind());
                let _ = crate::history::append(&crate::paths::history_file(), &e);
                let size = std::fs::metadata(&st.path).map(|m| m.len()).unwrap_or(0);
                app::with(|s| s.pending_click = Some(Click::ShowFile(st.path.clone())));
                let name = st.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                notify(
                    &format!("Recording saved ({:.1} s)", st.seconds),
                    &format!("{name}\n{:.1} MB · click to show in Finder", size as f64 / 1_048_576.0),
                );
            }
            Err(e) => notify("Recording failed", &e),
        }
    }

    struct BorderOverlay {
        thickness: f32,
        bb: Option<Backbuffer>,
    }

    impl MacHandler for BorderOverlay {
        fn event(&mut self, w: &mut Win, ev: UiEvent) {
            if matches!(ev, UiEvent::Create | UiEvent::Show | UiEvent::Paint | UiEvent::Resize { .. }) {
                let (cw, ch) = w.client_size();
                Backbuffer::ensure(&mut self.bb, cw.max(1) as u32, ch.max(1) as u32);
                if let Some(bb) = self.bb.as_mut() {
                    let mut pm = bb.pixmap();
                    pm.fill(snapit_gfx::tiny_skia::Color::TRANSPARENT);
                    let t = self.thickness;
                    let half = t / 2.0;
                    if let Some(rect) = snapit_gfx::tiny_skia::Rect::from_xywh(half, half, (cw as f32 - t).max(1.0), (ch as f32 - t).max(1.0)) {
                        let path = snapit_gfx::tiny_skia::PathBuilder::from_rect(rect);
                        pm.stroke_path(
                            &path,
                            &Rgba::rgb(239, 68, 68).paint(),
                            &Stroke { width: t, ..Default::default() },
                            Transform::identity(),
                            None,
                        );
                    }
                    w.present(bb);
                }
            }
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum PillBtn {
        Stop,
        Cancel,
    }

    struct Pill {
        scale: f32,
        kind: Kind,
        bb: Option<Backbuffer>,
        hover: Option<PillBtn>,
    }

    impl Pill {
        fn buttons(&self, w: i32, h: i32) -> [(PillBtn, Rect); 2] {
            let b = h - (10.0 * self.scale) as i32;
            let y = (h - b) / 2;
            [(PillBtn::Stop, Rect::new(w - 2 * b - (14.0 * self.scale) as i32, y, b, b)), (PillBtn::Cancel, Rect::new(w - b - (8.0 * self.scale) as i32, y, b, b))]
        }

        fn render(&mut self, w: &Win) {
            let (cw, ch) = w.client_size();
            Backbuffer::ensure(&mut self.bb, cw.max(1) as u32, ch.max(1) as u32);
            let s = self.scale;
            enum PillView {
                Starting(u32),
                Running(u64, u32),
            }
            let view = ACTIVE.with(|a| {
                a.borrow().as_ref().map(|a| match &a.state {
                    StartState::Starting { ticks, .. } => PillView::Starting(*ticks),
                    StartState::Running(rec) => PillView::Running(rec.elapsed().as_secs(), rec.frames()),
                })
            }).unwrap_or(PillView::Running(0, 0));
            let is_starting = matches!(view, PillView::Starting(_));
            let buttons = self.buttons(cw, ch);
            if let Some(bb) = self.bb.as_mut() {
                let mut pm = bb.pixmap();
                let id = Transform::identity();
                let t = crate::ui::theme::current();
                pm.fill(t.panel.color());
                if let Some(border) = rounded_rect(0.5, 0.5, cw as f32 - 1.0, ch as f32 - 1.0, 8.0 * s) {
                    pm.stroke_path(&border, &t.border.paint(), &Stroke { width: 1.2, ..Default::default() }, id, None);
                }
                let label = match view {
                    PillView::Starting(ticks) => {
                        let pulse = (ticks / 2) % 2 == 0;
                        if pulse {
                            if let Some(halo) = PathBuilder::from_circle(18.0 * s, ch as f32 / 2.0, 9.0 * s) {
                                pm.fill_path(&halo, &AMBER.with_alpha(65).paint(), FillRule::Winding, id, None);
                            }
                        }
                        if let Some(dot) = PathBuilder::from_circle(18.0 * s, ch as f32 / 2.0, 5.5 * s) {
                            pm.fill_path(&dot, &AMBER.with_alpha(if pulse { 255 } else { 125 }).paint(), FillRule::Winding, id, None);
                        }
                        "Starting…".to_string()
                    }
                    PillView::Running(secs, frames) => {
                        let blink = secs % 2 == 0 || frames == 0;
                        if blink {
                            if let Some(halo) = PathBuilder::from_circle(18.0 * s, ch as f32 / 2.0, 9.0 * s) {
                                pm.fill_path(&halo, &t.danger.with_alpha(55).paint(), FillRule::Winding, id, None);
                            }
                        }
                        if let Some(dot) = PathBuilder::from_circle(18.0 * s, ch as f32 / 2.0, 5.5 * s) {
                            pm.fill_path(&dot, &t.danger.with_alpha(if blink { 255 } else { 110 }).paint(), FillRule::Winding, id, None);
                        }
                        format!("{}  {:02}:{:02}", if self.kind == Kind::Gif { "GIF" } else { "REC" }, secs / 60, secs % 60)
                    }
                };
                let ts = 13.5 * s;
                let l = text::layout(&label, ts, true);
                text::draw(&mut pm, &label, 33.0 * s, (ch as f32 - l.height) / 2.0, ts, true, t.text, None);
                for (b, r) in buttons {
                    let bg = if self.hover == Some(b) { t.hover } else { t.raised };
                    if let Some(p) = rounded_rect(r.x as f32, r.y as f32, r.w as f32, r.h as f32, 7.0 * s) {
                        pm.fill_path(&p, &bg.paint(), FillRule::Winding, id, None);
                        pm.stroke_path(&p, &t.border_subtle.paint(), &Stroke { width: 1.0, ..Default::default() }, id, None);
                    }
                    let inset = r.w as f32 * 0.3;
                    match b {
                        PillBtn::Stop => {
                            let color = if is_starting { t.danger.with_alpha(110) } else { t.danger };
                            if let Some(sq) = rounded_rect(r.x as f32 + inset, r.y as f32 + inset, r.w as f32 - inset * 2.0, r.h as f32 - inset * 2.0, 2.5) {
                                pm.fill_path(&sq, &color.paint(), FillRule::Winding, id, None);
                            }
                        }
                        PillBtn::Cancel => crate::ui::icons::draw(&mut pm, crate::ui::icons::Icon::Close, r.x as f32 + r.w as f32 * 0.15, r.y as f32 + r.h as f32 * 0.15, r.w as f32 * 0.7, t.text),
                    }
                }
                w.present(bb);
            }
        }
    }

    impl MacHandler for Pill {
        fn snapshot(&self) -> Option<snapit_gfx::tiny_skia::Pixmap> {
            self.bb.as_ref()?.to_pixmap()
        }

        fn event(&mut self, w: &mut Win, ev: UiEvent) {
            let (cw, ch) = w.client_size();
            match ev {
                UiEvent::Timer { id: 1 } => {
                    let finished = ACTIVE.with(|a| {
                        let mut borrow = a.borrow_mut();
                        if let Some(active) = borrow.as_mut() {
                            match &mut active.state {
                                StartState::Starting { ticks, .. } => {
                                    *ticks = ticks.wrapping_add(1);
                                    false
                                }
                                StartState::Running(rec) => rec.is_finished(),
                            }
                        } else {
                            false
                        }
                    });
                    if finished {
                        w.kill_timer(1);
                        app::post(Command::StopRecording(false));
                    }
                    self.render(w);
                }
                UiEvent::Create | UiEvent::Show | UiEvent::Paint | UiEvent::Resize { .. } | UiEvent::ThemeChanged => {
                    self.render(w);
                }
                UiEvent::MouseMove { x, y, .. } => {
                    let h = self.buttons(cw, ch).iter().find(|(_, r)| r.contains(x, y)).map(|(b, _)| *b);
                    w.set_cursor(if h.is_some() { CursorKind::Hand } else { CursorKind::Arrow });
                    if h != self.hover {
                        self.hover = h;
                        self.render(w);
                    }
                }
                UiEvent::MouseUp { button: MouseButton::Left, x, y, .. } => {
                    if let Some((b, _)) = self.buttons(cw, ch).iter().find(|(_, r)| r.contains(x, y)) {
                        app::post(Command::StopRecording(*b == PillBtn::Cancel));
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac_impl::*;
