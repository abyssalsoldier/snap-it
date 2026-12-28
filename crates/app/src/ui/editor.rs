//! The full image editor.
//!
//! Annotations stay editable (select, move, resize, restyle, delete) until the
//! image is saved, copied or an effect flattens them. Crop and cut-out shift the
//! annotations rather than flattening them. Every change is undoable.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use snapit_annotate::{self as ann, Bx, History, Item, Shape, Sticker, Style, Tool};
use snapit_gfx::effects::{self, BEAUTIFY_PRESETS};
use snapit_gfx::tiny_skia::{FilterQuality, Pattern, PathBuilder, Pixmap, PixmapMut, PixmapPaint, SpreadMode, Stroke, StrokeDash, Transform, Paint, FillRule};
use snapit_gfx::{blit_rect, io, pixel_at, text, PointF, Rect, Rgba};
#[cfg(windows)]
use windows::core::HSTRING;
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
#[cfg(windows)]
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetClientRect, LoadCursorW,
    PostMessageW, SetCursor, SetForegroundWindow, SetWindowTextW, TrackPopupMenu,
    HTCLIENT, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENWSE,
    MF_POPUP, MF_SEPARATOR, MF_STRING, MINMAXINFO, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
    WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WM_SIZE,
    WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
};

use super::chrome::Chrome;
use super::dialogs;
#[cfg(windows)]
use super::dialogs::Answer;
use super::icons::Icon;
use super::text_caret::{TextCaret, TextUndo, Typed};
use super::theme::{self, Theme};
use super::tool_options::{ColorHit, ColorPopup, Opt, OptHit, OptionsBar, Values};
use super::toolbar::{self, StickerPopup, Toolbar};
#[cfg(windows)]
use super::{backbuffer, Handler};
use super::backbuffer::Backbuffer;
use super::Win;
#[cfg(target_os = "macos")]
use super::event::{CursorKind, MouseButton, UiEvent, WindowStyle};
#[cfg(target_os = "macos")]
use super::platform::mac::{self, MacHandler, WinHandle};
use crate::settings::ToolOptions;
use crate::app::{self, Command};

#[cfg(windows)]
type Owner = HWND;
#[cfg(not(windows))]
type Owner = isize;

#[cfg(windows)]
pub const WM_EDITOR_INSERT: u32 = WM_APP + 20;
/// Self-test: save the current image (same as the Save button).
#[cfg(windows)]
pub const WM_EDITOR_TEST_SAVE: u32 = WM_APP + 21;
/// Self-test: returns the canvas size as `(width << 16) | height`.
#[cfg(windows)]
pub const WM_EDITOR_TEST_SIZE: u32 = WM_APP + 22;
#[cfg(target_os = "macos")]
const CMD_EDITOR_INSERT: u16 = 0xED10;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static EDITORS: RefCell<HashMap<u64, isize>> = RefCell::new(HashMap::new());
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum ETool {
    Ann(Tool),
    Crop,
    CutOut,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum EBtn {
    Tool(ETool),
    Stickers,
    Image,
    Undo,
    Redo,
    Effects,
    Fit,
    Copy,
    Save,
    SaveAs,
    Pin,
}

#[derive(Clone, Copy, PartialEq)]
enum Popup {
    None,
    Stickers,
    /// Colour choices for one of the options strip's swatches.
    Color(Opt),
}

enum Drag {
    None,
    Pan { start: (i32, i32), off0: (f32, f32) },
    Draw { start: PointF, before: Vec<Item> },
    MoveItem { idx: usize, last: PointF, before: Vec<Item> },
    ResizeItem { idx: usize, corner: usize, before: Vec<Item> },
    Crop { a: PointF, b: PointF },
    Cut { a: PointF, b: PointF },
    /// Dragging across the text being edited to select it.
    SelectText,
}

type Snapshot = (Rc<Pixmap>, Vec<Item>);

struct Editor {
    id: u64,
    theme: Theme,
    scale: f32,
    chrome: Chrome,
    base: Rc<Pixmap>,
    items: Vec<Item>,
    history: History<Snapshot>,
    path: Option<PathBuf>,
    dirty: bool,
    comp: Option<Pixmap>,
    comp_dirty: bool,
    version: u64,
    hq: Option<(f32, u64, Pixmap)>,
    zoom: f32,
    off: (f32, f32),
    fit: bool,
    client: (i32, i32),
    bb: Option<Backbuffer>,
    top: Toolbar<EBtn>,
    palette: Toolbar<EBtn>,
    popup: Popup,
    tool: ETool,
    /// Colour, border size and text size for new items.
    style: Style,
    /// The rest of the tool options (fill, shadow, dashes, blur radius…).
    opts: ToolOptions,
    /// Mouse position for hover effects in the options strip.
    opt_hover: Option<(i32, i32)>,
    /// The options strip did not fit beside the top toolbar and sits on its own row.
    opts_row2: bool,
    sticker: Sticker,
    drag: Drag,
    editing: Option<usize>,
    edit_before: Option<Vec<Item>>,
    /// Caret and selection in the text being edited.
    caret: TextCaret,
    /// Step-by-step undo inside the text box being edited.
    text_undo: TextUndo,
    selected: Option<usize>,
    cursor: (i32, i32),
    space: bool,
    /// Highlighter colour (separate from the pen colour).
    marker: Rgba,
    /// The blank canvas this editor was opened with. While `base` is still this exact
    /// image (compared by pointer, so undo back to it counts) and nothing is drawn, the
    /// first pasted or opened image replaces the canvas instead of being inserted.
    blank: Option<Rc<Pixmap>>,
}

/// Size of the canvas when the editor is opened without an image.
const BLANK_SIZE: (u32, u32) = (1280, 720);

pub fn open(image: Pixmap, path: Option<PathBuf>) {
    open_with(image, path, Vec::new());
}

pub fn open_with(image: Pixmap, path: Option<PathBuf>, items: Vec<Item>) {
    create(image, path, items, false);
}

/// Opens the editor on a blank white canvas. Pasting (Ctrl+V) or opening (Ctrl+O, Image menu)
/// an image while the canvas is untouched resizes the canvas to that image.
pub fn open_blank() {
    let Some(mut pm) = Pixmap::new(BLANK_SIZE.0, BLANK_SIZE.1) else { return };
    pm.fill(Rgba::WHITE.color());
    create(pm, None, Vec::new(), true);
}

fn create(image: Pixmap, path: Option<PathBuf>, items: Vec<Item>, blank: bool) {
    let s = app::settings();
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let style = Style { color: s.annotate.color, width: s.annotate.width, font_size: s.annotate.font_size, ..Style::default() };
    let (iw, ih) = (image.width() as i32, image.height() as i32);
    let base = Rc::new(image);
    let ed = Editor {
        id,
        theme: theme::current(),
        scale: 1.0,
        chrome: Chrome::new(true, true, true),
        blank: blank.then(|| base.clone()),
        base,
        dirty: !items.is_empty(),
        items,
        history: History::new(),
        path,
        comp: None,
        comp_dirty: true,
        version: 0,
        hq: None,
        zoom: 1.0,
        off: (0.0, 0.0),
        fit: true,
        client: (0, 0),
        bb: None,
        top: Toolbar::new(top_buttons(), 1.0),
        palette: Toolbar::new(palette_buttons(), 1.0),
        popup: Popup::None,
        tool: ETool::Ann(Tool::Arrow),
        style,
        opts: s.annotate.tools,
        opt_hover: None,
        opts_row2: false,
        sticker: Sticker::Check,
        drag: Drag::None,
        editing: None,
        edit_before: None,
        caret: TextCaret::default(),
        text_undo: TextUndo::default(),
        selected: None,
        cursor: (0, 0),
        space: false,
        marker: s.annotate.highlight,
    };

    // Size the window to the image, within 85% of the monitor work area.
    #[cfg(windows)]
    let (cx, cy) = {
        let mut p = POINT::default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p);
        }
        (p.x, p.y)
    };
    #[cfg(not(windows))]
    let (cx, cy) = crate::commands::cursor();
    let mons = snapit_capture::monitors();
    let mon = snapit_capture::monitor_at(&mons, cx, cy).cloned();
    let (work, sc) = mon.map(|m| (m.work, m.scale())).unwrap_or((Rect::new(0, 0, 1280, 800), 1.0));
    let chrome_w = (70.0 * sc) as i32 + 16;
    let chrome_h = (90.0 * sc) as i32 + 40;
    let w = (iw + chrome_w).clamp((900.0 * sc) as i32, work.w * 85 / 100);
    let h = (ih + chrome_h).clamp((640.0 * sc) as i32, work.h * 85 / 100);
    let r = Rect::new(work.x + (work.w - w) / 2, work.y + (work.h - h) / 2, w, h);

    #[cfg(windows)]
    match super::create("SnapItEditor", WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW, "Snap It Editor", r, None, Box::new(ed)) {
        Ok(hwnd) => {
            Chrome::init(hwnd);
            EDITORS.with(|m| m.borrow_mut().insert(id, hwnd.0 as isize));
            super::show(hwnd, true);
        }
        Err(e) => crate::log(&format!("editor: {e}")),
    }
    #[cfg(target_os = "macos")]
    {
        let style = WindowStyle {
            class: "SnapItEditor",
            title: "Snap It Editor".into(),
            rect: r,
            resizable: true,
            minimizable: true,
            ..Default::default()
        };
        match mac::create_window(style, Box::new(ed)) {
            Ok(h) => {
                EDITORS.with(|m| m.borrow_mut().insert(id, h.0));
                mac::show(h, true);
            }
            Err(e) => crate::log(&format!("editor: {e}")),
        }
    }
}

/// Delivers an image to editor `id` (posted, so it never re-enters the editor's handler).
#[cfg(windows)]
pub fn insert(id: u64, image: Pixmap) {
    let Some(h) = EDITORS.with(|m| m.borrow().get(&id).copied()) else { return };
    let raw = Box::into_raw(Box::new(image));
    unsafe {
        if PostMessageW(Some(HWND(h as *mut _)), WM_EDITOR_INSERT, WPARAM(0), LPARAM(raw as isize)).is_err() {
            drop(Box::from_raw(raw));
        }
    }
}

#[cfg(target_os = "macos")]
thread_local! {
    static PENDING_INSERTS: RefCell<HashMap<u64, Vec<Pixmap>>> = RefCell::new(HashMap::new());
}

#[cfg(target_os = "macos")]
pub fn insert(id: u64, image: Pixmap) {
    let Some(h) = EDITORS.with(|m| m.borrow().get(&id).copied()) else { return };
    PENDING_INSERTS.with(|m| m.borrow_mut().entry(id).or_default().push(image));
    mac::dispatch_event(WinHandle(h), UiEvent::Command { id: CMD_EDITOR_INSERT });
}

fn palette_buttons() -> Vec<toolbar::Button<EBtn>> {
    use toolbar::{b, sep};
    let t = |x| EBtn::Tool(ETool::Ann(x));
    vec![
        b(t(Tool::Pointer), Icon::Pointer, "Select, move & resize  (V)"),
        sep(t(Tool::Rect), Icon::Rect, "Rectangle  (R)"),
        b(t(Tool::Ellipse), Icon::Ellipse, "Ellipse  (O)"),
        b(t(Tool::Line), Icon::Line, "Line  (L)"),
        b(t(Tool::Arrow), Icon::Arrow, "Arrow  (A)"),
        b(t(Tool::Pen), Icon::Pen, "Pen  (D)"),
        b(t(Tool::Highlight), Icon::Highlight, "Highlight  (H)"),
        b(t(Tool::Text), Icon::Text, "Text  (T)"),
        b(t(Tool::Balloon), Icon::Balloon, "Speech balloon  (K)"),
        b(t(Tool::Step), Icon::Step, "Step number  (N)"),
        b(t(Tool::Blur), Icon::Blur, "Blur  (B)"),
        b(t(Tool::Pixelate), Icon::Pixelate, "Pixelate  (X)"),
        b(t(Tool::Eraser), Icon::Eraser, "Smart eraser  (G)"),
        b(t(Tool::Magnify), Icon::Magnify, "Magnify  (M)"),
        b(t(Tool::Spotlight), Icon::Spotlight, "Spotlight: dim everything else  (S)"),
        b(EBtn::Stickers, Icon::Sticker, "Stickers  (I)"),
        b(EBtn::Image, Icon::Image, "Insert image…"),
        sep(EBtn::Tool(ETool::Crop), Icon::Crop, "Crop  (C)"),
        b(EBtn::Tool(ETool::CutOut), Icon::CutOut, "Cut out a strip  (U)"),
    ]
}

fn top_buttons() -> Vec<toolbar::Button<EBtn>> {
    use toolbar::{b, sep};
    vec![
        b(EBtn::Undo, Icon::Undo, "Undo  (Ctrl+Z)"),
        b(EBtn::Redo, Icon::Redo, "Redo  (Ctrl+Y)"),
        sep(EBtn::Effects, Icon::Effects, "Effects…"),
        b(EBtn::Fit, Icon::ZoomFit, "Fit to window  (Ctrl+0)"),
        sep(EBtn::Copy, Icon::Copy, "Copy  (Ctrl+C)"),
        b(EBtn::Save, Icon::Save, "Save  (Ctrl+S)"),
        b(EBtn::SaveAs, Icon::SaveAs, "Save as…  (Ctrl+Shift+S)"),
        b(EBtn::Pin, Icon::Pin, "Pin to screen  (P)"),
    ]
}

fn key_tool(k: u8) -> Option<ETool> {
    Some(match k {
        b'V' => ETool::Ann(Tool::Pointer),
        b'R' => ETool::Ann(Tool::Rect),
        b'O' => ETool::Ann(Tool::Ellipse),
        b'L' => ETool::Ann(Tool::Line),
        b'A' => ETool::Ann(Tool::Arrow),
        b'D' => ETool::Ann(Tool::Pen),
        b'H' => ETool::Ann(Tool::Highlight),
        b'T' => ETool::Ann(Tool::Text),
        b'K' => ETool::Ann(Tool::Balloon),
        b'N' => ETool::Ann(Tool::Step),
        b'B' => ETool::Ann(Tool::Blur),
        b'X' => ETool::Ann(Tool::Pixelate),
        b'G' => ETool::Ann(Tool::Eraser),
        b'M' => ETool::Ann(Tool::Magnify),
        b'S' => ETool::Ann(Tool::Spotlight),
        b'C' => ETool::Crop,
        b'U' => ETool::CutOut,
        _ => return None,
    })
}

// Effects menu ids.
const FX_BORDER: usize = 1;
const FX_SHADOW: usize = 2;
const FX_ROUND: usize = 3;
const FX_BEAUTIFY: usize = 10; // +preset index
const FX_RESIZE: usize = 20; // +index into RESIZE
const FX_ROT_CW: usize = 30;
const FX_ROT_CCW: usize = 31;
const FX_FLIP_H: usize = 32;
const FX_FLIP_V: usize = 33;
const RESIZE: [(f32, &str); 5] = [(0.25, "25%"), (0.5, "50%"), (0.75, "75%"), (1.5, "150%"), (2.0, "200%")];
const IMG_FILE: usize = 1;
const IMG_CLIP: usize = 2;
const IMG_SCREEN: usize = 3;
/// Extra top-bar height when the options strip wraps to its own row (unscaled).
const OPT_ROW_H: f32 = 36.0;

impl Editor {
    fn s(&self) -> f32 {
        self.scale
    }

    fn title_h(&self) -> i32 {
        self.chrome.height(self.s())
    }

    fn top_h(&self) -> i32 {
        self.title_h() + ((48.0 + if self.opts_row2 { OPT_ROW_H } else { 0.0 }) * self.s()) as i32
    }

    /// The tool whose options the strip shows: the selected item's, else the current tool's.
    fn opt_tool(&self) -> Option<Tool> {
        if let Some(t) = self.editing.or(self.selected).and_then(|i| self.items.get(i)).and_then(|it| it.tool()) {
            return Some(t);
        }
        match self.tool {
            ETool::Ann(t) => Some(t),
            _ => None,
        }
    }

    fn options_bar(&self) -> OptionsBar {
        let s = self.s();
        let ty = self.title_h() as f32;
        let (x, y) = if self.opts_row2 {
            (14.0 * s, ty + (48.0 + (OPT_ROW_H - 28.0) / 2.0 - 2.0) * s)
        } else {
            (self.top.rect().right() as f32 + 20.0 * s, self.top.y + (self.top.size().1 - 28.0 * s) / 2.0)
        };
        OptionsBar { x, y, scale: s, tool: self.opt_tool(), hover: self.opt_hover }
    }

    fn values(&self) -> Values {
        Values { style: self.style, opts: self.opts, marker: self.marker }
    }

    /// Whether the options strip fits beside the top toolbar for the widest tool.
    fn options_fit_inline(&self) -> bool {
        let s = self.s();
        let widest = [Tool::Rect, Tool::Magnify, Tool::Arrow]
            .into_iter()
            .map(|t| OptionsBar { x: 0.0, y: 0.0, scale: s, tool: Some(t), hover: None }.width())
            .fold(0.0, f32::max);
        self.top.rect().right() as f32 + 20.0 * s + widest + 12.0 * s <= self.client.0 as f32
    }

    fn status_h(&self) -> i32 {
        (24.0 * self.s()) as i32
    }

    fn canvas(&self) -> Rect {
        let left = self.palette.rect().right() + (6.0 * self.s()) as i32;
        Rect::new(left, self.top_h(), (self.client.0 - left).max(1), (self.client.1 - self.top_h() - self.status_h()).max(1))
    }

    fn layout(&mut self) {
        let s = self.s();
        self.top.scale = s;
        self.top.x = 8.0 * s;
        self.top.y = self.title_h() as f32 + 3.0 * s;
        self.opts_row2 = !self.options_fit_inline();
        // Shrink the tool palette if the window is too short for it.
        self.palette.vertical = true;
        self.palette.scale = s;
        let avail = (self.client.1 - self.top_h() - self.status_h()) as f32 - 8.0 * s;
        let need = self.palette.size().1;
        if need > avail && avail > 100.0 {
            self.palette.scale = s * avail / need;
        }
        self.palette.x = 6.0 * s;
        self.palette.y = self.top_h() as f32 + 2.0 * s;
        if self.fit {
            self.fit_view();
        }
    }

    fn fit_view(&mut self) {
        let c = self.canvas();
        let (iw, ih) = (self.base.width() as f32, self.base.height() as f32);
        let pad = 24.0 * self.s();
        self.zoom = ((c.w as f32 - pad) / iw).min((c.h as f32 - pad) / ih).clamp(0.02, 1.0);
        self.center();
    }

    fn center(&mut self) {
        let c = self.canvas();
        let (iw, ih) = (self.base.width() as f32 * self.zoom, self.base.height() as f32 * self.zoom);
        self.off = (((c.w as f32 - iw) / 2.0).round(), ((c.h as f32 - ih) / 2.0).round());
    }

    fn zoom_at(&mut self, factor: f32, x: i32, y: i32) {
        let c = self.canvas();
        let p = self.to_img(x, y);
        let z = (self.zoom * factor).clamp(0.02, 32.0);
        self.zoom = z;
        self.off = (x as f32 - c.x as f32 - p.x * z, y as f32 - c.y as f32 - p.y * z);
        self.fit = false;
    }

    fn to_img(&self, x: i32, y: i32) -> PointF {
        let c = self.canvas();
        PointF::new((x as f32 - c.x as f32 - self.off.0) / self.zoom, (y as f32 - c.y as f32 - self.off.1) / self.zoom)
    }

    fn to_screen(&self, p: PointF) -> (f32, f32) {
        let c = self.canvas();
        (c.x as f32 + self.off.0 + p.x * self.zoom, c.y as f32 + self.off.1 + p.y * self.zoom)
    }

    fn composite(&mut self) -> &Pixmap {
        if self.comp_dirty || self.comp.is_none() {
            let mut c = (*self.base).clone();
            ann::render(&mut c.as_mut(), &self.items, 0.0, 0.0);
            self.comp = Some(c);
            self.comp_dirty = false;
            self.version += 1;
        }
        self.comp.as_ref().expect("just built")
    }

    fn changed(&mut self) {
        self.comp_dirty = true;
        self.dirty = true;
    }

    fn undo_state(&self) -> Snapshot {
        (self.base.clone(), self.items.clone())
    }

    fn push_items(&mut self, before: Vec<Item>) {
        self.history.push((self.base.clone(), before));
    }

    #[cfg(windows)]
    fn owner(w: &Win) -> Owner { w.hwnd }
    #[cfg(not(windows))]
    fn owner(w: &Win) -> Owner { w.handle.0 }

    fn update_title(&self, hwnd: Owner) {
        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into());
        let t = format!("{}{} — Snap It Editor", name, if self.dirty { " •" } else { "" });
        #[cfg(windows)]
        unsafe {
            let _ = SetWindowTextW(hwnd, &HSTRING::from(t));
        }
        #[cfg(target_os = "macos")]
        mac::set_title(WinHandle(hwnd), &t);
    }

    // ---------- editing operations ----------

    /// One Ctrl+Z (or Ctrl+Y, `redo`) inside the text box being edited. False when the
    /// box has no step left, so the window's own undo / redo should run instead.
    fn text_step(&mut self, redo: bool) -> bool {
        let Some(it) = self.editing.and_then(|i| self.items.get_mut(i)) else { return false };
        let done = if redo { self.text_undo.redo(it, &mut self.caret) } else { self.text_undo.undo(it, &mut self.caret) };
        if done {
            self.comp_dirty = true;
        }
        done
    }

    fn commit_text(&mut self) {
        self.finish_text();
    }

    /// Finishes the text being typed. An empty text item is dropped; any change from
    /// before editing (including dropping a re-opened item) becomes one undo step.
    /// True when a new, still-empty item was dropped without adding a step, so that
    /// dropping it was the whole of an undo.
    fn finish_text(&mut self) -> bool {
        let Some(i) = self.editing.take() else { return false };
        self.text_undo = TextUndo::default();
        let before = self.edit_before.take();
        let mut dropped = false;
        if i < self.items.len() {
            let empty = self.items[i].text_mut().is_some_and(|t| t.trim().is_empty());
            if empty && matches!(self.items[i].shape, Shape::Text { .. }) {
                self.items.remove(i);
                dropped = true;
            }
        }
        self.comp_dirty = true;
        if let Some(b) = before.filter(|b| *b != self.items) {
            self.push_items(b);
            self.dirty = true;
            return false;
        }
        dropped
    }

    /// Reopens an existing text or balloon item for typing (double-click with the pointer),
    /// with the caret where it was clicked.
    fn edit_existing_text(&mut self, i: usize, p: PointF) -> bool {
        let Some(caret) = self.items.get(i).and_then(|it| it.caret_index_at(p)) else { return false };
        self.select(Some(i));
        self.selected = None;
        self.editing = Some(i);
        self.edit_before = Some(self.items.clone());
        self.caret = TextCaret::at(caret);
        self.comp_dirty = true;
        true
    }

    /// A press on the text being edited moves the caret there and starts a drag-select
    /// (Shift extends the selection, a double-click selects the word). False when it missed.
    fn click_in_edit(&mut self, p: PointF, dbl: bool) -> bool {
        let Some(it) = self.editing.and_then(|i| self.items.get(i)) else { return false };
        if !it.bounds().contains(p) {
            return false;
        }
        if let Some(c) = it.caret_index_at(p) {
            if dbl {
                let (a, b) = it.word_at(c);
                self.caret = TextCaret { caret: b, anchor: a };
            } else {
                self.caret.place(c, super::shift());
                self.drag = Drag::SelectText;
            }
        }
        true
    }

    fn undo(&mut self) {
        // While typing, step back inside the text box first.
        if self.text_step(false) {
            return;
        }
        // Closing a new, empty text box is this undo; don't also undo the step before it.
        if self.finish_text() {
            return;
        }
        if let Some((b, i)) = self.history.undo(self.undo_state()) {
            self.base = b;
            self.items = i;
            self.selected = None;
            self.changed();
            self.layout();
        }
    }

    fn redo(&mut self) {
        if self.text_step(true) {
            return;
        }
        self.commit_text();
        if let Some((b, i)) = self.history.redo(self.undo_state()) {
            self.base = b;
            self.items = i;
            self.selected = None;
            self.changed();
            self.layout();
        }
    }

    /// Replaces the base image (crop, effects…), recording undo.
    fn set_base(&mut self, img: Pixmap, items: Vec<Item>) {
        self.history.push(self.undo_state());
        self.base = Rc::new(img);
        self.items = items;
        self.selected = None;
        self.changed();
        self.fit = true;
        self.layout();
    }

    fn flattened(&mut self) -> Pixmap {
        self.commit_text();
        self.composite().clone()
    }

    fn apply_crop(&mut self, a: PointF, b: PointF) {
        let r = Bx::new(a, b).to_rect().intersect(Rect::new(0, 0, self.base.width() as i32, self.base.height() as i32));
        let Some(r) = r.filter(|r| r.w > 2 && r.h > 2) else { return };
        if let Some(img) = snapit_gfx::crop(&self.base, r) {
            let mut items = self.items.clone();
            items.iter_mut().for_each(|i| i.translate(-r.x as f32, -r.y as f32));
            self.set_base(img, items);
        }
    }

    fn apply_cut(&mut self, a: PointF, b: PointF) {
        let vertical_band = (b.x - a.x).abs() >= (b.y - a.y).abs();
        let (lo, hi) = if vertical_band { (a.x.min(b.x), a.x.max(b.x)) } else { (a.y.min(b.y), a.y.max(b.y)) };
        let (lo, hi) = (lo.max(0.0) as u32, hi.max(0.0) as u32);
        if hi <= lo + 1 {
            return;
        }
        if let Some(img) = effects::cut_out(&self.base, lo, hi, vertical_band) {
            let cut = (hi - lo) as f32;
            let mut items = self.items.clone();
            for it in &mut items {
                let bnd = it.bounds();
                let start = if vertical_band { bnd.x0 } else { bnd.y0 };
                if start >= hi as f32 {
                    if vertical_band {
                        it.translate(-cut, 0.0)
                    } else {
                        it.translate(0.0, -cut)
                    }
                }
            }
            self.set_base(img, items);
        }
    }

    fn effect(&mut self, id: usize) {
        let flat = self.flattened();
        let s = app::settings();
        let out = match id {
            FX_BORDER => effects::border(&flat, (self.style.width * 2.0).max(2.0) as u32, self.style.color),
            FX_SHADOW => effects::drop_shadow(&flat, 12),
            FX_ROUND => effects::round_corners(&flat, 16.0),
            FX_ROT_CW => effects::rotate90(&flat, true),
            FX_ROT_CCW => effects::rotate90(&flat, false),
            FX_FLIP_H => Some(effects::flip(&flat, true)),
            FX_FLIP_V => Some(effects::flip(&flat, false)),
            i if (FX_BEAUTIFY..FX_BEAUTIFY + BEAUTIFY_PRESETS.len()).contains(&i) => {
                let mut b = BEAUTIFY_PRESETS[i - FX_BEAUTIFY];
                b.padding = s.beautify.padding;
                b.radius = s.beautify.radius;
                b.shadow = s.beautify.shadow;
                effects::beautify(&flat, &b)
            }
            i if (FX_RESIZE..FX_RESIZE + RESIZE.len()).contains(&i) => {
                let f = RESIZE[i - FX_RESIZE].0;
                let (w, h) = ((flat.width() as f32 * f).round() as u32, (flat.height() as f32 * f).round() as u32);
                effects::resize(&flat, w.max(1), h.max(1))
            }
            _ => None,
        };
        if let Some(img) = out {
            self.set_base(img, Vec::new());
        }
    }

    /// True while the editor still shows its untouched blank canvas.
    fn is_blank(&self) -> bool {
        self.items.is_empty() && self.editing.is_none() && self.blank.as_ref().is_some_and(|b| Rc::ptr_eq(b, &self.base))
    }

    /// Adds an image from the clipboard, a file or the screen. On a blank canvas the image
    /// becomes the canvas (same size); otherwise it is inserted as a movable item.
    /// `path` is the file it came from: on a blank canvas that makes Save write back to it.
    fn place_image(&mut self, img: Pixmap, path: Option<PathBuf>) {
        if !self.is_blank() {
            return self.insert_image(img);
        }
        let opened_file = path.is_some();
        self.set_base(img, Vec::new());
        if opened_file {
            // Opening a file is not an unsaved change (undo still returns to the blank canvas).
            self.path = path;
            self.dirty = false;
        }
    }

    /// Ctrl+O: opens an image file here if the canvas is blank, else in a new editor window.
    fn open_file(&mut self, hwnd: Owner) {
        let Some(p) = dialogs::open_image(Some(hwnd)) else { return };
        match io::load(&p) {
            Ok(img) if self.is_blank() => self.place_image(img, Some(p)),
            Ok(image) => app::post(Command::OpenEditor { image, path: Some(p) }),
            Err(e) => dialogs::info(Some(hwnd), "Snap It", &format!("Could not open the image.\n{e}")),
        }
    }

    fn insert_image(&mut self, img: Pixmap) {
        self.commit_text();
        let (bw, bh) = (self.base.width() as f32, self.base.height() as f32);
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let k = (bw * 0.6 / iw).min(bh * 0.6 / ih).min(1.0);
        let (w, h) = (iw * k, ih * k);
        let c = self.canvas();
        let mid = self.to_img(c.x + c.w / 2, c.y + c.h / 2);
        let (cx, cy) = (mid.x.clamp(w / 2.0, (bw - w / 2.0).max(w / 2.0)), mid.y.clamp(h / 2.0, (bh - h / 2.0).max(h / 2.0)));
        let r = Bx { x0: cx - w / 2.0, y0: cy - h / 2.0, x1: cx + w / 2.0, y1: cy + h / 2.0 };
        let before = self.items.clone();
        self.items.push(Item { shape: Shape::Image { r, img: Arc::new(img) }, style: self.style });
        self.push_items(before);
        self.selected = Some(self.items.len() - 1);
        self.tool = ETool::Ann(Tool::Pointer);
        self.changed();
    }

    fn save_to(&mut self, path: PathBuf) -> bool {
        let img = self.flattened();
        let s = app::settings();
        let fmt = io::Format::from_path(&path).unwrap_or(s.format);
        match io::save(&img, &path, fmt, s.jpeg_quality) {
            Ok(()) => {
                let e = crate::history::Entry::new(path.clone(), img.width(), img.height(), "editor");
                let _ = crate::history::append(&crate::paths::history_file(), &e);
                app::with(|st| st.last_saved = Some(path.clone()));
                self.path = Some(path);
                self.dirty = false;
                true
            }
            Err(e) => {
                dialogs::info(None, "Snap It", &format!("Could not save.\n{e}"));
                false
            }
        }
    }

    fn save(&mut self, hwnd: Owner) -> bool {
        if let Some(p) = self.path.clone().filter(|p| io::Format::from_path(p).is_some()) {
            return self.save_to(p);
        }
        let s = app::settings();
        let img = self.composite();
        let name = crate::naming::expand(
            &s.filename_pattern,
            &crate::naming::Vars { stamp: crate::naming::Stamp::now(), width: img.width(), height: img.height(), title: "Edited" },
        );
        let path = crate::naming::unique_path(&s.save_dir(), &name, s.format.ext());
        let ok = self.save_to(path.clone());
        if ok {
            app::post(Command::Notify { title: "Saved".into(), body: path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default() });
        }
        self.update_title(hwnd);
        ok
    }

    fn save_as(&mut self, hwnd: Owner) -> bool {
        let s = app::settings();
        let suggested = self.path.clone().unwrap_or_else(|| s.save_dir().join(format!("Snap.{}", s.format.ext())));
        let ok = match dialogs::save_image(Some(hwnd), &suggested) {
            Some(p) => self.save_to(p),
            None => false,
        };
        self.update_title(hwnd);
        ok
    }

    #[cfg(windows)]
    fn popup_menu(&self, hwnd: Owner, at: Rect, build: impl FnOnce(windows::Win32::UI::WindowsAndMessaging::HMENU)) -> usize {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return 0 };
            build(menu);
            let mut p = POINT { x: at.x, y: at.bottom() };
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut p);
            let r = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, hwnd, None);
            let _ = DestroyMenu(menu);
            r.0 as usize
        }
    }

    #[cfg(windows)]
    fn effects_menu(&mut self, hwnd: Owner) {
        let at = self.top.button_bounds(EBtn::Effects).unwrap_or_default();
        let add = |m, id: usize, s: &str| unsafe {
            let _ = AppendMenuW(m, MF_STRING, id, &HSTRING::from(s));
        };
        let id = self.popup_menu(hwnd, at, |m| unsafe {
            if let Ok(b) = CreatePopupMenu() {
                for (i, name) in ["Indigo → pink", "Teal → blue", "Sunset", "Graphite"].iter().enumerate() {
                    add(b, FX_BEAUTIFY + i, name);
                }
                let _ = AppendMenuW(m, MF_POPUP, b.0 as usize, &HSTRING::from("Beautify"));
            }
            add(m, FX_BORDER, "Add border (current colour)");
            add(m, FX_SHADOW, "Drop shadow");
            add(m, FX_ROUND, "Rounded corners");
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            if let Ok(r) = CreatePopupMenu() {
                for (i, (_, name)) in RESIZE.iter().enumerate() {
                    add(r, FX_RESIZE + i, name);
                }
                let _ = AppendMenuW(m, MF_POPUP, r.0 as usize, &HSTRING::from("Resize"));
            }
            add(m, FX_ROT_CW, "Rotate right");
            add(m, FX_ROT_CCW, "Rotate left");
            add(m, FX_FLIP_H, "Flip horizontal");
            add(m, FX_FLIP_V, "Flip vertical");
        });
        if id != 0 {
            self.effect(id);
        }
    }

    #[cfg(target_os = "macos")]
    fn effects_menu(&mut self, _hwnd: Owner) {
        let mut items = vec![
            (FX_BEAUTIFY, "Beautify: Indigo → pink"),
            (FX_BEAUTIFY + 1, "Beautify: Teal → blue"),
            (FX_BEAUTIFY + 2, "Beautify: Sunset"),
            (FX_BEAUTIFY + 3, "Beautify: Graphite"),
            (0, "---"),
            (FX_BORDER, "Add border (current colour)"),
            (FX_SHADOW, "Drop shadow"),
            (FX_ROUND, "Rounded corners"),
            (0, "---"),
        ];
        for (i, (_, name)) in RESIZE.iter().enumerate() {
            items.push((FX_RESIZE + i, *name));
        }
        items.extend([
            (0, "---"),
            (FX_ROT_CW, "Rotate right"),
            (FX_ROT_CCW, "Rotate left"),
            (FX_FLIP_H, "Flip horizontal"),
            (FX_FLIP_V, "Flip vertical"),
        ]);
        let id = mac_popup_menu(&items);
        if id != 0 {
            self.effect(id);
        }
    }

    #[cfg(windows)]
    fn image_menu(&mut self, hwnd: Owner) {
        let at = self.palette.button_bounds(EBtn::Image).unwrap_or_default();
        let id = self.popup_menu(hwnd, Rect::new(at.right(), at.y - at.h, 0, at.h), |m| unsafe {
            let _ = AppendMenuW(m, MF_STRING, IMG_FILE, &HSTRING::from("From file…"));
            let _ = AppendMenuW(m, MF_STRING, IMG_CLIP, &HSTRING::from("From clipboard"));
            let _ = AppendMenuW(m, MF_STRING, IMG_SCREEN, &HSTRING::from("From screen…"));
        });
        self.apply_image_menu(hwnd, id);
    }

    #[cfg(target_os = "macos")]
    fn image_menu(&mut self, hwnd: Owner) {
        let id = mac_popup_menu(&[
            (IMG_FILE, "From file…"),
            (IMG_CLIP, "From clipboard"),
            (IMG_SCREEN, "From screen…"),
        ]);
        self.apply_image_menu(hwnd, id);
    }

    fn apply_image_menu(&mut self, hwnd: Owner, id: usize) {
        match id {
            IMG_FILE => {
                if let Some(p) = dialogs::open_image(Some(hwnd)) {
                    match io::load(&p) {
                        Ok(img) => self.place_image(img, Some(p)),
                        Err(e) => dialogs::info(Some(hwnd), "Snap It", &e),
                    }
                }
            }
            IMG_CLIP => match crate::clipboard::get_image() {
                Some(img) => self.place_image(img, None),
                None => dialogs::info(Some(hwnd), "Snap It", "The clipboard doesn't contain an image."),
            },
            IMG_SCREEN => crate::ui::overlay::open(crate::ui::overlay::Mode::PickForEditor(self.id)),
            _ => {}
        }
    }

    fn on_button(&mut self, w: &mut Win, b: EBtn) {
        match b {
            EBtn::Tool(t) => {
                self.commit_text();
                self.tool = t;
                self.selected = None;
                self.popup = Popup::None;
            }
            EBtn::Stickers => {
                self.popup = if self.popup == Popup::Stickers { Popup::None } else { Popup::Stickers };
                self.tool = ETool::Ann(Tool::Sticker(self.sticker));
            }
            EBtn::Image => self.image_menu(Self::owner(w)),
            EBtn::Undo => self.undo(),
            EBtn::Redo => self.redo(),
            EBtn::Effects => self.effects_menu(Self::owner(w)),
            EBtn::Fit => {
                self.fit = true;
                self.fit_view();
            }
            EBtn::Copy => {
                let img = self.flattened();
                match crate::clipboard::set_image(&img) {
                    Ok(()) => app::post(Command::Notify { title: "Copied to clipboard".into(), body: format!("{} × {}", img.width(), img.height()) }),
                    Err(e) => dialogs::info(Some(Self::owner(w)), "Snap It", &e),
                }
            }
            EBtn::Save => {
                self.save(Self::owner(w));
            }
            EBtn::SaveAs => {
                self.save_as(Self::owner(w));
            }
            EBtn::Pin => {
                let img = self.flattened();
                app::post(Command::Pin { image: img, at: None });
            }
        }
        self.update_title(Self::owner(w));
    }

    fn color_popup(&self, o: Opt) -> ColorPopup {
        let r = self.options_bar().swatch_rect(o).unwrap_or_default();
        let v = self.values();
        ColorPopup {
            x: (r.x as f32 - 8.0 * self.s()).max(0.0),
            y: r.bottom() as f32 + 4.0 * self.s(),
            scale: self.s(),
            palette: app::settings().annotate.palette.clone(),
            allow_none: matches!(o, Opt::FillColor | Opt::Outline),
            none_label: if o == Opt::Outline { "No outline" } else { "No fill" },
            current: v.swatch(o),
        }
    }

    fn sticker_popup(&self) -> StickerPopup {
        let r = self.palette.button_bounds(EBtn::Stickers).unwrap_or_default();
        StickerPopup { x: r.right() as f32 + 8.0, y: r.y as f32, scale: self.s() }
    }

    fn popup_rect(&self) -> Option<Rect> {
        match self.popup {
            Popup::None => None,
            Popup::Color(o) => Some(self.color_popup(o).rect()),
            Popup::Stickers => Some(self.sticker_popup().rect()),
        }
    }

    /// The style a new item of `tool` gets from the current options.
    fn item_style(&self, tool: Tool) -> Style {
        self.values().item_style(tool)
    }

    /// Options that live in the shape rather than the style.
    fn finish_new_item(&self, it: &mut Item) {
        self.values().finish_new_item(it)
    }

    fn put_values(&mut self, v: Values) {
        self.style = v.style;
        self.opts = v.opts;
        self.marker = v.marker;
    }

    /// Selecting an item shows its options (as ShareX does), so editing them restyles it.
    fn load_from_item(&mut self, i: usize) {
        let Some(it) = self.items.get(i) else { return };
        let mut v = self.values();
        v.load_from_item(it);
        self.put_values(v);
    }

    /// Picks up options changed elsewhere (quick edit or another editor window).
    fn reload_saved_options(&mut self) {
        if self.editing.or(self.selected).is_some() {
            return;
        }
        let mut v = self.values();
        v.take_saved(&app::settings().annotate);
        self.put_values(v);
    }

    fn select(&mut self, i: Option<usize>) {
        self.selected = i;
        if let Some(i) = i {
            self.load_from_item(i);
        }
    }

    /// Stores new option values, remembers them, and restyles the selected item.
    fn set_values(&mut self, v: Values, changed: Opt) {
        if v == self.values() {
            return;
        }
        self.put_values(v);
        v.save();
        let Some(i) = self.editing.or(self.selected).filter(|&i| i < self.items.len()) else { return };
        let before = self.items.clone();
        v.apply_to_item(changed, &mut self.items[i]);
        if self.items != before {
            if self.editing.is_none() {
                self.push_items(before);
            }
            self.changed();
        }
    }

    fn on_option(&mut self, w: &mut Win, h: OptHit) {
        let Some(tool) = self.opt_tool() else { return };
        let mut v = self.values();
        match h {
            OptHit::Swatch(o) => {
                self.popup = if self.popup == Popup::Color(o) { Popup::None } else { Popup::Color(o) };
                return;
            }
            OptHit::Step(o, d) => {
                v.step(o, d, tool);
                self.set_values(v, o);
            }
            OptHit::Choice(o, i) => {
                v.choose(o, i);
                self.set_values(v, o);
            }
            OptHit::Toggle(o) => {
                v.toggle(o);
                self.set_values(v, o);
            }
        }
        self.update_title(Self::owner(w));
    }

    fn on_color(&mut self, w: &mut Win, o: Opt, h: ColorHit) {
        self.popup = Popup::None;
        let mut v = self.values();
        let c = match h {
            ColorHit::Color(c) => Some(c),
            ColorHit::None => None,
            ColorHit::Custom => match dialogs::choose_color(Self::owner(w), v.swatch(o).unwrap_or(Rgba::WHITE)) {
                Some(c) => Some(c),
                None => return,
            },
        };
        v.set_swatch(o, c);
        self.set_values(v, o);
        self.update_title(Self::owner(w));
    }

    /// Corner handles (screen space) of the selected box-shaped item.
    fn item_handles(&self) -> Option<[(f32, f32); 4]> {
        let b = self.items.get(self.selected?)?.boxed()?;
        let a = self.to_screen(PointF::new(b.x0, b.y0));
        let c = self.to_screen(PointF::new(b.x1, b.y1));
        Some([(a.0, a.1), (c.0, a.1), (c.0, c.1), (a.0, c.1)])
    }

    fn handle_at(&self, x: i32, y: i32) -> Option<usize> {
        let tol = 7.0 * self.s();
        self.item_handles()?.iter().position(|(hx, hy)| (x as f32 - hx).abs() <= tol && (y as f32 - hy).abs() <= tol)
    }

    // ---------- input ----------

    fn mouse_down(&mut self, w: &mut Win, x: i32, y: i32, dbl: bool) {
        if let Some(pr) = self.popup_rect() {
            if pr.contains(x, y) {
                match self.popup {
                    Popup::Color(o) => {
                        if let Some(h) = self.color_popup(o).hit(x, y) {
                            self.on_color(w, o, h);
                        }
                    }
                    Popup::Stickers => {
                        if let Some(k) = self.sticker_popup().hit(x, y) {
                            self.sticker = k;
                            self.tool = ETool::Ann(Tool::Sticker(k));
                            self.popup = Popup::None;
                        }
                    }
                    Popup::None => {}
                }
                return;
            }
            let was = self.popup;
            self.popup = Popup::None;
            // A click on the swatch that opened the popup just closes it.
            if let (Popup::Color(o), Some(OptHit::Swatch(o2))) = (was, self.options_bar().hit(x, y)) {
                if o == o2 {
                    return;
                }
            }
        }
        if let Some(h) = self.options_bar().hit(x, y) {
            return self.on_option(w, h);
        }
        if let Some(b) = self.top.hit(x, y).or_else(|| self.palette.hit(x, y)) {
            return self.on_button(w, b);
        }
        if !self.canvas().contains(x, y) {
            return;
        }
        #[cfg(windows)]
        unsafe {
            SetCapture(w.hwnd);
        }
        if self.space {
            self.drag = Drag::Pan { start: (x, y), off0: self.off };
            return;
        }
        if self.click_in_edit(self.to_img(x, y), dbl) {
            return;
        }
        if dbl && self.tool == ETool::Ann(Tool::Pointer) {
            self.commit_text();
            let p = self.to_img(x, y);
            if let Some(i) = ann::hit_test(&self.items, p) {
                if self.edit_existing_text(i, p) {
                    return;
                }
            }
        }
        self.commit_text();
        let p = self.to_img(x, y);
        match self.tool {
            ETool::Crop => self.drag = Drag::Crop { a: p, b: p },
            ETool::CutOut => self.drag = Drag::Cut { a: p, b: p },
            ETool::Ann(Tool::Pointer) => {
                if let (Some(c), Some(i)) = (self.handle_at(x, y), self.selected) {
                    self.drag = Drag::ResizeItem { idx: i, corner: c, before: self.items.clone() };
                } else if let Some(i) = ann::hit_test(&self.items, p) {
                    self.select(Some(i));
                    self.drag = Drag::MoveItem { idx: i, last: p, before: self.items.clone() };
                } else {
                    self.selected = None;
                    self.drag = Drag::Pan { start: (x, y), off0: self.off };
                }
            }
            ETool::Ann(tool) => {
                let sample = pixel_at(&self.base, p.x as i32, p.y as i32).unwrap_or(Rgba::WHITE);
                if let Some(mut item) = Item::begin(tool, p, self.item_style(tool), &self.items, sample) {
                    self.finish_new_item(&mut item);
                    let before = self.items.clone();
                    self.items.push(item);
                    self.selected = None;
                    self.comp_dirty = true;
                    match tool {
                        Tool::Text => {
                            self.editing = Some(self.items.len() - 1);
                            self.edit_before = Some(before);
                            self.caret = TextCaret::at(0);
                        }
                        Tool::Step => {
                            self.push_items(before);
                            self.dirty = true;
                        }
                        _ => self.drag = Drag::Draw { start: p, before },
                    }
                }
            }
        }
    }

    fn mouse_move(&mut self, x: i32, y: i32) {
        self.cursor = (x, y);
        self.top.set_hover(x, y);
        self.palette.set_hover(x, y);
        self.opt_hover = matches!(self.drag, Drag::None).then_some((x, y));
        let p = self.to_img(x, y);
        let shift = super::shift();
        match &mut self.drag {
            Drag::None => {}
            Drag::SelectText => {
                if let Some(c) = self.editing.and_then(|i| self.items.get(i)).and_then(|it| it.caret_index_at(p)) {
                    self.caret.place(c, true);
                }
            }
            Drag::Pan { start, off0 } => {
                self.off = (off0.0 + (x - start.0) as f32, off0.1 + (y - start.1) as f32);
                self.fit = false;
            }
            Drag::Draw { start, .. } => {
                let s = *start;
                if let Some(it) = self.items.last_mut() {
                    it.drag(s, p, shift);
                    self.comp_dirty = true;
                }
            }
            Drag::MoveItem { idx, last, .. } => {
                if let Some(it) = self.items.get_mut(*idx) {
                    it.translate(p.x - last.x, p.y - last.y);
                    *last = p;
                    self.comp_dirty = true;
                }
            }
            Drag::ResizeItem { idx, corner, .. } => {
                let c = *corner;
                if let Some(b) = self.items.get_mut(*idx).and_then(|i| i.boxed_mut()) {
                    let n = b.norm();
                    let (mut x0, mut y0, mut x1, mut y1) = (n.x0, n.y0, n.x1, n.y1);
                    match c {
                        0 => (x0, y0) = (p.x, p.y),
                        1 => (x1, y0) = (p.x, p.y),
                        2 => (x1, y1) = (p.x, p.y),
                        _ => (x0, y1) = (p.x, p.y),
                    }
                    if shift {
                        // Keep aspect ratio.
                        let ar = n.w() / n.h().max(1.0);
                        let w = (x1 - x0).abs().max(4.0);
                        let h = w / ar;
                        if c == 0 || c == 1 {
                            y0 = y1 - h * (y1 - y0).signum().max(1.0);
                        } else {
                            y1 = y0 + h;
                        }
                    }
                    *b = Bx { x0, y0, x1, y1 };
                    self.comp_dirty = true;
                }
            }
            Drag::Crop { b, .. } | Drag::Cut { b, .. } => *b = p,
        }
    }

    fn mouse_up(&mut self, _w: &mut Win) {
        #[cfg(windows)]
        unsafe {
            let _ = ReleaseCapture();
        }
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Draw { before, .. } => {
                let last = self.items.last().cloned();
                match last {
                    Some(it) if matches!(it.shape, Shape::Balloon { .. }) => {
                        if it.bounds().w() < 12.0 {
                            let p = match it.shape {
                                Shape::Balloon { r, .. } => PointF::new(r.x0, r.y0),
                                _ => PointF::default(),
                            };
                            if let Some(l) = self.items.last_mut() {
                                l.drag(p, p.offset(180.0, 60.0), false);
                            }
                        }
                        self.editing = Some(self.items.len() - 1);
                        self.edit_before = Some(before);
                        self.caret = TextCaret::at(0);
                    }
                    Some(it) if it.is_degenerate() => {
                        self.items.pop();
                    }
                    Some(_) => {
                        self.push_items(before);
                        self.dirty = true;
                    }
                    None => {}
                }
                self.comp_dirty = true;
            }
            Drag::MoveItem { before, .. } | Drag::ResizeItem { before, .. } => {
                if before != self.items {
                    self.push_items(before);
                    self.dirty = true;
                }
            }
            Drag::Crop { a, b } => self.apply_crop(a, b),
            Drag::Cut { a, b } => self.apply_cut(a, b),
            _ => {}
        }
        self.hq = None; // recompute the high-quality view now that interaction stopped
    }

    fn key_down(&mut self, w: &mut Win, vk: u16) {
        let ctrl = super::ctrl();
        let shift = super::shift();
        if self.editing.is_some() {
            if ctrl && matches!(vk, 0x5A | 0x59) {
                // Falls through to undo / redo, which step through the box's own
                // history first.
            } else {
                if vk == 0x1B {
                    self.commit_text();
                } else if let Some(it) = self.editing.and_then(|i| self.items.get_mut(i)) {
                    if self.caret.key_down(it, &mut self.text_undo, vk, ctrl, shift) {
                        self.comp_dirty = true;
                    }
                }
                return;
            }
        }
        match vk {
            0x20 => self.space = true,
            0x1B => {
                if self.popup != Popup::None {
                    self.popup = Popup::None;
                } else {
                    self.selected = None;
                }
            }
            0x5A if ctrl => {
                if shift {
                    self.redo()
                } else {
                    self.undo()
                }
            }
            0x59 if ctrl => self.redo(),
            0x43 if ctrl => self.on_button(w, EBtn::Copy),
            0x53 if ctrl => self.on_button(w, if shift { EBtn::SaveAs } else { EBtn::Save }),
            0x56 if ctrl => {
                if let Some(img) = crate::clipboard::get_image() {
                    self.place_image(img, None);
                }
            }
            0x4F if ctrl => self.open_file(Self::owner(w)),
            0x30 if ctrl => {
                self.fit = true;
                self.fit_view();
            }
            0x31 if ctrl => {
                self.zoom = 1.0;
                self.fit = false;
                self.center();
            }
            0xBB | 0x6B if ctrl => {
                let c = self.canvas();
                self.zoom_at(1.25, c.x + c.w / 2, c.y + c.h / 2);
            }
            0xBD | 0x6D if ctrl => {
                let c = self.canvas();
                self.zoom_at(0.8, c.x + c.w / 2, c.y + c.h / 2);
            }
            0x2E => {
                if let Some(i) = self.selected.take().filter(|&i| i < self.items.len()) {
                    let before = self.items.clone();
                    self.items.remove(i);
                    self.push_items(before);
                    self.changed();
                }
            }
            _ if !ctrl => {
                let k = vk as u8;
                if k == b'P' {
                    self.on_button(w, EBtn::Pin);
                } else if k == b'I' {
                    self.tool = ETool::Ann(Tool::Sticker(self.sticker));
                    self.popup = Popup::Stickers;
                } else if let Some(t) = key_tool(k) {
                    self.tool = t;
                    self.selected = None;
                }
            }
            _ => {}
        }
        self.update_title(Self::owner(w));
    }

    fn char_input(&mut self, c: u32) {
        let Some(i) = self.editing else { return };
        let Some(it) = self.items.get_mut(i) else { return };
        match self.caret.char_input(it, &mut self.text_undo, c) {
            Typed::Edited => self.comp_dirty = true,
            Typed::Commit => self.commit_text(),
            Typed::Ignored => {}
        }
    }

    #[cfg(windows)]
    fn cursor_shape(&self) -> windows::core::PCWSTR {
        let (x, y) = self.cursor;
        if !self.canvas().contains(x, y) || self.popup_rect().is_some_and(|r| r.contains(x, y)) {
            return IDC_ARROW;
        }
        if self.space || matches!(self.drag, Drag::Pan { .. }) {
            return IDC_HAND;
        }
        match self.tool {
            ETool::Ann(Tool::Pointer) => {
                if let Some(h) = self.handle_at(x, y) {
                    return if h % 2 == 0 { IDC_SIZENWSE } else { IDC_SIZENESW };
                }
                if ann::hit_test(&self.items, self.to_img(x, y)).is_some() {
                    IDC_SIZEALL
                } else {
                    IDC_HAND
                }
            }
            ETool::Ann(Tool::Text) => IDC_IBEAM,
            _ => IDC_CROSS,
        }
    }

    // ---------- drawing ----------

    fn render(&mut self, hwnd: Owner) {
        let (cw, ch) = (self.client.0.max(1) as u32, self.client.1.max(1) as u32);
        Backbuffer::ensure(&mut self.bb, cw, ch);
        let interacting = !matches!(self.drag, Drag::None);
        let zoom = self.zoom;
        let _ = self.composite();
        // High-quality downscaled view when zoomed out and idle.
        if zoom < 0.999 && !interacting && self.hq.as_ref().is_none_or(|(z, v, _)| *z != zoom || *v != self.version) {
            let c = self.comp.as_ref().expect("built");
            let (w, h) = ((c.width() as f32 * zoom).round().max(1.0) as u32, (c.height() as f32 * zoom).round().max(1.0) as u32);
            self.hq = effects::resize(c, w, h).map(|p| (zoom, self.version, p));
        }
        let Some(mut bb) = self.bb.take() else { return };
        {
            let mut pm = bb.pixmap();
            self.draw(&mut pm, hwnd, interacting);
        }
        self.bb = Some(bb);
    }

    fn draw(&mut self, pm: &mut PixmapMut, hwnd: Owner, interacting: bool) {
        let t = self.theme;
        let t = &t;
        let s = self.s();
        let id = Transform::identity();
        pm.fill(t.bg.color());
        let c = self.canvas();
        let comp = self.comp.as_ref().expect("composite built");
        let (iw, ih) = (comp.width() as f32 * self.zoom, comp.height() as f32 * self.zoom);
        let (ix, iy) = (c.x as f32 + self.off.0, c.y as f32 + self.off.1);

        // Soft studio elevation shadow behind the image.
        if let Some(sh) = snapit_gfx::effects::rounded_rect(ix - 2.0, iy + 4.0 * s, iw + 4.0, ih + 4.0, 4.0) {
            pm.fill_path(&sh, &t.shadow.paint(), FillRule::Winding, id, None);
        }

        // Checkerboard under the image (shows transparency).
        if let Some(r) = snapit_gfx::tiny_skia::Rect::from_xywh(ix, iy, iw, ih) {
            if let Some(mut chk) = Pixmap::new(16, 16) {
                chk.fill(Rgba::rgb(255, 255, 255).color());
                for (x, y) in [(0, 0), (8, 8)] {
                    if let Some(sq) = snapit_gfx::tiny_skia::Rect::from_xywh(x as f32, y as f32, 8.0, 8.0) {
                        chk.fill_rect(sq, &Rgba::rgb(222, 222, 226).paint(), id, None);
                    }
                }
                let paint = Paint { shader: Pattern::new(chk.as_ref(), SpreadMode::Repeat, FilterQuality::Nearest, 1.0, Transform::from_translate(ix, iy)), ..Default::default() };
                pm.fill_rect(r, &paint, id, None);
            }
            // Image.
            if (self.zoom - 1.0).abs() < 1e-3 && ix.fract() == 0.0 && iy.fract() == 0.0 {
                // 1:1 fast path; clip to the canvas.
                if let Some(vis) = Rect::new(ix as i32, iy as i32, comp.width() as i32, comp.height() as i32).intersect(c) {
                    blit_rect(pm, comp, vis.offset(-(ix as i32), -(iy as i32)), vis.x, vis.y);
                }
            } else if let (false, Some((_, v, hq))) = (interacting, &self.hq) {
                if *v == self.version {
                    pm.draw_pixmap(ix.round() as i32, iy.round() as i32, hq.as_ref(), &PixmapPaint::default(), id, None);
                }
            } else {
                let q = if self.zoom >= 2.0 { FilterQuality::Nearest } else { FilterQuality::Bilinear };
                let paint = PixmapPaint { quality: q, ..Default::default() };
                pm.draw_pixmap(0, 0, comp.as_ref(), &paint, Transform::from_row(self.zoom, 0.0, 0.0, self.zoom, ix, iy), None);
            }
        }

        // Selection outline and resize handles.
        if let Some(it) = self.selected.and_then(|i| self.items.get(i)) {
            let b = it.outline();
            let (x0, y0) = self.to_screen(PointF::new(b.x0, b.y0));
            let (x1, y1) = self.to_screen(PointF::new(b.x1, b.y1));
            if let Some(p) = snapit_gfx::tiny_skia::Rect::from_ltrb(x0, y0, x1, y1).map(PathBuilder::from_rect) {
                let dash = Stroke { width: 1.0 * s, dash: StrokeDash::new(vec![4.0 * s, 3.0 * s], 0.0), ..Default::default() };
                pm.stroke_path(&p, &t.accent.paint(), &dash, id, None);
            }
            if let Some(hs) = self.item_handles() {
                for (hx, hy) in hs {
                    let r = 4.5 * s;
                    if let Some(p) = PathBuilder::from_circle(hx, hy, r) {
                        pm.fill_path(&p, &Rgba::WHITE.paint(), FillRule::Winding, id, None);
                        pm.stroke_path(&p, &t.accent.paint(), &Stroke { width: 1.5, ..Default::default() }, id, None);
                    }
                }
            }
        }
        if let Some(it) = self.editing.and_then(|i| self.items.get(i)) {
            let b = it.bounds();
            let (x0, y0) = self.to_screen(PointF::new(b.x0, b.y0));
            let (x1, y1) = self.to_screen(PointF::new(b.x1, b.y1));
            if let Some(p) = snapit_gfx::tiny_skia::Rect::from_ltrb(x0, y0, x1, y1).map(PathBuilder::from_rect) {
                let dash = Stroke { width: 1.0, dash: StrokeDash::new(vec![3.0, 3.0], 0.0), ..Default::default() };
                pm.stroke_path(&p, &t.accent.paint(), &dash, id, None);
            }
            let (lo, hi) = self.caret.range();
            for r in it.selection_rects(lo, hi) {
                let (x0, y0) = self.to_screen(PointF::new(r.x0, r.y0));
                let (x1, y1) = self.to_screen(PointF::new(r.x1, r.y1));
                if let Some(rc) = snapit_gfx::tiny_skia::Rect::from_ltrb(x0, y0, x1, y1) {
                    pm.fill_rect(rc, &t.accent.with_alpha(90).paint(), id, None);
                }
            }
            if let Some((cx, cy, ch)) = it.caret_point(self.caret.caret) {
                let (sx, sy) = self.to_screen(PointF::new(cx + 1.0, cy));
                let mut pb = PathBuilder::new();
                pb.move_to(sx, sy);
                pb.line_to(sx, sy + ch * self.zoom);
                if let Some(p) = pb.finish() {
                    pm.stroke_path(&p, &t.text.paint(), &Stroke { width: 1.5 * s, ..Default::default() }, id, None);
                }
            }
        }
        // Crop / cut-out previews.
        match &self.drag {
            Drag::Crop { a, b } => {
                let (x0, y0) = self.to_screen(*a);
                let (x1, y1) = self.to_screen(*b);
                if let Some(r) = snapit_gfx::tiny_skia::Rect::from_ltrb(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)) {
                    let shade = Rgba::new(0, 0, 0, 120).paint();
                    for sh in [
                        snapit_gfx::tiny_skia::Rect::from_ltrb(ix, iy, ix + iw, r.top()),
                        snapit_gfx::tiny_skia::Rect::from_ltrb(ix, r.bottom(), ix + iw, iy + ih),
                        snapit_gfx::tiny_skia::Rect::from_ltrb(ix, r.top(), r.left(), r.bottom()),
                        snapit_gfx::tiny_skia::Rect::from_ltrb(r.right(), r.top(), ix + iw, r.bottom()),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        pm.fill_rect(sh, &shade, id, None);
                    }
                    pm.stroke_path(&PathBuilder::from_rect(r), &Rgba::WHITE.paint(), &Stroke { width: 1.5, ..Default::default() }, id, None);
                }
            }
            Drag::Cut { a, b } => {
                let vertical = (b.x - a.x).abs() >= (b.y - a.y).abs();
                let (x0, y0) = self.to_screen(*a);
                let (x1, y1) = self.to_screen(*b);
                let r = if vertical {
                    snapit_gfx::tiny_skia::Rect::from_ltrb(x0.min(x1), iy, x0.max(x1), iy + ih)
                } else {
                    snapit_gfx::tiny_skia::Rect::from_ltrb(ix, y0.min(y1), ix + iw, y0.max(y1))
                };
                if let Some(r) = r {
                    pm.fill_rect(r, &Rgba::new(239, 68, 68, 90).paint(), id, None);
                }
            }
            _ => {}
        }

        // Hint on the untouched blank canvas (drawn on the white image, so fixed dark text).
        if self.is_blank() && !interacting {
            let size = 15.0 * s;
            for (i, line) in ["Paste an image with Ctrl+V, or open one with Ctrl+O", "The canvas takes the image's size"].iter().enumerate() {
                let l = text::layout(line, size, i == 0);
                let ty = iy + ih / 2.0 - l.height + i as f32 * l.height * 1.6;
                text::draw(pm, line, ix + (iw - l.width) / 2.0, ty, size, i == 0, Rgba::rgb(110, 116, 130), None);
            }
        }

        // Chrome: top dock, palette, status bar, integrated titlebar.
        let ty = self.title_h() as f32;
        if let Some(r) = snapit_gfx::tiny_skia::Rect::from_xywh(0.0, ty, self.client.0 as f32, (self.top_h() - self.title_h()) as f32) {
            pm.fill_rect(r, &t.panel.paint(), id, None);
        }
        if let Some(r) = snapit_gfx::tiny_skia::Rect::from_xywh(0.0, self.top_h() as f32 - 1.0, self.client.0 as f32, 1.0) {
            pm.fill_rect(r, &t.border_subtle.paint(), id, None);
        }
        if let Some(r) = snapit_gfx::tiny_skia::Rect::from_xywh(0.0, (self.client.1 - self.status_h()) as f32, self.client.0 as f32, self.status_h() as f32) {
            pm.fill_rect(r, &t.sidebar.paint(), id, None);
        }
        if let Some(r) = snapit_gfx::tiny_skia::Rect::from_xywh(0.0, (self.client.1 - self.status_h()) as f32, self.client.0 as f32, 1.0) {
            pm.fill_rect(r, &t.border_subtle.paint(), id, None);
        }
        let tool = self.tool;
        let popup = self.popup;
        let active = |b: EBtn| match b {
            EBtn::Tool(x) => x == tool,
            EBtn::Stickers => matches!(tool, ETool::Ann(Tool::Sticker(_))) || popup == Popup::Stickers,
            _ => false,
        };
        self.palette.draw(pm, t, active, None);
        self.top.defer_tip = true;
        self.top.draw(pm, t, active, None);
        let bar = self.options_bar();
        if self.opts_row2 {
            // A hairline between the toolbar row and the options row.
            if let Some(r) = snapit_gfx::tiny_skia::Rect::from_xywh(0.0, ty + 48.0 * s - 1.0, self.client.0 as f32, 1.0) {
                pm.fill_rect(r, &t.border_subtle.paint(), id, None);
            }
        }
        if bar.tool.is_some_and(tool_options_empty) {
            let hint = "No options for this tool";
            let size = 12.5 * s;
            let l = text::layout(hint, size, false);
            text::draw(pm, hint, bar.x, bar.y + (28.0 * s - l.height) / 2.0, size, false, t.subtext, None);
        } else {
            bar.draw(pm, t, &self.values());
        }

        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into());
        let title_str = format!("{}{} — Snap It Editor", name, if self.dirty { " •" } else { "" });
        self.chrome.draw(pm, t, hwnd, self.client.0, s, &title_str, None, None);

        // Size and zoom always live in the status bar (the titlebar may not have room).
        let status = format!(
            "{} × {}    {:.0}%    ·  Ctrl+wheel zoom  ·  Space+drag pan  ·  Shift constrains  ·  Del removes selection",
            self.base.width(),
            self.base.height(),
            self.zoom * 100.0,
        );
        let ts = 11.5 * s;
        let l = text::layout(&status, ts, false);
        text::draw(pm, &status, 12.0 * s, (self.client.1 - self.status_h()) as f32 + (self.status_h() as f32 - l.height) / 2.0, ts, false, t.subtext, None);

        match self.popup {
            Popup::Color(o) => self.color_popup(o).draw(pm, t),
            Popup::Stickers => self.sticker_popup().draw(pm, t, Some(self.sticker)),
            Popup::None => {}
        }
        // Paint the top toolbar tooltip last so it floats cleanly above the options strip.
        self.top.draw_hover_tip(pm, t);
    }
}

fn tool_options_empty(t: Tool) -> bool {
    super::tool_options::options_for(t).is_empty() && !matches!(t, Tool::Pointer)
}

#[cfg(windows)]
impl Handler for Editor {
    fn snapshot(&self) -> Option<Pixmap> {
        self.bb.as_ref()?.to_pixmap()
    }

    fn message(&mut self, w: &mut Win, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if msg == super::WM_SNAPIT_THEME {
            self.theme = super::theme::current();
        }
        if msg == WM_ACTIVATE && (wp.0 & 0xFFFF) != 0 {
            // Quick edit (or another editor) may have changed the shared tool options.
            self.reload_saved_options();
            w.invalidate();
        }
        if let Some((r, dirty)) = self.chrome.nc_message(w.hwnd, msg, wp) {
            if dirty {
                w.invalidate();
            }
            return Some(r);
        }
        let r = match msg {
            WM_NCCALCSIZE => return Chrome::handle_nccalcsize(w.hwnd, wp, lp),
            WM_MOUSELEAVE => {
                self.chrome.mouse_leave();
                Some(LRESULT(0))
            }
            WM_NCHITTEST => return Some(self.chrome.hit_test(w.hwnd, lp, self.scale, &[])),
            WM_SIZE => {
                let mut rc = Default::default();
                unsafe {
                    let _ = GetClientRect(w.hwnd, &mut rc);
                }
                self.client = (rc.right - rc.left, rc.bottom - rc.top);
                if self.scale == 1.0 || self.client.0 > 0 {
                    self.scale = w.dpi_scale();
                    theme::apply_titlebar(w.hwnd, &self.theme);
                }
                self.layout();
                self.update_title(Self::owner(w));
                Some(LRESULT(0))
            }
            WM_GETMINMAXINFO => {
                let mmi = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                let s = w.dpi_scale();
                mmi.ptMinTrackSize = POINT { x: (560.0 * s) as i32, y: (420.0 * s) as i32 };
                return Some(LRESULT(0));
            }
            WM_PAINT => {
                self.render(w.hwnd);
                backbuffer::paint(w.hwnd, self.bb.as_ref());
                return Some(LRESULT(0));
            }
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    let cur = if self.chrome.hover.is_some() { IDC_HAND } else { self.cursor_shape() };
                    unsafe {
                        if let Ok(c) = LoadCursorW(None, cur) {
                            SetCursor(Some(c));
                        }
                    }
                    return Some(LRESULT(1));
                }
                return None;
            }
            WM_MOUSEMOVE => {
                let (x, y) = super::lparam_xy(lp);
                self.chrome.set_hover(w.hwnd, self.client.0, self.scale, x, y);
                self.mouse_move(x, y);
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (x, y) = super::lparam_xy(lp);
                if y < self.title_h() {
                    // Only the Min/Close buttons are client area up here.
                    self.chrome.press(self.client.0, self.scale, x, y);
                    return Some(LRESULT(0));
                }
                self.mouse_down(w, x, y, msg == WM_LBUTTONDBLCLK);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (x, y) = super::lparam_xy(lp);
                // A titlebar button acts only if the press started on it, so finishing a
                // drag over the buttons always reaches mouse_up.
                if self.chrome.release(w.hwnd, self.client.0, self.scale, x, y) {
                    return Some(LRESULT(0));
                }
                self.mouse_up(w);
                Some(LRESULT(0))
            }
            WM_MBUTTONDOWN => {
                let (x, y) = super::lparam_xy(lp);
                unsafe {
                    SetCapture(w.hwnd);
                }
                self.drag = Drag::Pan { start: (x, y), off0: self.off };
                Some(LRESULT(0))
            }
            WM_MBUTTONUP => {
                self.mouse_up(w);
                Some(LRESULT(0))
            }
            WM_RBUTTONDOWN => {
                self.commit_text();
                self.selected = None;
                self.popup = Popup::None;
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
                let mut p = POINT { x: super::lparam_xy(lp).0, y: super::lparam_xy(lp).1 };
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(w.hwnd, &mut p);
                }
                let stepper = self.options_bar().stepper_at(p.x, p.y);
                if let (Some(o), Some(tool)) = (stepper, self.opt_tool()) {
                    // Wheel over a number in the options strip changes it.
                    let mut v = self.values();
                    if v.step(o, if delta > 0 { 1 } else { -1 }, tool) {
                        self.set_values(v, o);
                    }
                } else if super::ctrl() {
                    self.zoom_at(if delta > 0 { 1.25 } else { 0.8 }, p.x, p.y);
                } else {
                    let step = delta as f32 / 120.0 * 60.0 * self.s();
                    if super::shift() {
                        self.off.0 += step;
                    } else {
                        self.off.1 += step;
                    }
                    self.fit = false;
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                self.key_down(w, wp.0 as u16);
                Some(LRESULT(0))
            }
            WM_KEYUP => {
                if wp.0 == 0x20 {
                    self.space = false;
                }
                Some(LRESULT(0))
            }
            WM_CHAR => {
                self.char_input(wp.0 as u32);
                Some(LRESULT(0))
            }
            WM_EDITOR_TEST_SAVE => {
                let ok = self.save(w.hwnd);
                return Some(LRESULT(ok as isize));
            }
            WM_EDITOR_TEST_SIZE => {
                return Some(LRESULT(((self.base.width() as isize) << 16) | self.base.height() as isize));
            }
            WM_EDITOR_INSERT => {
                let img = unsafe { Box::from_raw(lp.0 as *mut Pixmap) };
                self.place_image(*img, None);
                self.update_title(Self::owner(w));
                unsafe {
                    let _ = SetForegroundWindow(w.hwnd);
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                self.commit_text();
                if self.dirty {
                    let what = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "this image".into());
                    match dialogs::ask_save(w.hwnd, &what) {
                        Answer::Cancel => return Some(LRESULT(0)),
                        Answer::Yes => {
                            if !self.save(w.hwnd) {
                                return Some(LRESULT(0));
                            }
                        }
                        Answer::No => {}
                    }
                }
                w.close();
                return Some(LRESULT(0));
            }
            WM_DESTROY => {
                let id = self.id;
                EDITORS.with(|m| m.borrow_mut().remove(&id));
                return None;
            }
            _ => return None,
        };
        w.invalidate();
        r
    }
}

#[cfg(target_os = "macos")]
fn mac_popup_menu(items: &[(usize, &str)]) -> usize {
    use objc2::rc::Retained;
    use objc2::runtime::NSObject;
    use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSEvent, NSMenu, NSMenuItem};
    use objc2_foundation::NSString;

    thread_local! {
        static PICKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "SnapItEditorMenuTarget"]
        struct EditorMenuTarget;

        impl EditorMenuTarget {
            #[unsafe(method(pick:))]
            fn pick(&self, sender: &NSMenuItem) {
                PICKED.with(|p| p.set(sender.tag().max(0) as usize));
            }
        }
    );

    let Some(mtm) = MainThreadMarker::new() else { return 0 };
    PICKED.with(|p| p.set(0));
    let target: Retained<EditorMenuTarget> = unsafe { msg_send![EditorMenuTarget::alloc(mtm), init] };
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

#[cfg(target_os = "macos")]
impl Editor {
    fn cursor_kind(&self) -> CursorKind {
        let (x, y) = self.cursor;
        if !self.canvas().contains(x, y) || self.popup_rect().is_some_and(|r| r.contains(x, y)) {
            return CursorKind::Arrow;
        }
        if self.space || matches!(self.drag, Drag::Pan { .. }) {
            return CursorKind::Hand;
        }
        match self.tool {
            ETool::Ann(Tool::Pointer) => {
                if let Some(h) = self.handle_at(x, y) {
                    return if h % 2 == 0 { CursorKind::SizeNWSE } else { CursorKind::SizeNESW };
                }
                if ann::hit_test(&self.items, self.to_img(x, y)).is_some() {
                    CursorKind::SizeAll
                } else {
                    CursorKind::Hand
                }
            }
            ETool::Ann(Tool::Text) => CursorKind::IBeam,
            _ => CursorKind::Cross,
        }
    }
}

#[cfg(target_os = "macos")]
impl MacHandler for Editor {
    fn snapshot(&self) -> Option<Pixmap> {
        self.bb.as_ref()?.to_pixmap()
    }

    fn event(&mut self, w: &mut Win, ev: UiEvent) {
        match ev {
            UiEvent::Create | UiEvent::Show | UiEvent::Resize { .. } => {
                self.client = w.client_size();
                self.scale = w.dpi_scale();
                self.layout();
                self.update_title(w.handle.0);
                self.render(w.handle.0);
                if let Some(bb) = self.bb.as_ref() {
                    w.present(bb);
                }
            }
            UiEvent::Paint => {
                self.render(w.handle.0);
                if let Some(bb) = self.bb.as_ref() {
                    w.present(bb);
                }
            }
            UiEvent::ThemeChanged => {
                self.theme = super::theme::current();
                w.invalidate();
            }
            UiEvent::FocusGained => {
                self.reload_saved_options();
                w.invalidate();
            }
            UiEvent::MouseMove { x, y, .. } => {
                self.mouse_move(x, y);
                w.set_cursor(self.cursor_kind());
                w.invalidate();
            }
            UiEvent::MouseDown { button: MouseButton::Left, x, y, clicks, .. } => {
                self.mouse_down(w, x, y, clicks >= 2);
                w.set_cursor(self.cursor_kind());
                w.invalidate();
            }
            UiEvent::MouseUp { button: MouseButton::Left, .. } => {
                self.mouse_up(w);
                w.set_cursor(self.cursor_kind());
                w.invalidate();
            }
            UiEvent::MouseDown { button: MouseButton::Middle, x, y, .. } => {
                self.drag = Drag::Pan { start: (x, y), off0: self.off };
                w.invalidate();
            }
            UiEvent::MouseUp { button: MouseButton::Middle, .. } => {
                self.mouse_up(w);
                w.invalidate();
            }
            UiEvent::MouseDown { button: MouseButton::Right, .. } => {
                self.commit_text();
                self.selected = None;
                self.popup = Popup::None;
                w.invalidate();
            }
            UiEvent::Wheel { delta, x, y, mods } => {
                let stepper = self.options_bar().stepper_at(x, y);
                if let (Some(o), Some(tool)) = (stepper, self.opt_tool()) {
                    let mut v = self.values();
                    if v.step(o, if delta > 0 { 1 } else { -1 }, tool) {
                        self.set_values(v, o);
                    }
                } else if mods.primary() {
                    self.zoom_at(if delta > 0 { 1.25 } else { 0.8 }, x, y);
                } else {
                    let step = delta as f32 / 120.0 * 60.0 * self.s();
                    if mods.shift {
                        self.off.0 += step;
                    } else {
                        self.off.1 += step;
                    }
                    self.fit = false;
                }
                w.invalidate();
            }
            UiEvent::KeyDown { vk, .. } => {
                self.key_down(w, vk as u16);
                w.invalidate();
            }
            UiEvent::KeyUp { vk, .. } => {
                if vk == 0x20 {
                    self.space = false;
                    w.invalidate();
                }
            }
            UiEvent::Char { ch, .. } => {
                self.char_input(ch as u32);
                w.invalidate();
            }
            UiEvent::Command { id: CMD_EDITOR_INSERT } => {
                let imgs = PENDING_INSERTS.with(|m| m.borrow_mut().remove(&self.id)).unwrap_or_default();
                for img in imgs {
                    self.insert_image(img);
                }
                self.update_title(w.handle.0);
                w.invalidate();
            }
            UiEvent::Close => {
                let id = self.id;
                EDITORS.with(|m| m.borrow_mut().remove(&id));
                PENDING_INSERTS.with(|m| m.borrow_mut().remove(&id));
            }
            _ => {}
        }
    }
}
