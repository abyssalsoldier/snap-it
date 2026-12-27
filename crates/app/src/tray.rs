//! Notification-area / menu-bar icon, its menu, and notifications. The icon is
//! always visible while Snap It runs, so it never operates "hidden".

#[cfg(windows)]
use windows::core::{Result, HSTRING};
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, POINT};
#[cfg(windows)]
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW, SetForegroundWindow,
    TrackPopupMenu, HICON, HMENU, MF_POPUP, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN,
    TPM_RIGHTBUTTON, WM_APP, WM_NULL, WM_USER,
};

#[cfg(windows)]
use crate::actions::Action;

#[cfg(windows)]
pub const WM_TRAY: u32 = WM_APP + 1;
/// Sent (as the tray callback's lparam) when the user clicks a balloon notification.
#[cfg(windows)]
pub const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;
#[cfg(windows)]
const TRAY_UID: u32 = 1;

#[cfg(windows)]
fn base_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    }
}

#[cfg(windows)]
fn copy_into(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

#[cfg(windows)]
pub fn add(hwnd: HWND, icon: HICON) -> Result<()> {
    let mut nid = base_data(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = icon;
    copy_into(&mut nid.szTip, concat!("Snap It ", env!("CARGO_PKG_VERSION")));
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid).ok() }
}

#[cfg(windows)]
pub fn remove(hwnd: HWND) {
    let nid = base_data(hwnd);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

/// Shows a Windows notification from the tray icon (appears as a toast on Windows 10/11).
#[cfg(windows)]
pub fn notify(hwnd: HWND, title: &str, body: &str) {
    let mut nid = base_data(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
    copy_into(&mut nid.szInfoTitle, title);
    copy_into(&mut nid.szInfo, body);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

#[cfg(windows)]
fn add_item(menu: HMENU, a: Action) -> Result<()> {
    let s = crate::app::settings();
    let text = crate::i18n::t(a.label());
    let label = match s.hotkey_for(a) {
        Some(k) => format!("{}\t{}", text, k),
        None => text.to_string(),
    };
    unsafe { AppendMenuW(menu, MF_STRING, a.id() as usize, &HSTRING::from(label)) }
}

#[cfg(windows)]
fn submenu(parent: HMENU, title: &str, items: &[Action]) -> Result<()> {
    unsafe {
        let m = CreatePopupMenu()?;
        for &a in items {
            add_item(m, a)?;
        }
        AppendMenuW(parent, MF_POPUP, m.0 as usize, &HSTRING::from(title))
    }
}

/// Shows the context menu at the cursor. The chosen item arrives as WM_COMMAND.
#[cfg(windows)]
pub fn show_menu(hwnd: HWND) -> Result<()> {
    use Action::*;
    unsafe {
        let menu = CreatePopupMenu()?;
        let mut capture = vec![CaptureRegion, CaptureWindow, CaptureActiveWindow, CaptureMonitor, CaptureFullscreen, CaptureLastRegion, CaptureCustomRegion];
        if crate::app::settings().scrolling_capture {
            capture.push(CaptureScrolling);
        }
        submenu(menu, crate::i18n::t("Capture"), &capture)?;
        submenu(menu, crate::i18n::t("Record"), &[RecordMp4, RecordGif])?;
        submenu(menu, crate::i18n::t("Tools"), &[Ocr, ScanQr, MakeQr, ColorPicker, Ruler, OpenEditor])?;
        AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
        for a in [OpenHistory, OpenFolder, OpenSettings, ReportBug] {
            add_item(menu, a)?;
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
        add_item(menu, Exit)?;

        let mut pt = POINT::default();
        GetCursorPos(&mut pt)?;
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, None, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, Default::default(), Default::default());
        DestroyMenu(menu)?;
    }
    Ok(())
}

// ---------------- macOS (NSStatusBar + NSMenu + UNUserNotificationCenter) ----------------

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock};

    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, NSObject, Sel};
    use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
    use objc2_foundation::NSString;

    use crate::actions::Action;

    type ActionHandler = Box<dyn Fn(Action) + Send + Sync + 'static>;
    static ACTION_HANDLER: OnceLock<Mutex<Option<ActionHandler>>> = OnceLock::new();

    pub fn set_action_handler(f: impl Fn(Action) + Send + Sync + 'static) {
        let cell = ACTION_HANDLER.get_or_init(|| Mutex::new(None));
        if let Ok(mut g) = cell.lock() {
            *g = Some(Box::new(f));
        }
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "SnapItTrayTarget"]
        struct TrayTarget;

        impl TrayTarget {
            #[unsafe(method(menuAction:))]
            fn menu_action(&self, sender: &NSMenuItem) {
                let id = sender.tag();
                if let Ok(id_u16) = u16::try_from(id) {
                    if let Some(action) = Action::from_id(id_u16) {
                        let handled = ACTION_HANDLER
                            .get()
                            .and_then(|m| m.lock().ok())
                            .and_then(|g| g.as_ref().map(|cb| cb(action)))
                            .is_some();
                        if !handled {
                            crate::app::post(crate::app::Command::Run(action));
                        }
                    }
                }
            }
        }
    );

    impl TrayTarget {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            unsafe { msg_send![Self::alloc(mtm), init] }
        }
    }

    struct TrayState {
        item: Retained<NSStatusItem>,
        target: Retained<TrayTarget>,
    }

    thread_local! {
        static TRAY: RefCell<Option<TrayState>> = const { RefCell::new(None) };
    }

    fn format_item_label(a: Action) -> String {
        let s = crate::app::settings();
        let text = crate::i18n::t(a.label());
        match s.hotkey_for(a) {
            Some(k) => {
                let display = crate::hotkeys::Chord::parse(&k)
                    .map(|c| c.display())
                    .unwrap_or(k);
                format!("{}   ({})", text, display)
            }
            None => text.to_string(),
        }
    }

    fn build_item(mtm: MainThreadMarker, target: &TrayTarget, a: Action) -> Retained<NSMenuItem> {
        let title = NSString::from_str(&format_item_label(a));
        let empty = NSString::from_str("");
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &title,
                Some(sel!(menuAction:)),
                &empty,
            )
        };
        item.setTag(a.id() as isize);
        unsafe {
            item.setTarget(Some(target));
        }
        item
    }

    fn build_submenu(mtm: MainThreadMarker, target: &TrayTarget, title: &str, items: &[Action]) -> Retained<NSMenuItem> {
        let ns_title = NSString::from_str(title);
        let empty = NSString::from_str("");
        let parent = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns_title,
                None,
                &empty,
            )
        };
        let sub = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns_title);
        for &a in items {
            let item = build_item(mtm, target, a);
            sub.addItem(&item);
        }
        parent.setSubmenu(Some(&sub));
        parent
    }

    fn build_menu(mtm: MainThreadMarker, target: &TrayTarget) -> Retained<NSMenu> {
        use Action::*;
        let title = NSString::from_str("Snap It");
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &title);

        let mut capture = vec![
            CaptureRegion,
            CaptureWindow,
            CaptureActiveWindow,
            CaptureMonitor,
            CaptureFullscreen,
            CaptureLastRegion,
            CaptureCustomRegion,
        ];
        if crate::app::settings().scrolling_capture {
            capture.push(CaptureScrolling);
        }
        menu.addItem(&build_submenu(mtm, target, crate::i18n::t("Capture"), &capture));
        menu.addItem(&build_submenu(mtm, target, crate::i18n::t("Record"), &[RecordMp4, RecordGif]));
        menu.addItem(&build_submenu(
            mtm,
            target,
            crate::i18n::t("Tools"),
            &[Ocr, ScanQr, MakeQr, ColorPicker, Ruler, OpenEditor],
        ));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        for a in [OpenHistory, OpenFolder, OpenSettings, ReportBug] {
            menu.addItem(&build_item(mtm, target, a));
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&build_item(mtm, target, Exit));
        menu
    }

    pub fn add() -> Result<(), String> {
        let mtm = MainThreadMarker::new().ok_or("tray::add must run on the main thread")?;
        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            if let Some(img) = crate::icon::nsimage(36) {
                img.setTemplate(false);
                button.setImage(Some(&img));
                button.setTitle(&NSString::from_str(""));
            } else {
                let title = NSString::from_str("Snap");
                button.setTitle(&title);
            }
            let tip = NSString::from_str(concat!("Snap It ", env!("CARGO_PKG_VERSION")));
            button.setToolTip(Some(&tip));
        }
        let target = TrayTarget::new(mtm);
        let menu = build_menu(mtm, &target);
        item.setMenu(Some(&menu));
        TRAY.with(|t| {
            *t.borrow_mut() = Some(TrayState { item, target });
        });
        ensure_notify_auth();
        Ok(())
    }

    pub fn rebuild_menu() {
        let Some(mtm) = MainThreadMarker::new() else { return };
        TRAY.with(|t| {
            if let Some(state) = t.borrow().as_ref() {
                let menu = build_menu(mtm, &state.target);
                state.item.setMenu(Some(&menu));
            }
        });
    }

    pub fn remove() {
        TRAY.with(|t| {
            if let Some(state) = t.borrow_mut().take() {
                let bar = NSStatusBar::systemStatusBar();
                bar.removeStatusItem(&state.item);
            }
        });
    }

    #[link(name = "UserNotifications", kind = "framework")]
    extern "C" {}

    fn is_bundled_app() -> bool {
        unsafe {
            let Some(bundle_cls) = AnyClass::get(c"NSBundle") else { return false };
            let main: *mut AnyObject = msg_send![bundle_cls, mainBundle];
            if main.is_null() {
                return false;
            }
            let ident: *mut AnyObject = msg_send![main, bundleIdentifier];
            !ident.is_null()
        }
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "SnapItNotifyDelegate"]
        struct NotifyDelegate;

        impl NotifyDelegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: *mut AnyObject,
                _notification: *mut AnyObject,
                completion_handler: &block2::DynBlock<dyn Fn(usize)>,
            ) {
                // UNNotificationPresentationOptionBanner (1 << 4) | UNNotificationPresentationOptionList (1 << 3)
                completion_handler.call(((1 << 4) | (1 << 3),));
            }
        }
    );

    thread_local! {
        static NOTIFY_DELEGATE: RefCell<Option<Retained<NotifyDelegate>>> = const { RefCell::new(None) };
    }

    fn ensure_notify_auth() {
        static REQUESTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        if !is_bundled_app() {
            return;
        }
        REQUESTED.get_or_init(|| {
            objc2::rc::autoreleasepool(|_| unsafe {
                let Some(center_cls) = AnyClass::get(c"UNUserNotificationCenter") else { return };
                let center: *mut AnyObject = msg_send![center_cls, currentNotificationCenter];
                if center.is_null() {
                    return;
                }
                if let Some(mtm) = MainThreadMarker::new() {
                    let del: Retained<NotifyDelegate> = msg_send![NotifyDelegate::alloc(mtm), init];
                    let _: () = msg_send![center, setDelegate: &*del];
                    NOTIFY_DELEGATE.with(|slot| *slot.borrow_mut() = Some(del));
                }
                // UNAuthorizationOptionAlert (1 << 2)
                let opts: usize = 1 << 2;
                let block = block2::RcBlock::new(|_granted: objc2::runtime::Bool, _err: *mut AnyObject| {});
                let _: () = msg_send![center, requestAuthorizationWithOptions: opts, completionHandler: &*block];
            });
        });
    }

    /// Posts a macOS notification via `UNUserNotificationCenter` when running inside a
    /// bundled `.app`. Unbundled dev/CLI binaries fall back to logging so AppKit never
    /// raises `NSInternalInconsistencyException`.
    pub fn notify(title: &str, body: &str) {
        if !is_bundled_app() {
            crate::log(&format!("notify: {title} — {body}"));
            return;
        }
        ensure_notify_auth();
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let title_owned = title.to_string();
        let body_owned = body.to_string();
        objc2::rc::autoreleasepool(|_| unsafe {
            let Some(center_cls) = AnyClass::get(c"UNUserNotificationCenter") else { return };
            let Some(content_cls) = AnyClass::get(c"UNMutableNotificationContent") else { return };
            let Some(req_cls) = AnyClass::get(c"UNNotificationRequest") else { return };
            let center: *mut AnyObject = msg_send![center_cls, currentNotificationCenter];
            if center.is_null() {
                return;
            }
            let content: *mut AnyObject = msg_send![content_cls, new];
            if content.is_null() {
                return;
            }
            let ns_title = NSString::from_str(&title_owned);
            let ns_body = NSString::from_str(&body_owned);
            let _: () = msg_send![content, setTitle: &*ns_title];
            let _: () = msg_send![content, setBody: &*ns_body];

            let ident = NSString::from_str(&format!("com.jrankintech.snapit.notify.{n}"));
            let nil_trigger: *mut AnyObject = std::ptr::null_mut();
            let req: *mut AnyObject = msg_send![
                req_cls,
                requestWithIdentifier: &*ident,
                content: content,
                trigger: nil_trigger
            ];
            if !req.is_null() {
                let nil_handler: *const c_void = std::ptr::null();
                let _: () = msg_send![center, addNotificationRequest: req, withCompletionHandler: nil_handler];
            }
            let _: () = msg_send![content, release];
            let _ = Sel::register(c"menuAction:");
        });
    }
}

#[cfg(target_os = "macos")]
#[allow(unused_imports)]
pub use mac::{add, notify, rebuild_menu, remove, set_action_handler};
