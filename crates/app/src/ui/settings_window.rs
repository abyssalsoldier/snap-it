//! The Modern Studio Settings window: custom-drawn sidebar navigation, rounded cards,
//! toggle switches, segmented selectors, text inputs, and keycap hotkey recorders.

use std::cell::Cell;
use std::path::PathBuf;

use snapit_gfx::effects::rounded_rect;
use snapit_gfx::tiny_skia::{FillRule, Pixmap, PixmapMut, Stroke, Transform};
use snapit_gfx::{text, Rect};
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
#[cfg(windows)]
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
#[cfg(windows)]
use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
#[cfg(windows)]
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, IsIconic, LoadCursorW, SetCursor, SetForegroundWindow, ShowWindow, HTCLIENT,
    IDC_ARROW, IDC_HAND, IDC_IBEAM, SW_RESTORE, SW_SHOW, WM_CHAR, WM_COMMAND, WM_DESTROY,
    WM_ERASEBKGND, WM_IME_COMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_SETFOCUS,
    WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_PAINT, WM_SETCURSOR, WM_SIZE, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WS_CAPTION, WS_MINIMIZEBOX, WS_SYSMENU, WINDOW_EX_STYLE,
};

use super::a11y::{Access, Node, Role};
#[cfg(windows)]
use super::a11y::Action as AxAction;
use super::chrome::Chrome;
use super::icons::{self, Icon};
#[cfg(windows)]
use super::text_input::place_ime;
use super::theme::{self, Theme as UiTheme};
use super::widgets::{self, BtnStyle, TextInput};
use super::a11y::vk::*;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
#[cfg(windows)]
use super::{backbuffer, Handler};
use super::backbuffer::Backbuffer;
use super::Win;
#[cfg(target_os = "macos")]
use super::event::{CursorKind, Key, MouseButton, UiEvent, WindowStyle};
#[cfg(target_os = "macos")]
use super::platform::mac::{self, MacHandler, WinHandle};
#[cfg(windows)]
type Owner = HWND;
#[cfg(not(windows))]
type Owner = isize;
use crate::actions::Action;
use crate::app::{self, Command};
use crate::i18n::{self, Language};
use crate::settings::{Settings, Theme as PrefTheme, ThemePreset, Workflow};
use snapit_gfx::io::Format;

thread_local! {
    static OPEN: Cell<isize> = const { Cell::new(0) };
}

/// Preserved for `--selftest` round-trip verification (`WM_COMMAND` with `ID_SAVE`).
pub const ID_SAVE: u16 = 101;

const TABS: [(&str, Icon); 6] = [
    ("General", Icon::Settings),
    ("Capture", Icon::Camera),
    ("After capture", Icon::Bolt),
    ("Hotkeys", Icon::Keyboard),
    ("Recording", Icon::Video),
    ("System", Icon::Plug),
];

/// Actions that can have a hotkey, in display order.
const HOTKEY_ACTIONS: [Action; 17] = [
    Action::CaptureRegion,
    Action::CaptureWindow,
    Action::CaptureActiveWindow,
    Action::CaptureMonitor,
    Action::CaptureFullscreen,
    Action::CaptureLastRegion,
    Action::CaptureCustomRegion,
    Action::CaptureScrolling,
    Action::RecordMp4,
    Action::RecordGif,
    Action::Ocr,
    Action::ScanQr,
    Action::ColorPicker,
    Action::Ruler,
    Action::OpenEditor,
    Action::OpenHistory,
    Action::OpenSettings,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    SaveDir,
    Pattern,
    JpegQ,
    History,
    Delay,
    Dim,
    Mp4Fps,
    Mp4Kbps,
    GifFps,
    GifMax,
    Repo,
    Hotkey(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Nav(usize),
    Toggle(u16),
    Seg(u16, usize),
    Preset(ThemePreset),
    Text(Field),
    Hotkey(usize),
    Btn(u16),
}

/// Text fields in key order (see [`key`]).
const FIELDS: [Field; 11] = [
    Field::SaveDir,
    Field::Pattern,
    Field::JpegQ,
    Field::History,
    Field::Delay,
    Field::Dim,
    Field::Mp4Fps,
    Field::Mp4Kbps,
    Field::GifFps,
    Field::GifMax,
    Field::Repo,
];

/// Stable accessibility / keyboard-focus key of a control.
fn key(h: Hit) -> u32 {
    match h {
        Hit::Nav(i) => 0x100 + i as u32,
        Hit::Toggle(id) => 0x200 + id as u32,
        Hit::Seg(g, i) => 0x300 + g as u32 * 16 + i as u32,
        Hit::Text(f) => 0x400 + FIELDS.iter().position(|x| *x == f).unwrap_or(0) as u32,
        Hit::Hotkey(i) => 0x500 + i as u32,
        Hit::Btn(id) => 0x600 + id as u32,
        Hit::Preset(p) => 0x700 + theme::PRESETS.iter().position(|x| x.id == p).unwrap_or(0) as u32,
    }
}

fn decode(k: u32) -> Option<Hit> {
    let v = (k & 0xFF) as usize;
    Some(match k >> 8 {
        1 => Hit::Nav(v),
        2 => Hit::Toggle(v as u16),
        3 => Hit::Seg((v / 16) as u16, v % 16),
        4 => Hit::Text(*FIELDS.get(v)?),
        5 => Hit::Hotkey(v),
        6 => Hit::Btn(v as u16),
        7 => Hit::Preset(theme::PRESETS.get(v)?.id),
        _ => return None,
    })
}

const SEG_COUNT: usize = 3;
const THEME_OPTS: [&str; SEG_COUNT] = ["Follow Windows", "Light", "Dark"];
const LANG_OPTS: [&str; SEG_COUNT] = ["System", "English", "Español"];
const FORMAT_OPTS: [&str; SEG_COUNT] = ["PNG", "JPEG", "WebP (lossless)"];
const PATTERN_HELP: &str = "%y %mo %d %h %mi %s %ms  date/time · %width %height · %title · %rnd";

// Logical IDs for toggles, segmented controls, and action buttons.
const BTN_SAVE: u16 = 1;
const BTN_CANCEL: u16 = 2;
const BTN_BROWSE: u16 = 3;
const BTN_WELCOME: u16 = 4;
const BTN_CHECK_NOW: u16 = 6;
const BTN_OPEN_CONFIG: u16 = 7;
const BTN_REPORT_BUG: u16 = 8;

const SEG_FORMAT: u16 = 10;
const SEG_THEME: u16 = 11;
const SEG_LANGUAGE: u16 = 12;

const TOG_CURSOR: u16 = 20;
const TOG_QUICK: u16 = 21;
const TOG_DETECT_WIN: u16 = 22;
const TOG_DETECT_CTL: u16 = 23;
const TOG_UIA: u16 = 24;
const TOG_MAGNIFIER: u16 = 25;
const TOG_CROSSHAIR: u16 = 26;
const TOG_SCROLLING: u16 = 27;
const TOG_DEV: u16 = 28;
const TOG_T_COPY: u16 = 30;
const TOG_T_SAVE: u16 = 31;
const TOG_T_EDITOR: u16 = 32;
const TOG_T_PIN: u16 = 33;
const TOG_T_NOTIFY: u16 = 34;
const TOG_T_SOUND: u16 = 35;
const TOG_REC_CURSOR: u16 = 40;
const TOG_STARTUP: u16 = 50;
const TOG_CTXMENU: u16 = 51;
const TOG_UPDATE: u16 = 52;
const TOG_TRAY_CLICK: u16 = 53;

struct SettingsWin {
    /// Original settings snapshot (kept for preserving hand-edited workflows).
    orig: Settings,
    theme: UiTheme,
    scale: f32,
    chrome: Chrome,
    bb: Option<Backbuffer>,
    client: (i32, i32),
    tab: usize,
    scroll: f32,
    content_h: f32,
    focused: Option<Field>,
    hover: Option<Hit>,
    hits: Vec<(Rect, Hit)>,
    /// Keyboard focus, Tab order and the UI Automation tree.
    ax: Access,

    // Editable state mirrors every Settings field cleanly.
    save_dir: TextInput,
    pattern: TextInput,
    format: usize,
    jpeg_q: TextInput,
    theme_pref: usize,
    theme_preset: ThemePreset,
    language_pref: usize,
    history_limit: TextInput,

    capture_cursor: bool,
    delay: TextInput,
    quick_annotate: bool,
    detect_windows: bool,
    detect_controls: bool,
    uia_controls: bool,
    magnifier: bool,
    crosshair: bool,
    dim: TextInput,
    scrolling_capture: bool,
    developer_mode: bool,

    t_copy: bool,
    t_save: bool,
    t_editor: bool,
    t_pin: bool,
    t_notify: bool,
    t_sound: bool,

    hotkeys: Vec<String>,

    mp4_fps: TextInput,
    mp4_kbps: TextInput,
    gif_fps: TextInput,
    gif_max: TextInput,
    rec_cursor: bool,

    start_with_windows: bool,
    tray_single_click: bool,
    context_menu: bool,
    update_check: bool,
    repo: TextInput,
}

pub fn open() {
    #[cfg(windows)]
    {
        let existing = OPEN.with(|o| o.get());
        if existing != 0 {
            unsafe {
                let h = HWND(existing as *mut _);
                let minimised = IsIconic(h).as_bool();
                let _ = ShowWindow(h, if minimised { SW_RESTORE } else { SW_SHOW });
                let _ = SetForegroundWindow(h);
            }
            return;
        }
    }
    #[cfg(target_os = "macos")]
    {
        let existing = OPEN.with(|o| o.get());
        if existing != 0 {
            mac::show(WinHandle(existing), true);
            return;
        }
    }
    let s = (*app::settings()).clone();
    let dir = s.save_dir.clone().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let format = match s.format {
        Format::Png => 0,
        Format::Jpg => 1,
        Format::Webp => 2,
    };
    let theme_pref = match s.theme {
        PrefTheme::System => 0,
        PrefTheme::Light => 1,
        PrefTheme::Dark => 2,
    };
    let language_pref = match s.language {
        Language::System => 0,
        Language::En => 1,
        Language::Es => 2,
    };
    let hotkeys = HOTKEY_ACTIONS.iter().map(|a| s.hotkey_for(*a).unwrap_or_default()).collect();

    let mons = snapit_capture::monitors();
    let m = mons.iter().find(|m| m.primary).or(mons.first());
    let (work, sc) = m.map(|m| (m.work, m.scale())).unwrap_or((Rect::new(0, 0, 1280, 800), 1.0));
    let (w, h) = ((820.0 * sc) as i32, (640.0 * sc) as i32);
    let r = Rect::new(work.x + (work.w - w) / 2, work.y + (work.h - h) / 2, w, h.min(work.h));

    let sw = SettingsWin {
        save_dir: TextInput::new(dir, i18n::t(if cfg!(target_os = "macos") { "Default (Pictures/Snap It)" } else { "Default (Pictures\\Snap It)" }), false, false),
        pattern: TextInput::new(s.filename_pattern.clone(), "%y-%mo-%d_%h-%mi-%s", false, false),
        format,
        jpeg_q: TextInput::new(s.jpeg_quality.to_string(), "90", true, false),
        theme_pref,
        theme_preset: s.theme_preset,
        language_pref,
        history_limit: TextInput::new(s.history_limit.to_string(), "500", true, false),
        capture_cursor: s.capture_cursor,
        delay: TextInput::new(s.capture_delay_ms.to_string(), "0", true, false),
        quick_annotate: s.region.quick_annotate,
        detect_windows: s.region.detect_windows,
        detect_controls: s.region.detect_controls,
        uia_controls: s.region.uia_controls,
        magnifier: s.region.magnifier,
        crosshair: s.region.crosshair,
        dim: TextInput::new(s.region.dim_opacity.to_string(), "110", true, false),
        scrolling_capture: s.scrolling_capture,
        developer_mode: s.developer_mode,
        t_copy: s.tasks.copy,
        t_save: s.tasks.save,
        t_editor: s.tasks.open_editor,
        t_pin: s.tasks.pin,
        t_notify: s.tasks.notify,
        t_sound: s.tasks.sound,
        hotkeys,
        mp4_fps: TextInput::new(s.recording.mp4_fps.to_string(), "30", true, false),
        mp4_kbps: TextInput::new(s.recording.mp4_bitrate_kbps.to_string(), "8000", true, false),
        gif_fps: TextInput::new(s.recording.gif_fps.to_string(), "15", true, false),
        gif_max: TextInput::new(s.recording.gif_max_seconds.to_string(), "60", true, false),
        rec_cursor: s.recording.cursor,
        // The real state: the installer or Task Manager may have changed it.
        start_with_windows: crate::integration::start_with_windows_enabled(),
        tray_single_click: s.integration.tray_single_click,
        context_menu: s.integration.context_menu,
        update_check: s.integration.update_check,
        repo: TextInput::new(s.integration.update_repo.clone(), "owner/repo", false, false),
        orig: s,
        theme: theme::current(),
        scale: sc,
        chrome: Chrome::new(false, true, false),
        bb: None,
        client: (w, h),
        tab: 0,
        scroll: 0.0,
        content_h: 0.0,
        focused: None,
        hover: None,
        hits: Vec::new(),
        ax: Access::default(),
    };

    #[cfg(windows)]
    {
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        match super::create("SnapItSettings", WINDOW_EX_STYLE(0), style, i18n::t("Snap It Settings"), r, None, Box::new(sw)) {
            Ok(hwnd) => {
                Chrome::init(hwnd);
                OPEN.with(|o| o.set(hwnd.0 as isize));
                super::show(hwnd, true);
            }
            Err(e) => crate::log(&format!("settings: {e}")),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let style = WindowStyle {
            class: "SnapItSettings",
            title: i18n::t("Snap It Settings").into(),
            rect: r,
            resizable: true,
            ..Default::default()
        };
        match mac::create_window(style, Box::new(sw)) {
            Ok(h) => {
                OPEN.with(|o| o.set(h.0));
                mac::show(h, true);
            }
            Err(e) => crate::log(&format!("settings: {e}")),
        }
    }
}

impl SettingsWin {
    fn sidebar_w(&self) -> i32 {
        (196.0 * self.scale).round() as i32
    }
    fn footer_h(&self) -> i32 {
        (58.0 * self.scale).round() as i32
    }
    fn content_rect(&self) -> Rect {
        let sx = self.sidebar_w();
        let ty = self.chrome.height(self.scale);
        let fh = self.footer_h();
        Rect::new(sx, ty, (self.client.0 - sx).max(1), (self.client.1 - ty - fh).max(1))
    }
    fn max_scroll(&self) -> f32 {
        (self.content_h - self.content_rect().h as f32).max(0.0)
    }

    fn set_focus(&mut self, next: Option<Field>) {
        let was_hk = matches!(self.focused, Some(Field::Hotkey(_)));
        let now_hk = matches!(next, Some(Field::Hotkey(_)));
        self.focused = next;
        if now_hk && !was_hk {
            widgets::pause_hotkeys();
        } else if !now_hk && was_hk {
            widgets::resume_hotkeys();
        }
    }

    fn text_input_mut(&mut self, f: Field) -> Option<&mut TextInput> {
        Some(match f {
            Field::SaveDir => &mut self.save_dir,
            Field::Pattern => &mut self.pattern,
            Field::JpegQ => &mut self.jpeg_q,
            Field::History => &mut self.history_limit,
            Field::Delay => &mut self.delay,
            Field::Dim => &mut self.dim,
            Field::Mp4Fps => &mut self.mp4_fps,
            Field::Mp4Kbps => &mut self.mp4_kbps,
            Field::GifFps => &mut self.gif_fps,
            Field::GifMax => &mut self.gif_max,
            Field::Repo => &mut self.repo,
            Field::Hotkey(_) => return None,
        })
    }

    #[cfg(windows)]
    fn browse(&mut self, hwnd: Owner) {
        unsafe {
            let Ok(dlg) = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) else { return };
            if let Ok(opts) = dlg.GetOptions() {
                let _ = dlg.SetOptions(opts | FOS_PICKFOLDERS);
            }
            if dlg.Show(Some(hwnd)).is_ok() {
                if let Ok(item) = dlg.GetResult() {
                    if let Ok(p) = item.GetDisplayName(SIGDN_FILESYSPATH) {
                        if let Ok(s) = p.to_string() {
                            self.save_dir.set(s);
                        }
                        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
                    }
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn browse(&mut self, hwnd: Owner) {
        if let Some(p) = super::dialogs::pick_folder(Some(hwnd)) {
            self.save_dir.set(p.to_string_lossy().into_owned());
        }
    }

    fn parse_num(ti: &TextInput, default: u32, lo: u32, hi: u32) -> u32 {
        ti.value.trim().parse().unwrap_or(default).clamp(lo, hi)
    }

    /// Reads the UI state into a new `Settings`. Errors describe what to fix.
    fn collect(&self) -> Result<Settings, String> {
        let mut s = self.orig.clone();
        let dir = self.save_dir.value.trim();
        s.save_dir = if dir.is_empty() { None } else { Some(PathBuf::from(dir)) };
        let pat = self.pattern.value.trim();
        s.filename_pattern = if pat.is_empty() { Settings::default().filename_pattern } else { pat.to_string() };
        s.format = [Format::Png, Format::Jpg, Format::Webp][self.format.min(2)];
        s.jpeg_quality = Self::parse_num(&self.jpeg_q, 90, 1, 100) as u8;
        s.theme = [PrefTheme::System, PrefTheme::Light, PrefTheme::Dark][self.theme_pref.min(2)];
        s.theme_preset = self.theme_preset;
        s.language = [Language::System, Language::En, Language::Es][self.language_pref.min(2)];
        s.history_limit = Self::parse_num(&self.history_limit, 500, 10, 100_000) as usize;

        s.capture_cursor = self.capture_cursor;
        s.capture_delay_ms = Self::parse_num(&self.delay, 0, 0, 60_000);
        s.region.quick_annotate = self.quick_annotate;
        s.region.detect_windows = self.detect_windows;
        s.region.detect_controls = self.detect_controls;
        s.region.uia_controls = self.uia_controls;
        s.region.magnifier = self.magnifier;
        s.region.crosshair = self.crosshair;
        s.region.dim_opacity = Self::parse_num(&self.dim, 110, 0, 230) as u8;
        s.scrolling_capture = self.scrolling_capture;
        s.developer_mode = self.developer_mode;

        s.tasks.copy = self.t_copy;
        s.tasks.save = self.t_save;
        s.tasks.open_editor = self.t_editor;
        s.tasks.pin = self.t_pin;
        s.tasks.notify = self.t_notify;
        s.tasks.sound = self.t_sound;

        // Hotkeys: validate every field first.
        let mut chosen: Vec<(Action, crate::hotkeys::Chord)> = Vec::new();
        for (i, a) in HOTKEY_ACTIONS.iter().enumerate() {
            let text = self.hotkeys[i].trim();
            if text.is_empty() {
                continue;
            }
            let chord = crate::hotkeys::Chord::parse(text).ok_or_else(|| format!("\"{text}\" (for {}) isn't a hotkey I understand.", a.label()))?;
            if let Some((other, _)) = chosen.iter().find(|(_, c)| *c == chord) {
                return Err(format!("{} is used for both {} and {}.", chord.display(), other.label(), a.label()));
            }
            chosen.push((*a, chord));
        }
        let mut workflows = Vec::new();
        for wf in &self.orig.workflows {
            match HOTKEY_ACTIONS.iter().find(|a| a.name() == wf.action) {
                None => workflows.push(wf.clone()),
                Some(a) => {
                    if let Some((_, chord)) = chosen.iter().find(|(x, _)| x == a) {
                        if !workflows.iter().any(|w: &Workflow| w.action == wf.action) {
                            let same = crate::hotkeys::Chord::parse(&wf.hotkey) == Some(*chord);
                            let hotkey = if same { wf.hotkey.clone() } else { chord.display() };
                            workflows.push(Workflow { hotkey, ..wf.clone() });
                        }
                    }
                }
            }
        }
        for (a, chord) in &chosen {
            if !workflows.iter().any(|w| w.action == a.name()) {
                workflows.push(Workflow { hotkey: chord.display(), action: a.name().into(), tasks: None });
            }
        }
        s.workflows = workflows;

        s.recording.mp4_fps = Self::parse_num(&self.mp4_fps, 30, 5, 60);
        s.recording.mp4_bitrate_kbps = Self::parse_num(&self.mp4_kbps, 8000, 500, 100_000);
        s.recording.gif_fps = Self::parse_num(&self.gif_fps, 15, 2, 30);
        s.recording.gif_max_seconds = Self::parse_num(&self.gif_max, 60, 1, 600);
        s.recording.cursor = self.rec_cursor;

        s.integration.start_with_windows = self.start_with_windows;
        s.integration.tray_single_click = self.tray_single_click;
        s.integration.context_menu = self.context_menu;
        s.integration.update_check = self.update_check;
        s.integration.update_repo = self.repo.value.trim().to_string();
        Ok(s)
    }

    #[cfg(windows)]
    fn owner(w: &Win) -> Owner { w.hwnd }
    #[cfg(not(windows))]
    fn owner(w: &Win) -> Owner { w.handle.0 }

    fn save(&mut self, w: &mut Win) {
        let owner = Self::owner(w);
        match self.collect() {
            Ok(next) => {
                let prev = app::settings();
                let errors = crate::integration::apply(&prev.integration, &next.integration);
                if let Err(e) = next.save() {
                    super::dialogs::info(Some(owner), "Snap It", &format!("Could not save settings.\n{e}"));
                    return;
                }
                let theme_changed = prev.theme != next.theme || prev.theme_preset != next.theme_preset;
                let lang_changed = prev.language != next.language;
                let new_lang = next.language;
                app::with(|st| st.settings = std::rc::Rc::new(next));
                i18n::set(new_lang);
                #[cfg(target_os = "macos")]
                if lang_changed {
                    crate::tray::rebuild_menu();
                }
                #[cfg(not(target_os = "macos"))]
                let _ = lang_changed;
                app::post(Command::ReloadSettings);
                // The saved setting now matches the preview; re-theme against it.
                if theme::end_preview() || theme_changed {
                    super::broadcast_theme();
                }
                if !errors.is_empty() {
                    super::dialogs::info(Some(owner), "Snap It", &errors.join("\n"));
                }
                w.close();
            }
            Err(e) => super::dialogs::info(Some(owner), "Snap It", &e),
        }
    }

    // ---------- Rendering ----------

    fn render(&mut self, hwnd: Owner) {
        #[cfg(windows)]
        {
            let mut rc = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut rc);
            }
            self.client = (rc.right.max(1), rc.bottom.max(1));
            self.scale = super::dpi_scale(hwnd);
        }
        #[cfg(target_os = "macos")]
        {
            self.scale = super::dpi_scale(WinHandle(hwnd));
        }
        Backbuffer::ensure(&mut self.bb, self.client.0 as u32, self.client.1 as u32);
        let Some(mut bb) = self.bb.take() else { return };
        self.hits.clear();
        self.ax.begin();
        {
            let mut pm = bb.pixmap();
            let t = self.theme;
            let s = self.scale;
            let id = Transform::identity();
            pm.fill(t.bg.color());

            // 1. Scrollable content pane (drawn first so titlebar/footer naturally clip top & bottom).
            let cr = self.content_rect();
            self.draw_content(&mut pm, cr);
            widgets::draw_scrollbar(&mut pm, &t, cr, self.scroll, self.content_h, s);

            // 2. Left navigation sidebar.
            let sw = self.sidebar_w();
            let ty = self.chrome.height(s);
            if let Some(sr) = snapit_gfx::tiny_skia::Rect::from_xywh(0.0, ty as f32, sw as f32, (self.client.1 - ty) as f32) {
                pm.fill_rect(sr, &t.sidebar.paint(), id, None);
            }
            if let Some(div) = snapit_gfx::tiny_skia::Rect::from_xywh(sw as f32 - 1.0, ty as f32, 1.0, (self.client.1 - ty) as f32) {
                pm.fill_rect(div, &t.border_subtle.paint(), id, None);
            }
            let mut ny = ty as f32 + 14.0 * s;
            let mut nav_nodes = Vec::new();
            for (i, (name, icon)) in TABS.iter().enumerate() {
                let nr = Rect::new((12.0 * s) as i32, ny as i32, sw - (24.0 * s) as i32, (36.0 * s) as i32);
                let active = self.tab == i;
                let hovered = self.hover == Some(Hit::Nav(i));
                if active || hovered {
                    if let Some(p) = rounded_rect(nr.x as f32, nr.y as f32, nr.w as f32, nr.h as f32, 8.0 * s) {
                        let fill = if active { t.accent_soft } else { t.hover };
                        pm.fill_path(&p, &fill.paint(), FillRule::Winding, id, None);
                    }
                }
                if active {
                    if let Some(bar) = rounded_rect(nr.x as f32, nr.y as f32 + 7.0 * s, 3.0 * s, nr.h as f32 - 14.0 * s, 1.5 * s) {
                        pm.fill_path(&bar, &t.accent_paint(nr.x as f32, nr.y as f32, nr.x as f32, nr.bottom() as f32), FillRule::Winding, id, None);
                    }
                }
                let fg = if active || hovered { t.text } else { t.subtext };
                let ic = if active { t.accent } else { fg };
                let isz = 16.0 * s;
                let label = i18n::t(name);
                icons::draw(&mut pm, *icon, nr.x as f32 + 12.0 * s, nr.y as f32 + (nr.h as f32 - isz) / 2.0, isz, ic);
                let l = text::layout(label, 13.0 * s, active);
                text::draw(&mut pm, label, nr.x as f32 + 36.0 * s, nr.y as f32 + (nr.h as f32 - l.height) / 2.0, 13.0 * s, active, fg, None);
                self.hits.push((nr, Hit::Nav(i)));
                nav_nodes.push(self.describe(Hit::Nav(i), nr, label));
                ny += 42.0 * s;
            }
            // Tab order: the page list first, then the page, then the footer.
            self.ax.nodes.splice(0..0, nav_nodes);

            // Bottom sidebar action: Run setup wizard.
            let wiz_r = Rect::new((12.0 * s) as i32, self.client.1 - (46.0 * s) as i32, sw - (24.0 * s) as i32, (34.0 * s) as i32);
            widgets::draw_button(&mut pm, &t, wiz_r, i18n::t("Setup wizard…"), None, BtnStyle::Ghost, self.hover == Some(Hit::Btn(BTN_WELCOME)), false, s);

            // 3. Sticky footer bar on the content side.
            let fh = self.footer_h();
            let fy = self.client.1 - fh;
            if let Some(fr) = snapit_gfx::tiny_skia::Rect::from_xywh(sw as f32, fy as f32, (self.client.0 - sw) as f32, fh as f32) {
                pm.fill_rect(fr, &t.sidebar.paint(), id, None);
            }
            widgets::draw_divider(&mut pm, &t, sw as f32, self.client.0 as f32, fy as f32);

            let bw = (104.0 * s) as i32;
            let bh = (34.0 * s) as i32;
            let by = fy + (fh - bh) / 2;
            let save_r = Rect::new(self.client.0 - (20.0 * s) as i32 - bw, by, bw, bh);
            let cancel_r = Rect::new(save_r.x - (10.0 * s) as i32 - bw, by, bw, bh);
            widgets::draw_button(&mut pm, &t, cancel_r, i18n::t("Cancel"), None, BtnStyle::Secondary, self.hover == Some(Hit::Btn(BTN_CANCEL)), false, s);
            widgets::draw_button(&mut pm, &t, save_r, i18n::t("Save"), None, BtnStyle::Primary, self.hover == Some(Hit::Btn(BTN_SAVE)), false, s);
            let whole = Rect::new(0, 0, self.client.0, self.client.1);
            self.add(whole, cancel_r, Hit::Btn(BTN_CANCEL), i18n::t("Cancel"), i18n::t("Close without saving (Esc)"));
            self.add(whole, save_r, Hit::Btn(BTN_SAVE), i18n::t("Save"), i18n::t("Save and close (Enter)"));
            self.add(whole, wiz_r, Hit::Btn(BTN_WELCOME), i18n::t("Setup wizard"), i18n::t("Run the first-launch setup again"));

            // 4. Integrated custom titlebar (drawn last so scrolled content stays underneath).
            let ver = concat!("v", env!("CARGO_PKG_VERSION"));
            self.chrome.draw(&mut pm, &t, hwnd, self.client.0, s, i18n::t("Snap It Settings"), Some(ver), None);
            let chrome_nodes = self.chrome.a11y_nodes(hwnd, self.client.0, s);
            self.ax.nodes.extend(chrome_nodes);

            if let Some(r) = self.ax.ring_rect() {
                widgets::draw_focus_ring(&mut pm, &t, r, 8.0, s);
            }
        }
        self.bb = Some(bb);
        self.ax.publish(hwnd);
    }

    fn draw_content(&mut self, pm: &mut PixmapMut, cr: Rect) {
        let t = self.theme;
        let s = self.scale;
        let pad = 24.0 * s;
        let x0 = cr.x as f32 + pad;
        let cw = (cr.w as f32 - pad * 2.0 - 8.0 * s).max(200.0);
        let mut y = cr.y as f32 + 20.0 * s - self.scroll;
        let y_start = y;

        // Page title header.
        let (title, _) = TABS[self.tab];
        text::draw(pm, i18n::t(title), x0, y, 20.0 * s, true, t.text, None);
        y += 34.0 * s;

        match self.tab {
            0 => self.draw_general(pm, cr, x0, cw, &mut y),
            1 => self.draw_capture(pm, cr, x0, cw, &mut y),
            2 => self.draw_after(pm, cr, x0, cw, &mut y),
            3 => self.draw_hotkeys(pm, cr, x0, cw, &mut y),
            4 => self.draw_recording(pm, cr, x0, cw, &mut y),
            5 => self.draw_integration(pm, cr, x0, cw, &mut y),
            _ => {}
        }

        self.content_h = (y - y_start) + 40.0 * s;
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
    }

    /// Records a control drawn in `r`: its clickable part inside `cr` (the visible area), and
    /// an accessible node (Tab order, screen readers) even when it is scrolled out of view.
    fn add(&mut self, cr: Rect, r: Rect, h: Hit, name: &str, help: &str) {
        let vis = r.intersect(cr);
        if let Some(v) = vis {
            self.hits.push((v, h));
        }
        let mut n = self.describe(h, r, name).help(help);
        n.offscreen = vis.is_none_or(|v| v.h < r.h / 2);
        self.ax.push(n);
    }

    fn describe(&mut self, h: Hit, r: Rect, name: &str) -> Node {
        let k = key(h);
        // A page list or a group of choices is one Tab stop (the current one); arrow keys
        // move within it, as in Windows' own tab strips and radio groups.
        let single_stop = |n: Node, on: bool| if on { n } else { n.no_tab() };
        match h {
            Hit::Nav(i) => single_stop(Node::new(k, r, Role::TabItem, name).checked(self.tab == i), self.tab == i),
            Hit::Toggle(id) => Node::new(k, r, Role::CheckBox, name).checked(self.toggle_field(id).is_some_and(|b| *b)),
            Hit::Seg(g, i) => {
                let sel = if g == SEG_THEME {
                    self.theme_pref
                } else if g == SEG_LANGUAGE {
                    self.language_pref
                } else {
                    self.format
                };
                single_stop(Node::new(k, r, Role::RadioButton, name).checked(sel == i), sel == i)
            }
            Hit::Preset(p) => {
                let on = self.theme_preset == p;
                single_stop(Node::new(k, r, Role::RadioButton, name).checked(on), on)
            }
            Hit::Text(f) => {
                let v = self.text_input_mut(f).map(|t| t.value.clone()).unwrap_or_default();
                Node::new(k, r, Role::Edit, name).value(v)
            }
            Hit::Hotkey(i) => {
                let v = if self.hotkeys[i].trim().is_empty() { i18n::t("Not set").to_string() } else { self.hotkeys[i].clone() };
                Node::new(k, r, Role::Hotkey, name).value(v)
            }
            Hit::Btn(_) => Node::new(k, r, Role::Button, name),
        }
    }

    fn toggle_field(&mut self, id: u16) -> Option<&mut bool> {
        Some(match id {
            TOG_CURSOR => &mut self.capture_cursor,
            TOG_QUICK => &mut self.quick_annotate,
            TOG_DETECT_WIN => &mut self.detect_windows,
            TOG_DETECT_CTL => &mut self.detect_controls,
            TOG_UIA => &mut self.uia_controls,
            TOG_MAGNIFIER => &mut self.magnifier,
            TOG_CROSSHAIR => &mut self.crosshair,
            TOG_SCROLLING => &mut self.scrolling_capture,
            TOG_DEV => &mut self.developer_mode,
            TOG_T_COPY => &mut self.t_copy,
            TOG_T_SAVE => &mut self.t_save,
            TOG_T_EDITOR => &mut self.t_editor,
            TOG_T_PIN => &mut self.t_pin,
            TOG_T_NOTIFY => &mut self.t_notify,
            TOG_T_SOUND => &mut self.t_sound,
            TOG_REC_CURSOR => &mut self.rec_cursor,
            TOG_STARTUP => &mut self.start_with_windows,
            TOG_TRAY_CLICK => &mut self.tray_single_click,
            TOG_CTXMENU => &mut self.context_menu,
            TOG_UPDATE => &mut self.update_check,
            _ => return None,
        })
    }

    /// Moves keyboard focus to `k`. A text or hotkey box gets the typing focus too (with its
    /// text selected when reached from the keyboard, like a Windows edit box). `ring` shows
    /// the focus outline and scrolls the control into view.
    fn focus(&mut self, k: Option<u32>, ring: bool) {
        self.ax.focus = k;
        self.ax.ring = ring;
        let field = match k.and_then(decode) {
            Some(Hit::Text(f)) => Some(f),
            Some(Hit::Hotkey(i)) => Some(Field::Hotkey(i)),
            _ => None,
        };
        if field != self.focused {
            self.set_focus(field);
            if ring {
                if let Some(ti) = field.and_then(|f| self.text_input_mut(f)) {
                    ti.select_all();
                }
            }
        }
        if ring {
            self.scroll_into_view(k);
        }
    }

    fn scroll_into_view(&mut self, k: Option<u32>) {
        let Some(r) = k.and_then(|k| self.ax.get(k)).map(|n| n.rect) else { return };
        // Only the content pane scrolls (not the sidebar or the footer buttons).
        if matches!(k.and_then(decode), Some(Hit::Nav(_) | Hit::Btn(BTN_SAVE | BTN_CANCEL | BTN_WELCOME))) {
            return;
        }
        let cr = self.content_rect();
        let margin = 16.0 * self.scale;
        if r.y < cr.y {
            self.scroll -= (cr.y - r.y) as f32 + margin;
        } else if r.bottom() > cr.bottom() {
            self.scroll += (r.bottom() - cr.bottom()) as f32 + margin;
        }
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
    }

    fn draw_toggle_row(&mut self, pm: &mut PixmapMut, cr: Rect, x: f32, w: f32, y: &mut f32, id: u16, label: &str, desc: Option<&str>, on: bool) {
        let s = self.scale;
        let t = self.theme;
        let tw = (42.0 * s) as i32;
        let tr = Rect::new((x + w - tw as f32) as i32, (*y - 2.0 * s) as i32, tw, (24.0 * s) as i32);
        let hovered = self.hover == Some(Hit::Toggle(id));
        text::draw(pm, label, x, *y, 13.0 * s, false, t.text, None);
        widgets::draw_toggle(pm, &t, tr, on, hovered, s);
        let row_h = if let Some(d) = desc {
            let dh = widgets::draw_wrapped(pm, d, x, *y + 20.0 * s, w - tw as f32 - 14.0 * s, 11.5 * s, false, t.subtext);
            22.0 * s + dh + 8.0 * s
        } else {
            30.0 * s
        };
        let click_r = Rect::new(x as i32, (*y - 4.0 * s) as i32, w as i32, row_h as i32);
        self.add(cr, click_r, Hit::Toggle(id), label, desc.unwrap_or(""));
        *y += row_h;
    }

    fn draw_general(&mut self, pm: &mut PixmapMut, cr: Rect, x0: f32, cw: f32, y: &mut f32) {
        let s = self.scale;
        let t = self.theme;
        let pad = 16.0 * s;
        let ix = x0 + pad;
        let iw = cw - pad * 2.0;

        // Card 0: Language
        let c0_h = 78.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, c0_h as i32), 10.0, s);
        text::draw(pm, i18n::t("Language"), ix, *y + 12.0 * s, 12.0 * s, true, t.subtext, None);
        let lang_r = Rect::new(ix as i32, (*y + 32.0 * s) as i32, iw as i32, (32.0 * s) as i32);
        let hov_l = match self.hover { Some(Hit::Seg(SEG_LANGUAGE, i)) => Some(i), _ => None };
        let lang_opts = [i18n::t(LANG_OPTS[0]), i18n::t(LANG_OPTS[1]), i18n::t(LANG_OPTS[2])];
        widgets::draw_segmented(pm, &t, lang_r, &lang_opts, self.language_pref, hov_l, s);
        for (i, sr) in widgets::segmented_rects(lang_r, 3, s).into_iter().enumerate() {
            self.add(cr, sr, Hit::Seg(SEG_LANGUAGE, i), lang_opts[i], i18n::t("Language"));
        }
        *y += c0_h + 14.0 * s;

        // Card 1: Appearance (Mode + 11-theme live-preview gallery)
        let rows = theme::PRESETS.len().div_ceil(2);
        let tile_h = 52.0 * s;
        let tile_gap = 8.0 * s;
        let grid_h = rows as f32 * tile_h + (rows.saturating_sub(1)) as f32 * tile_gap;
        let c1_h = 92.0 * s + grid_h + 14.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, c1_h as i32), 10.0, s);
        text::draw(pm, i18n::t("Appearance"), ix, *y + 12.0 * s, 12.0 * s, true, t.subtext, None);
        let seg_r = Rect::new(ix as i32, (*y + 32.0 * s) as i32, iw as i32, (32.0 * s) as i32);
        let hov_t = match self.hover { Some(Hit::Seg(SEG_THEME, i)) => Some(i), _ => None };
        let theme_opts = [i18n::t(THEME_OPTS[0]), i18n::t(THEME_OPTS[1]), i18n::t(THEME_OPTS[2])];
        widgets::draw_segmented(pm, &t, seg_r, &theme_opts, self.theme_pref, hov_t, s);
        for (i, sr) in widgets::segmented_rects(seg_r, 3, s).into_iter().enumerate() {
            self.add(cr, sr, Hit::Seg(SEG_THEME, i), theme_opts[i], i18n::t("Appearance"));
        }

        text::draw(pm, i18n::t("Theme gallery (click to live-preview)"), ix, *y + 72.0 * s, 11.5 * s, false, t.subtext, None);
        let gy = *y + 92.0 * s;
        let tile_w = (iw - tile_gap) / 2.0;
        let id = Transform::identity();
        let preview_dark = self.theme.dark;
        for (idx, preset) in theme::PRESETS.iter().enumerate() {
            let col = idx % 2;
            let row = idx / 2;
            let tx = ix + col as f32 * (tile_w + tile_gap);
            let ty = gy + row as f32 * (tile_h + tile_gap);
            let tr = Rect::new(tx as i32, ty as i32, tile_w as i32, tile_h as i32);
            let selected = self.theme_preset == preset.id;
            let hovered = self.hover == Some(Hit::Preset(preset.id));
            let pv = if preview_dark { &preset.dark } else { &preset.light };

            if let Some(p) = rounded_rect(tx, ty, tile_w, tile_h, 8.0 * s) {
                let fill = if selected { t.accent_soft } else if hovered { t.hover } else { t.raised };
                pm.fill_path(&p, &fill.paint(), FillRule::Winding, id, None);
                if selected {
                    pm.stroke_path(
                        &p,
                        &t.accent_paint(tx, ty, tx + tile_w, ty + tile_h),
                        &Stroke { width: 1.8 * s, ..Default::default() },
                        id,
                        None,
                    );
                } else {
                    pm.stroke_path(&p, &t.border_subtle.paint(), &Stroke { width: 1.0, ..Default::default() }, id, None);
                }
            }

            // Mini 3-part UI preview swatch: dark/light backdrop + card + accent gradient pill.
            let sw = 44.0 * s;
            let sh = 32.0 * s;
            let sx = tx + 10.0 * s;
            let sy = ty + (tile_h - sh) / 2.0;
            if let Some(bg_p) = rounded_rect(sx, sy, sw, sh, 6.0 * s) {
                pm.fill_path(&bg_p, &pv.bg.paint(), FillRule::Winding, id, None);
                pm.stroke_path(&bg_p, &pv.border.paint(), &Stroke { width: 1.0, ..Default::default() }, id, None);
            }
            if let Some(card_p) = rounded_rect(sx + 4.0 * s, sy + 4.0 * s, sw - 8.0 * s, 11.0 * s, 3.0 * s) {
                pm.fill_path(&card_p, &pv.panel.paint(), FillRule::Winding, id, None);
            }
            if let Some(acc_p) = rounded_rect(sx + 4.0 * s, sy + 18.0 * s, sw - 8.0 * s, 9.0 * s, 4.0 * s) {
                pm.fill_path(&acc_p, &pv.accent_paint(sx, sy + 18.0 * s, sx + sw, sy + 27.0 * s), FillRule::Winding, id, None);
            }

            let lx = sx + sw + 10.0 * s;
            text::draw(pm, preset.name, lx, ty + 10.0 * s, 12.5 * s, true, t.text, None);
            text::draw(pm, preset.tagline, lx, ty + 28.0 * s, 11.0 * s, false, t.subtext, None);
            self.add(cr, tr, Hit::Preset(preset.id), preset.name, preset.tagline);
        }
        *y += c1_h + 14.0 * s;

        // Card 2: Storage & Naming
        let c2_h = 200.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, c2_h as i32), 10.0, s);
        let mut cy = *y + 14.0 * s;
        text::draw(pm, i18n::t("Save screenshots to"), ix, cy, 12.5 * s, true, t.text, None);
        cy += 20.0 * s;
        let browse_w = (88.0 * s) as i32;
        let dir_r = Rect::new(ix as i32, cy as i32, iw as i32 - browse_w - (8.0 * s) as i32, (32.0 * s) as i32);
        let browse_r = Rect::new(dir_r.right() + (8.0 * s) as i32, cy as i32, browse_w, (32.0 * s) as i32);
        self.save_dir.draw(pm, &t, dir_r, self.focused == Some(Field::SaveDir), self.hover == Some(Hit::Text(Field::SaveDir)), s);
        widgets::draw_button(pm, &t, browse_r, i18n::t("Browse…"), None, BtnStyle::Secondary, self.hover == Some(Hit::Btn(BTN_BROWSE)), false, s);
        let def_hint = format!("Empty = {}", crate::paths::default_save_dir().display());
        self.add(cr, dir_r, Hit::Text(Field::SaveDir), i18n::t("Save screenshots to"), &def_hint);
        self.add(cr, browse_r, Hit::Btn(BTN_BROWSE), i18n::t("Browse for the screenshots folder"), "");
        cy += 38.0 * s;
        text::draw(pm, &widgets::ellipsize(&def_hint, 11.5 * s, false, iw), ix, cy, 11.5 * s, false, t.subtext, None);
        cy += 24.0 * s;

        text::draw(pm, i18n::t("File name pattern"), ix, cy, 12.5 * s, true, t.text, None);
        cy += 20.0 * s;
        let pat_r = Rect::new(ix as i32, cy as i32, iw as i32, (32.0 * s) as i32);
        self.pattern.draw(pm, &t, pat_r, self.focused == Some(Field::Pattern), self.hover == Some(Hit::Text(Field::Pattern)), s);
        self.add(cr, pat_r, Hit::Text(Field::Pattern), i18n::t("File name pattern"), i18n::t(PATTERN_HELP));
        cy += 38.0 * s;
        text::draw(pm, i18n::t(PATTERN_HELP), ix, cy, 11.0 * s, false, t.subtext, None);
        *y += c2_h + 14.0 * s;

        // Card 3: Format & History
        let c3_h = 148.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, c3_h as i32), 10.0, s);
        let mut cy = *y + 14.0 * s;
        text::draw(pm, i18n::t("Image format"), ix, cy, 12.5 * s, true, t.text, None);
        cy += 20.0 * s;
        let fmt_r = Rect::new(ix as i32, cy as i32, iw as i32, (32.0 * s) as i32);
        let hov_f = match self.hover { Some(Hit::Seg(SEG_FORMAT, i)) => Some(i), _ => None };
        let fmt_opts = [i18n::t(FORMAT_OPTS[0]), i18n::t(FORMAT_OPTS[1]), i18n::t(FORMAT_OPTS[2])];
        widgets::draw_segmented(pm, &t, fmt_r, &fmt_opts, self.format, hov_f, s);
        for (i, sr) in widgets::segmented_rects(fmt_r, 3, s).into_iter().enumerate() {
            self.add(cr, sr, Hit::Seg(SEG_FORMAT, i), fmt_opts[i], i18n::t("Image format"));
        }
        cy += 46.0 * s;
        let half = (iw - 16.0 * s) / 2.0;
        text::draw(pm, i18n::t("JPEG quality (1–100)"), ix, cy, 12.5 * s, false, t.text, None);
        let jq_r = Rect::new((ix + half - 76.0 * s) as i32, (cy - 5.0 * s) as i32, (76.0 * s) as i32, (30.0 * s) as i32);
        self.jpeg_q.draw(pm, &t, jq_r, self.focused == Some(Field::JpegQ), self.hover == Some(Hit::Text(Field::JpegQ)), s);
        self.add(cr, jq_r, Hit::Text(Field::JpegQ), i18n::t("JPEG quality (1 to 100)"), "");

        let rx = ix + half + 16.0 * s;
        text::draw(pm, i18n::t("History entries"), rx, cy, 12.5 * s, false, t.text, None);
        let hl_r = Rect::new((ix + iw - 86.0 * s) as i32, (cy - 5.0 * s) as i32, (86.0 * s) as i32, (30.0 * s) as i32);
        self.history_limit.draw(pm, &t, hl_r, self.focused == Some(Field::History), self.hover == Some(Hit::Text(Field::History)), s);
        self.add(cr, hl_r, Hit::Text(Field::History), i18n::t("History entries"), "");
        *y += c3_h + 14.0 * s;

        let mode = if crate::paths::portable() {
            i18n::t("Portable mode: settings are stored next to snapit.exe.")
        } else {
            i18n::t("Settings are stored in %APPDATA%\\SnapIt. Add a file named \"portable\" next to snapit.exe for portable mode.")
        };
        let mh = widgets::draw_wrapped(pm, mode, x0 + 4.0 * s, *y, cw - 8.0 * s, 11.5 * s, false, t.subtext);
        *y += mh + 10.0 * s;
    }

    fn draw_capture(&mut self, pm: &mut PixmapMut, cr: Rect, x0: f32, cw: f32, y: &mut f32) {
        let s = self.scale;
        let t = self.theme;
        let pad = 16.0 * s;
        let ix = x0 + pad;
        let iw = cw - pad * 2.0;

        // Card 1: General capture
        let c1_h = 104.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, c1_h as i32), 10.0, s);
        let mut cy = *y + 16.0 * s;
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_CURSOR, i18n::t("Include mouse pointer in screenshots"), None, self.capture_cursor);
        cy += 6.0 * s;
        text::draw(pm, i18n::t("Delay before capture (ms)"), ix, cy, 13.0 * s, false, t.text, None);
        let dr = Rect::new((ix + iw - 90.0 * s) as i32, (cy - 5.0 * s) as i32, (90.0 * s) as i32, (30.0 * s) as i32);
        self.delay.draw(pm, &t, dr, self.focused == Some(Field::Delay), self.hover == Some(Hit::Text(Field::Delay)), s);
        self.add(cr, dr, Hit::Text(Field::Delay), i18n::t("Delay before capture, in milliseconds"), i18n::t("Applies to fullscreen, monitor, active window and last region."));
        text::draw(pm, i18n::t("Applies to fullscreen, monitor, active window and last region."), ix, cy + 22.0 * s, 11.0 * s, false, t.subtext, None);
        *y += c1_h + 14.0 * s;

        // Card 2: Region selection
        let c2_h = 266.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, c2_h as i32), 10.0, s);
        let mut cy = *y + 14.0 * s;
        text::draw(pm, i18n::t("Region selection"), ix, cy, 12.0 * s, true, t.subtext, None);
        cy += 24.0 * s;
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_QUICK, i18n::t("Show quick-annotate toolbar after selecting"), None, self.quick_annotate);
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_DETECT_WIN, i18n::t("Snap to windows under the cursor"), None, self.detect_windows);
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_DETECT_CTL, i18n::t("Snap to controls inside windows"), None, self.detect_controls);
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_UIA, i18n::t("Use UI Automation for modern apps (browsers, VS Code…)"), None, self.uia_controls);
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_MAGNIFIER, i18n::t("Show pixel magnifier loupe"), None, self.magnifier);
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_CROSSHAIR, i18n::t("Show full-screen crosshair guides"), None, self.crosshair);
        cy += 6.0 * s;
        text::draw(pm, i18n::t("Backdrop dim opacity (0–230)"), ix, cy, 13.0 * s, false, t.text, None);
        let dim_r = Rect::new((ix + iw - 90.0 * s) as i32, (cy - 5.0 * s) as i32, (90.0 * s) as i32, (30.0 * s) as i32);
        self.dim.draw(pm, &t, dim_r, self.focused == Some(Field::Dim), self.hover == Some(Hit::Text(Field::Dim)), s);
        self.add(cr, dim_r, Hit::Text(Field::Dim), i18n::t("Backdrop dim opacity (0 to 230)"), "");
        *y += c2_h + 14.0 * s;

        // Card 3: Scrolling
        let c3_h = 86.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, c3_h as i32), 10.0, s);
        let mut cy = *y + 16.0 * s;
        self.draw_toggle_row(
            pm,
            cr,
            ix,
            iw,
            &mut cy,
            TOG_SCROLLING,
            i18n::t("Enable scrolling capture"),
            Some(i18n::t("Sends mouse-wheel input to the selected window to stitch long pages.")),
            self.scrolling_capture,
        );
        *y += c3_h + 14.0 * s;

        // Card 4: Developer mode
        let c4_h = 86.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, c4_h as i32), 10.0, s);
        let mut cy = *y + 16.0 * s;
        self.draw_toggle_row(
            pm,
            cr,
            ix,
            iw,
            &mut cy,
            TOG_DEV,
            i18n::t("Developer mode"),
            Some(i18n::t("F9 while selecting a region saves what snapping sees, to a \"debug\" folder in your save folder.")),
            self.developer_mode,
        );
        *y += c4_h + 14.0 * s;
    }

    fn draw_after(&mut self, pm: &mut PixmapMut, cr: Rect, x0: f32, cw: f32, y: &mut f32) {
        let s = self.scale;
        let t = self.theme;
        let pad = 16.0 * s;
        let ix = x0 + pad;
        let iw = cw - pad * 2.0;

        let desc_h = widgets::draw_wrapped(
            pm,
            i18n::t("Choose what runs automatically when you finish a capture (pressing Enter in the overlay, or any instant capture):"),
            x0,
            *y,
            cw,
            12.5 * s,
            false,
            t.subtext,
        );
        *y += desc_h + 12.0 * s;

        let card_h = 212.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, card_h as i32), 10.0, s);
        let mut cy = *y + 16.0 * s;
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_T_COPY, i18n::t("Copy image to the clipboard"), None, self.t_copy);
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_T_SAVE, i18n::t("Save image to the screenshots folder"), None, self.t_save);
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_T_EDITOR, i18n::t("Open in the Snap It editor"), None, self.t_editor);
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_T_PIN, i18n::t("Pin above other windows"), None, self.t_pin);
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_T_NOTIFY, i18n::t("Show a notification"), None, self.t_notify);
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_T_SOUND, i18n::t("Play the capture shutter sound"), None, self.t_sound);
        *y += card_h + 14.0 * s;

        text::draw(pm, i18n::t("Per-hotkey task chains can also be customised in settings.toml under [[workflows]]."), x0 + 4.0 * s, *y, 11.5 * s, false, t.subtext, None);
        *y += 24.0 * s;
    }

    fn draw_hotkeys(&mut self, pm: &mut PixmapMut, cr: Rect, x0: f32, cw: f32, y: &mut f32) {
        let s = self.scale;
        let t = self.theme;
        let pad = 16.0 * s;
        let ix = x0 + pad;
        let iw = cw - pad * 2.0;

        let dh = widgets::draw_wrapped(
            pm,
            i18n::t("Click any field and press your desired key combination (e.g. Ctrl+Shift+PrintScreen). Press Backspace or Delete to clear."),
            x0,
            *y,
            cw,
            12.5 * s,
            false,
            t.subtext,
        );
        *y += dh + 12.0 * s;

        let row_h = 38.0 * s;
        let card_h = HOTKEY_ACTIONS.len() as f32 * row_h + 16.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, card_h as i32), 10.0, s);
        let mut cy = *y + 10.0 * s;
        for (i, a) in HOTKEY_ACTIONS.iter().enumerate() {
            if i > 0 {
                widgets::draw_divider(pm, &t, ix, ix + iw, cy - 2.0 * s);
            }
            let label = match a {
                Action::OpenEditor => i18n::t("Open image editor"),
                Action::OpenHistory => i18n::t("Open history"),
                Action::OpenSettings => i18n::t("Open settings"),
                _ => i18n::t(a.label()).trim_end_matches('…'),
            };
            text::draw(pm, label, ix, cy + 8.0 * s, 13.0 * s, false, t.text, None);
            let fw = (224.0 * s) as i32;
            let fr = Rect::new((ix + iw - fw as f32) as i32, (cy + 2.0 * s) as i32, fw, (30.0 * s) as i32);
            widgets::draw_hotkey_field(
                pm,
                &t,
                fr,
                &self.hotkeys[i],
                self.focused == Some(Field::Hotkey(i)),
                self.hover == Some(Hit::Hotkey(i)),
                s,
            );
            self.add(cr, fr, Hit::Hotkey(i), &format!("{label} hotkey"), i18n::t("Press a key combination to set it. Backspace or Delete clears it."));
            cy += row_h;
        }
        *y += card_h + 14.0 * s;
    }

    fn draw_recording(&mut self, pm: &mut PixmapMut, cr: Rect, x0: f32, cw: f32, y: &mut f32) {
        let s = self.scale;
        let t = self.theme;
        let pad = 16.0 * s;
        let ix = x0 + pad;
        let iw = cw - pad * 2.0;

        let card_h = 224.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, card_h as i32), 10.0, s);
        let mut cy = *y + 16.0 * s;
        for (lbl, field) in [
            ("MP4 frames per second (5–60)", Field::Mp4Fps),
            ("MP4 bitrate (kbit/s)", Field::Mp4Kbps),
            ("GIF frames per second (2–30)", Field::GifFps),
            ("GIF maximum length (seconds)", Field::GifMax),
        ] {
            let lbl = i18n::t(lbl);
            text::draw(pm, lbl, ix, cy + 4.0 * s, 13.0 * s, false, t.text, None);
            let fr = Rect::new((ix + iw - 96.0 * s) as i32, cy as i32, (96.0 * s) as i32, (30.0 * s) as i32);
            let focused = self.focused == Some(field);
            let hovered = self.hover == Some(Hit::Text(field));
            match field {
                Field::Mp4Fps => self.mp4_fps.draw(pm, &t, fr, focused, hovered, s),
                Field::Mp4Kbps => self.mp4_kbps.draw(pm, &t, fr, focused, hovered, s),
                Field::GifFps => self.gif_fps.draw(pm, &t, fr, focused, hovered, s),
                Field::GifMax => self.gif_max.draw(pm, &t, fr, focused, hovered, s),
                _ => {}
            }
            self.add(cr, fr, Hit::Text(field), lbl, "");
            cy += 40.0 * s;
        }
        widgets::draw_divider(pm, &t, ix, ix + iw, cy);
        cy += 12.0 * s;
        self.draw_toggle_row(pm, cr, ix, iw, &mut cy, TOG_REC_CURSOR, i18n::t("Show mouse pointer in recordings"), None, self.rec_cursor);
        *y += card_h + 14.0 * s;

        text::draw(pm, i18n::t("Recordings never include audio. Press the record hotkey again (or Stop) to finish."), x0 + 4.0 * s, *y, 11.5 * s, false, t.subtext, None);
        *y += 24.0 * s;
    }

    fn draw_integration(&mut self, pm: &mut PixmapMut, cr: Rect, x0: f32, cw: f32, y: &mut f32) {
        let s = self.scale;
        let t = self.theme;
        let pad = 16.0 * s;
        let ix = x0 + pad;
        let iw = cw - pad * 2.0;

        let c1_h = 236.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, c1_h as i32), 10.0, s);
        let mut cy = *y + 16.0 * s;
        self.draw_toggle_row(
            pm,
            cr,
            ix,
            iw,
            &mut cy,
            TOG_STARTUP,
            i18n::t("Start Snap It when I sign in"),
            Some(i18n::t("Adds a shortcut to your Startup folder so hotkeys work right away.")),
            self.start_with_windows,
        );
        self.draw_toggle_row(
            pm,
            cr,
            ix,
            iw,
            &mut cy,
            TOG_TRAY_CLICK,
            i18n::t("Single-click the tray icon to capture a region"),
            Some(i18n::t("Double-click always works. Also handy when hotkeys don't reach Snap It, such as over windows running as administrator.")),
            self.tray_single_click,
        );
        self.draw_toggle_row(
            pm,
            cr,
            ix,
            iw,
            &mut cy,
            TOG_CTXMENU,
            i18n::t("Add Snap It to the Explorer context menu"),
            Some(i18n::t("Right-click image files for \"Edit with Snap It\" and \"Pin with Snap It\".")),
            self.context_menu,
        );
        *y += c1_h + 14.0 * s;

        let c2_h = 148.0 * s;
        widgets::draw_card(pm, &t, Rect::new(x0 as i32, *y as i32, cw as i32, c2_h as i32), 10.0, s);
        let mut cy = *y + 16.0 * s;
        self.draw_toggle_row(
            pm,
            cr,
            ix,
            iw,
            &mut cy,
            TOG_UPDATE,
            i18n::t("Check for new versions at startup"),
            Some(i18n::t("Asks before downloading; updates open in your browser.")),
            self.update_check,
        );
        cy += 4.0 * s;
        text::draw(pm, i18n::t("Release repository (owner/repo)"), ix, cy, 12.5 * s, false, t.subtext, None);
        cy += 20.0 * s;
        let chk_w = (106.0 * s) as i32;
        let rr = Rect::new(ix as i32, cy as i32, iw as i32 - chk_w - (8.0 * s) as i32, (32.0 * s) as i32);
        let chk_r = Rect::new(rr.right() + (8.0 * s) as i32, cy as i32, chk_w, (32.0 * s) as i32);
        self.repo.draw(pm, &t, rr, self.focused == Some(Field::Repo), self.hover == Some(Hit::Text(Field::Repo)), s);
        widgets::draw_button(pm, &t, chk_r, i18n::t("Check now"), None, BtnStyle::Secondary, self.hover == Some(Hit::Btn(BTN_CHECK_NOW)), false, s);
        self.add(cr, rr, Hit::Text(Field::Repo), i18n::t("Release repository (owner/repo)"), "");
        self.add(cr, chk_r, Hit::Btn(BTN_CHECK_NOW), i18n::t("Check for updates now"), "");
        *y += c2_h + 14.0 * s;

        let open_r = Rect::new(x0 as i32, *y as i32, (190.0 * s) as i32, (34.0 * s) as i32);
        widgets::draw_button(pm, &t, open_r, i18n::t("Open settings folder"), Some(Icon::Folder), BtnStyle::Secondary, self.hover == Some(Hit::Btn(BTN_OPEN_CONFIG)), false, s);
        self.add(cr, open_r, Hit::Btn(BTN_OPEN_CONFIG), i18n::t("Open settings folder"), "");
        let bug_r = Rect::new(open_r.right() + (10.0 * s) as i32, *y as i32, (150.0 * s) as i32, (34.0 * s) as i32);
        widgets::draw_button(pm, &t, bug_r, i18n::t("Report a bug…"), None, BtnStyle::Secondary, self.hover == Some(Hit::Btn(BTN_REPORT_BUG)), false, s);
        self.add(cr, bug_r, Hit::Btn(BTN_REPORT_BUG), i18n::t("Report a bug"), i18n::t("Opens a pre-filled GitHub issue in your browser"));
        *y += 46.0 * s;
    }

    /// What clicking `hit` does (also Space / Enter on the focused control and a screen
    /// reader's Invoke / Toggle / Select).
    fn activate(&mut self, w: &mut Win, hit: Hit) {
        match hit {
            Hit::Nav(i) => {
                if self.tab != i {
                    self.tab = i;
                    self.scroll = 0.0;
                }
            }
            Hit::Text(_) | Hit::Hotkey(_) => {}
            Hit::Seg(SEG_FORMAT, i) => self.format = i.min(SEG_COUNT - 1),
            Hit::Seg(SEG_LANGUAGE, i) => {
                self.language_pref = i.min(SEG_COUNT - 1);
            }
            Hit::Seg(SEG_THEME, i) => {
                // Preview the choice in every window right away; undone if Settings closes unsaved.
                self.theme_pref = i.min(SEG_COUNT - 1);
                self.update_theme_preview();
            }
            Hit::Preset(p) => {
                self.theme_preset = p;
                self.update_theme_preview();
            }
            Hit::Seg(..) => {}
            Hit::Toggle(id) => {
                if let Some(b) = self.toggle_field(id) {
                    *b = !*b;
                }
            }
            Hit::Btn(id) => match id {
                BTN_SAVE => self.save(w),
                BTN_CANCEL => w.close(),
                BTN_BROWSE => self.browse(Self::owner(w)),
                BTN_CHECK_NOW => {
                    let repo = self.repo.value.trim().to_string();
                    app::update_settings(|s| s.integration.update_repo = repo);
                    crate::integration::check_for_updates(true);
                }
                BTN_WELCOME => {
                    app::post(Command::OpenWelcome);
                    w.close();
                }
                BTN_OPEN_CONFIG => crate::shell::open_folder(&crate::paths::config_dir()),
                BTN_REPORT_BUG => app::post(app::Command::Run(crate::actions::Action::ReportBug)),
                _ => {}
            },
        }
        w.invalidate();
    }

    fn update_theme_preview(&self) {
        let pref = [PrefTheme::System, PrefTheme::Light, PrefTheme::Dark][self.theme_pref.min(SEG_COUNT - 1)];
        let saved = app::settings();
        let diff = pref != saved.theme || self.theme_preset != saved.theme_preset;
        theme::set_preview(diff.then_some((pref, self.theme_preset)));
    }

    fn on_click(&mut self, w: &mut Win, x: i32, y: i32) {
        if self.chrome.release(Self::owner(w), self.client.0, self.scale, x, y) {
            w.invalidate();
            return;
        }
        let hit = self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h);
        self.focus(hit.map(key), false);
        if let Some(h) = hit {
            self.activate(w, h);
        }
        w.invalidate();
    }

    /// Keys for the focused control when no text box is taking them. Returns `true` if used.
    fn control_key(&mut self, w: &mut Win, vk: u32) -> bool {
        let hit = self.ax.focus.and_then(decode);
        let step = |i: usize, n: usize, back: bool| if back { (i + n - 1) % n } else { (i + 1) % n };
        match (vk, hit) {
            // Back into a text / hotkey box left with Esc.
            (VK_SPACE | VK_RETURN, Some(h @ (Hit::Text(_) | Hit::Hotkey(_)))) if self.focused.is_none() => {
                self.focus(Some(key(h)), true);
            }
            (VK_SPACE, Some(h)) => {
                self.ax.ring = true;
                self.activate(w, h);
            }
            (VK_RETURN, Some(h @ Hit::Btn(_))) => self.activate(w, h),
            (VK_RETURN, _) => self.save(w),
            (VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN, Some(Hit::Seg(g, i))) => {
                let h = Hit::Seg(g, step(i, SEG_COUNT, matches!(vk, VK_LEFT | VK_UP)));
                self.focus(Some(key(h)), true);
                self.activate(w, h);
            }
            (VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN, Some(Hit::Preset(p))) => {
                let cur = theme::PRESETS.iter().position(|x| x.id == p).unwrap_or(0);
                let next = step(cur, theme::PRESETS.len(), matches!(vk, VK_LEFT | VK_UP));
                let h = Hit::Preset(theme::PRESETS[next].id);
                self.focus(Some(key(h)), true);
                self.activate(w, h);
            }
            (VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN, Some(Hit::Nav(i))) => {
                let h = Hit::Nav(step(i, TABS.len(), matches!(vk, VK_LEFT | VK_UP)));
                self.focus(Some(key(h)), true);
                self.activate(w, h);
            }
            (VK_PRIOR | VK_NEXT | VK_HOME | VK_END, _) => {
                let page = self.content_rect().h as f32 * 0.85;
                self.scroll = match vk {
                    VK_PRIOR => self.scroll - page,
                    VK_NEXT => self.scroll + page,
                    VK_HOME => 0.0,
                    _ => self.max_scroll(),
                }
                .clamp(0.0, self.max_scroll());
            }
            _ => return false,
        }
        true
    }
}

#[cfg(windows)]
impl Handler for SettingsWin {
    fn snapshot(&self) -> Option<Pixmap> {
        self.bb.as_ref()?.to_pixmap()
    }

    fn a11y_action(&mut self, w: &mut Win, k: u32, action: AxAction) {
        if Chrome::a11y_invoke(w.hwnd, k) {
            return;
        }
        let Some(hit) = decode(k) else { return };
        self.focus(Some(k), true);
        match action {
            AxAction::Focus => {}
            AxAction::SetValue(v) => {
                if let Some(ti) = match hit {
                    Hit::Text(f) => self.text_input_mut(f),
                    _ => None,
                } {
                    ti.set(v);
                }
            }
            AxAction::Invoke | AxAction::Toggle | AxAction::Select => self.activate(w, hit),
        }
        w.invalidate();
    }

    fn message(&mut self, w: &mut Win, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if msg == super::WM_SNAPIT_THEME {
            self.theme = theme::current();
            w.invalidate();
            return Some(LRESULT(0));
        }
        if let Some((r, dirty)) = self.chrome.nc_message(w.hwnd, msg, wp) {
            if dirty {
                w.invalidate();
            }
            return Some(r);
        }
        match msg {
            WM_NCCALCSIZE => Chrome::handle_nccalcsize(w.hwnd, wp, lp),
            WM_NCHITTEST => Some(self.chrome.hit_test(w.hwnd, lp, self.scale, &[])),
            WM_KILLFOCUS => {
                // Never leave the global hotkeys paused while another window has the keyboard.
                if matches!(self.focused, Some(Field::Hotkey(_))) {
                    self.set_focus(None);
                    w.invalidate();
                }
                None
            }
            WM_MOUSELEAVE => {
                self.chrome.mouse_leave();
                self.hover = None;
                w.invalidate();
                Some(LRESULT(0))
            }
            WM_SIZE => {
                self.scale = w.dpi_scale();
                w.invalidate();
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => {
                self.render(w.hwnd);
                backbuffer::paint(w.hwnd, self.bb.as_ref());
                Some(LRESULT(0))
            }
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
                let cur = match self.hover {
                    Some(Hit::Text(_)) => IDC_IBEAM,
                    Some(_) => IDC_HAND,
                    None if self.chrome.hover.is_some() => IDC_HAND,
                    None => IDC_ARROW,
                };
                unsafe {
                    if let Ok(c) = LoadCursorW(None, cur) {
                        SetCursor(Some(c));
                    }
                }
                Some(LRESULT(1))
            }
            WM_MOUSEMOVE => {
                let (x, y) = super::lparam_xy(lp);
                let mut dirty = self.chrome.set_hover(w.hwnd, self.client.0, self.scale, x, y);
                // Drag-selecting in a text box.
                if let Some(ti) = self.focused.and_then(|f| self.text_input_mut(f)) {
                    dirty |= ti.mouse_move(x, y).handled();
                }
                let h = self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h);
                if h != self.hover {
                    self.hover = h;
                    dirty = true;
                }
                if dirty {
                    w.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (x, y) = super::lparam_xy(lp);
                if self.chrome.press(self.client.0, self.scale, x, y) {
                    return Some(LRESULT(0));
                }
                // Text boxes act on press (caret, drag-select, double-click word); everything
                // else on release.
                if let Some((_, Hit::Text(f))) = self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).copied() {
                    self.focus(Some(key(Hit::Text(f))), false);
                    let shift = super::shift();
                    if let Some(ti) = self.text_input_mut(f) {
                        ti.mouse_down(x, y, shift, msg == WM_LBUTTONDBLCLK);
                    }
                    unsafe {
                        SetCapture(w.hwnd);
                    }
                    w.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = super::lparam_xy(lp);
                unsafe {
                    let _ = ReleaseCapture();
                }
                if let Some(ti) = self.focused.and_then(|f| self.text_input_mut(f)) {
                    if ti.dragging() {
                        ti.mouse_up();
                        w.invalidate();
                        return Some(LRESULT(0));
                    }
                }
                self.on_click(w, x, y);
                Some(LRESULT(0))
            }
            WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION => {
                if let Some(p) = self.focused.and_then(|f| self.text_input_mut(f)).and_then(|ti| ti.caret_point()) {
                    place_ime(w.hwnd, p);
                }
                None
            }
            WM_SETFOCUS => {
                // Coming back to a hotkey box that lost the keyboard: record again.
                if let (None, Some(Hit::Hotkey(i))) = (self.focused, self.ax.focus.and_then(decode)) {
                    self.set_focus(Some(Field::Hotkey(i)));
                    w.invalidate();
                }
                None
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) as u16 as i16) as f32;
                let next = (self.scroll - delta * 0.6 * self.scale).clamp(0.0, self.max_scroll());
                if (next - self.scroll).abs() > 0.5 {
                    self.scroll = next;
                    w.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wp.0 as u32;
                let (ctrl, shift, alt) = (super::ctrl(), super::shift(), msg == WM_SYSKEYDOWN);
                let win = super::key_down(0x5B) || super::key_down(0x5C);
                // Tab / Shift+Tab always move focus; a hotkey box records Tab only with
                // Ctrl, Alt or Win held.
                if vk == VK_TAB && !ctrl && !alt && !win {
                    let next = self.ax.next(shift);
                    self.focus(next, true);
                    w.invalidate();
                    return Some(LRESULT(0));
                }
                if let Some(Field::Hotkey(i)) = self.focused {
                    if vk == VK_ESCAPE {
                        self.set_focus(None);
                        w.invalidate();
                        return Some(LRESULT(0));
                    }
                    if let Some(new_val) = widgets::handle_hotkey_msg(false, vk) {
                        self.hotkeys[i] = new_val;
                        w.invalidate();
                    }
                    return Some(LRESULT(0));
                }
                if alt {
                    // Let DefWindowProc handle Alt+F4, Alt+Space, F10, etc.
                    return None;
                }
                if vk == VK_TAB && ctrl {
                    // Ctrl+Tab / Ctrl+Shift+Tab: next / previous page.
                    let n = TABS.len();
                    let h = Hit::Nav(if shift { (self.tab + n - 1) % n } else { (self.tab + 1) % n });
                    self.focus(Some(key(h)), true);
                    self.activate(w, h);
                    return Some(LRESULT(0));
                }
                if let Some(ti) = self.focused.and_then(|f| self.text_input_mut(f)) {
                    if ti.on_key(vk, ctrl, shift).handled() {
                        w.invalidate();
                        return Some(LRESULT(0));
                    }
                }
                if vk == VK_ESCAPE {
                    if self.focused.is_some() {
                        self.set_focus(None);
                        w.invalidate();
                    } else {
                        w.close();
                    }
                    return Some(LRESULT(0));
                }
                if self.control_key(w, vk) {
                    w.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_KEYUP | WM_SYSKEYUP => {
                let vk = wp.0 as u32;
                if let Some(Field::Hotkey(i)) = self.focused {
                    if let Some(new_val) = widgets::handle_hotkey_msg(true, vk) {
                        self.hotkeys[i] = new_val;
                        w.invalidate();
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_CHAR => {
                if let Some(ti) = self.focused.and_then(|f| self.text_input_mut(f)) {
                    if ti.on_char(wp.0 as u16).handled() {
                        w.invalidate();
                    }
                }
                Some(LRESULT(0))
            }
            WM_COMMAND => {
                let id = (wp.0 & 0xFFFF) as u16;
                if id == ID_SAVE {
                    self.save(w);
                    return Some(LRESULT(0));
                }
                None
            }
            WM_DESTROY => {
                // Closed without saving: put every window back on the saved theme.
                theme::set_preview(None);
                widgets::resume_hotkeys();
                OPEN.with(|o| o.set(0));
                None
            }
            _ => None,
        }
    }
}

#[cfg(target_os = "macos")]
impl MacHandler for SettingsWin {
    fn snapshot(&self) -> Option<Pixmap> {
        self.bb.as_ref()?.to_pixmap()
    }

    fn event(&mut self, w: &mut Win, ev: UiEvent) {
        match ev {
            UiEvent::Create | UiEvent::Show | UiEvent::Paint | UiEvent::Resize { .. } => {
                self.client = w.client_size();
                self.scale = w.dpi_scale();
                self.render(w.handle.0);
                if let Some(bb) = self.bb.as_ref() {
                    w.present(bb);
                }
            }
            UiEvent::ThemeChanged => {
                self.theme = theme::current();
                w.invalidate();
            }
            UiEvent::FocusLost => {
                if matches!(self.focused, Some(Field::Hotkey(_))) {
                    self.set_focus(None);
                    w.invalidate();
                }
            }
            UiEvent::FocusGained => {
                if let (None, Some(Hit::Hotkey(i))) = (self.focused, self.ax.focus.and_then(decode)) {
                    self.set_focus(Some(Field::Hotkey(i)));
                    w.invalidate();
                }
            }
            UiEvent::MouseLeave => {
                self.hover = None;
                w.invalidate();
            }
            UiEvent::MouseMove { x, y, .. } => {
                let mut dirty = false;
                if let Some(ti) = self.focused.and_then(|f| self.text_input_mut(f)) {
                    dirty |= ti.mouse_move(x, y).handled();
                }
                let h = self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h);
                if h != self.hover {
                    self.hover = h;
                    dirty = true;
                }
                let cur = match self.hover {
                    Some(Hit::Text(_)) => CursorKind::IBeam,
                    Some(_) => CursorKind::Hand,
                    None => CursorKind::Arrow,
                };
                w.set_cursor(cur);
                if dirty {
                    w.invalidate();
                }
            }
            UiEvent::MouseDown { button: MouseButton::Left, x, y, mods, clicks } => {
                if let Some((_, Hit::Text(f))) = self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).copied() {
                    self.focus(Some(key(Hit::Text(f))), false);
                    if let Some(ti) = self.text_input_mut(f) {
                        ti.mouse_down(x, y, mods.shift, clicks >= 2);
                    }
                    w.invalidate();
                }
            }
            UiEvent::MouseUp { button: MouseButton::Left, x, y, .. } => {
                if let Some(ti) = self.focused.and_then(|f| self.text_input_mut(f)) {
                    if ti.dragging() {
                        ti.mouse_up();
                        w.invalidate();
                        return;
                    }
                }
                self.on_click(w, x, y);
            }
            UiEvent::Wheel { delta, .. } => {
                let next = (self.scroll - delta as f32 * 0.6 * self.scale).clamp(0.0, self.max_scroll());
                if (next - self.scroll).abs() > 0.5 {
                    self.scroll = next;
                    w.invalidate();
                }
            }
            UiEvent::KeyDown { key: k, vk, mods, .. } => {
                let ctrl = mods.primary();
                let shift = mods.shift;
                let alt = mods.alt;
                if vk == VK_TAB && !ctrl && !alt {
                    let next = self.ax.next(shift);
                    self.focus(next, true);
                    w.invalidate();
                    return;
                }
                if let Some(Field::Hotkey(i)) = self.focused {
                    if k == Key::Escape {
                        self.set_focus(None);
                        w.invalidate();
                        return;
                    }
                    if let Some(new_val) = widgets::handle_hotkey_msg(false, vk) {
                        self.hotkeys[i] = new_val;
                        w.invalidate();
                    }
                    return;
                }
                if vk == VK_TAB && ctrl {
                    let n = TABS.len();
                    let h = Hit::Nav(if shift { (self.tab + n - 1) % n } else { (self.tab + 1) % n });
                    self.focus(Some(key(h)), true);
                    self.activate(w, h);
                    return;
                }
                if let Some(ti) = self.focused.and_then(|f| self.text_input_mut(f)) {
                    if ti.on_key(vk, ctrl, shift).handled() {
                        w.invalidate();
                        return;
                    }
                }
                if k == Key::Escape {
                    if self.focused.is_some() {
                        self.set_focus(None);
                        w.invalidate();
                    } else {
                        w.close();
                    }
                    return;
                }
                if self.control_key(w, vk) {
                    w.invalidate();
                }
            }
            UiEvent::KeyUp { vk, .. } => {
                if let Some(Field::Hotkey(i)) = self.focused {
                    if let Some(new_val) = widgets::handle_hotkey_msg(true, vk) {
                        self.hotkeys[i] = new_val;
                        w.invalidate();
                    }
                }
            }
            UiEvent::Char { ch, .. } => {
                if let Some(ti) = self.focused.and_then(|f| self.text_input_mut(f)) {
                    let mut buf = [0u16; 2];
                    let mut handled = false;
                    for u in ch.encode_utf16(&mut buf) {
                        handled |= ti.on_char(*u).handled();
                    }
                    if handled {
                        w.invalidate();
                    }
                }
            }
            UiEvent::Close => {
                theme::set_preview(None);
                widgets::resume_hotkeys();
                OPEN.with(|o| o.set(0));
            }
            _ => {}
        }
    }
}
