//! Lightweight localization (English / Spanish) with zero new dependencies.

use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

/// User-selectable display language stored in `settings.toml`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    System,
    En,
    Es,
}

const LANG_SYSTEM: u8 = 0;
const LANG_EN: u8 = 1;
const LANG_ES: u8 = 2;

static ACTIVE: AtomicU8 = AtomicU8::new(LANG_SYSTEM);

/// Sets the active language preference.
pub fn set(lang: Language) {
    let raw = match lang {
        Language::System => LANG_SYSTEM,
        Language::En => LANG_EN,
        Language::Es => LANG_ES,
    };
    ACTIVE.store(raw, Ordering::Relaxed);
}

/// Returns the configured language preference (`System`, `En`, or `Es`).
pub fn current() -> Language {
    match ACTIVE.load(Ordering::Relaxed) {
        LANG_EN => Language::En,
        LANG_ES => Language::Es,
        _ => Language::System,
    }
}

/// Resolves a preference against whether the OS prefers Spanish.
pub fn resolve(lang: Language, os_is_spanish: bool) -> Language {
    match lang {
        Language::System => {
            if os_is_spanish {
                Language::Es
            } else {
                Language::En
            }
        }
        other => other,
    }
}

/// Returns the resolved active language (`En` or `Es`).
pub fn effective() -> Language {
    resolve(current(), detect_os_spanish())
}

/// Returns `true` when the active UI language is Spanish.
pub fn is_spanish() -> bool {
    effective() == Language::Es
}

/// Translates an English UI string to Spanish when Spanish is active.
/// Falls back to `en` if no translation is registered.
pub fn t(en: &'static str) -> &'static str {
    if is_spanish() {
        translate_es(en).unwrap_or(en)
    } else {
        en
    }
}

#[cfg(target_os = "macos")]
fn detect_os_spanish() -> bool {
    use std::ffi::CStr;
    use std::os::raw::c_char;

    use objc2::msg_send;
    use objc2::rc::autoreleasepool;
    use objc2::runtime::{AnyClass, AnyObject};

    autoreleasepool(|_| unsafe {
        let Some(cls) = AnyClass::get(c"NSLocale") else {
            return false;
        };
        let langs: *mut AnyObject = msg_send![cls, preferredLanguages];
        if langs.is_null() {
            return false;
        }
        let count: usize = msg_send![langs, count];
        if count == 0 {
            return false;
        }
        let first: *mut AnyObject = msg_send![langs, objectAtIndex: 0usize];
        if first.is_null() {
            return false;
        }
        let ptr: *const c_char = msg_send![first, UTF8String];
        if ptr.is_null() {
            return false;
        }
        let tag = CStr::from_ptr(ptr).to_string_lossy();
        tag.to_ascii_lowercase().starts_with("es")
    })
}

#[cfg(windows)]
fn detect_os_spanish() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // LANG_SPANISH primary language identifier is 0x0A (low 10 bits).
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    (lang_id & 0x03FF) == 0x0A
}

#[cfg(not(any(windows, target_os = "macos")))]
fn detect_os_spanish() -> bool {
    false
}

/// Maps English UI literals to natural Spanish.
pub fn translate_es(en: &str) -> Option<&'static str> {
    Some(match en {
        // Actions (`Action::label()`) and hotkey-row trimmed variants
        "Region" => "Región",
        "Window…" => "Ventana…",
        "Window" => "Ventana",
        "Active window" => "Ventana activa",
        "Monitor under cursor" => "Monitor bajo el cursor",
        "All screens" => "Todas las pantallas",
        "Last region" => "Última región",
        "Custom region" => "Región personalizada",
        "Scrolling capture" => "Captura con desplazamiento",
        "Record MP4" => "Grabar MP4",
        "Record GIF" => "Grabar GIF",
        "Text (OCR)" => "Texto (OCR)",
        "Scan QR code" => "Escanear código QR",
        "Make QR code…" => "Crear código QR…",
        "Make QR code" => "Crear código QR",
        "Screen color picker" => "Selector de color",
        "Ruler" => "Regla",
        "Image editor…" => "Editor de imágenes…",
        "History" => "Historial",
        "Screenshots folder" => "Carpeta de capturas",
        "Settings…" => "Ajustes…",
        "Report a bug…" => "Informar de un error…",
        "Exit" => "Salir",

        // Tray submenus
        "Capture" => "Captura",
        "Record" => "Grabar",
        "Tools" => "Herramientas",

        // Settings window chrome, tabs, and footer
        "Snap It Settings" => "Ajustes de Snap It",
        "General" => "General",
        "After capture" => "Tras capturar",
        "Hotkeys" => "Atajos",
        "Recording" => "Grabación",
        "System" => "Sistema",
        "Setup wizard…" => "Asistente inicial…",
        "Setup wizard" => "Asistente inicial",
        "Run the first-launch setup again" => "Volver a ejecutar la configuración inicial",
        "Cancel" => "Cancelar",
        "Close without saving (Esc)" => "Cerrar sin guardar (Esc)",
        "Save" => "Guardar",
        "Save and close (Enter)" => "Guardar y cerrar (Enter)",

        // General tab
        "Language" => "Idioma",
        "English" => "English",
        "Español" => "Español",
        "Appearance" => "Apariencia",
        "Follow Windows" => "Seguir a Windows",
        "Light" => "Claro",
        "Dark" => "Oscuro",
        "Theme gallery (click to live-preview)" => "Galería de temas (haz clic para vista previa)",
        "Save screenshots to" => "Guardar capturas en",
        "Browse…" => "Examinar…",
        "Browse for the screenshots folder" => "Elegir la carpeta de capturas",
        "Default (Pictures/Snap It)" => "Predeterminada (Pictures/Snap It)",
        "Default (Pictures\\Snap It)" => "Predeterminada (Pictures\\Snap It)",
        "File name pattern" => "Patrón de nombre de archivo",
        "%y %mo %d %h %mi %s %ms  date/time · %width %height · %title · %rnd" => {
            "%y %mo %d %h %mi %s %ms  fecha/hora · %width %height · %title · %rnd"
        }
        "Image format" => "Formato de imagen",
        "WebP (lossless)" => "WebP (sin pérdida)",
        "JPEG quality (1–100)" => "Calidad JPEG (1–100)",
        "JPEG quality (1 to 100)" => "Calidad JPEG (1 a 100)",
        "History entries" => "Entradas del historial",
        "Portable mode: settings are stored next to snapit.exe." => {
            "Modo portátil: los ajustes se guardan junto a snapit.exe."
        }
        "Settings are stored in %APPDATA%\\SnapIt. Add a file named \"portable\" next to snapit.exe for portable mode." => {
            "Los ajustes se guardan en %APPDATA%\\SnapIt. Crea un archivo llamado \"portable\" junto a snapit.exe para activar el modo portátil."
        }

        // Capture tab
        "Include mouse pointer in screenshots" => "Incluir el cursor en las capturas",
        "Delay before capture (ms)" => "Retraso antes de capturar (ms)",
        "Delay before capture, in milliseconds" => "Retraso antes de capturar, en milisegundos",
        "Applies to fullscreen, monitor, active window and last region." => {
            "Se aplica a pantalla completa, monitor, ventana activa y última región."
        }
        "Region selection" => "Selección de región",
        "Show quick-annotate toolbar after selecting" => {
            "Mostrar barra de anotación rápida tras seleccionar"
        }
        "Snap to windows under the cursor" => "Ajustar a ventanas bajo el cursor",
        "Snap to controls inside windows" => "Ajustar a controles dentro de ventanas",
        "Use UI Automation for modern apps (browsers, VS Code…)" => {
            "Usar UI Automation en apps modernas (navegadores, VS Code…)"
        }
        "Show pixel magnifier loupe" => "Mostrar lupa de píxeles",
        "Show full-screen crosshair guides" => "Mostrar guías en cruz a pantalla completa",
        "Backdrop dim opacity (0–230)" => "Opacidad de atenuación del fondo (0–230)",
        "Backdrop dim opacity (0 to 230)" => "Opacidad de atenuación del fondo (0 a 230)",
        "Enable scrolling capture" => "Activar captura con desplazamiento",
        "Sends mouse-wheel input to the selected window to stitch long pages." => {
            "Envía eventos de rueda del ratón a la ventana seleccionada para unir páginas largas."
        }
        "Developer mode" => "Modo desarrollador",
        "F9 while selecting a region saves what snapping sees, to a \"debug\" folder in your save folder." => {
            "F9 al seleccionar una región guarda lo que detecta el ajuste en una carpeta \"debug\" dentro de tu carpeta de guardado."
        }

        // After capture tab
        "Choose what runs automatically when you finish a capture (pressing Enter in the overlay, or any instant capture):" => {
            "Elige qué se ejecuta automáticamente al terminar una captura (pulsando Enter o con una captura instantánea):"
        }
        "Copy image to the clipboard" => "Copiar imagen al portapapeles",
        "Save image to the screenshots folder" => "Guardar imagen en la carpeta de capturas",
        "Open in the Snap It editor" => "Abrir en el editor de Snap It",
        "Pin above other windows" => "Fijar sobre otras ventanas",
        "Show a notification" => "Mostrar una notificación",
        "Play the capture shutter sound" => "Reproducir el sonido de obturador",
        "Per-hotkey task chains can also be customised in settings.toml under [[workflows]]." => {
            "Las cadenas por atajo también se pueden personalizar en settings.toml bajo [[workflows]]."
        }

        // Hotkeys tab
        "Click any field and press your desired key combination (e.g. Ctrl+Shift+PrintScreen). Press Backspace or Delete to clear." => {
            "Haz clic en un campo y pulsa la combinación deseada (p. ej. Ctrl+Shift+PrintScreen). Pulsa Retroceso o Suprimir para borrar."
        }
        "Open image editor" => "Abrir editor de imágenes",
        "Open history" => "Abrir historial",
        "Open settings" => "Abrir ajustes",
        "Not set" => "Sin asignar",
        "Press a key combination to set it. Backspace or Delete clears it." => {
            "Pulsa una combinación de teclas para asignarla. Retroceso o Suprimir la borra."
        }

        // Recording tab
        "MP4 frames per second (5–60)" => "Fotogramas por segundo MP4 (5–60)",
        "MP4 bitrate (kbit/s)" => "Tasa de bits MP4 (kbit/s)",
        "GIF frames per second (2–30)" => "Fotogramas por segundo GIF (2–30)",
        "GIF maximum length (seconds)" => "Duración máxima de GIF (segundos)",
        "Show mouse pointer in recordings" => "Mostrar el cursor en las grabaciones",
        "Recordings never include audio. Press the record hotkey again (or Stop) to finish." => {
            "Las grabaciones nunca incluyen audio. Pulsa de nuevo el atajo de grabación (o Detener) para terminar."
        }

        // System tab
        "Start Snap It when I sign in" => "Iniciar Snap It al iniciar sesión",
        "Adds a shortcut to your Startup folder so hotkeys work right away." => {
            "Añade un acceso directo al inicio para que los atajos funcionen de inmediato."
        }
        "Single-click the tray icon to capture a region" => {
            "Un solo clic en el icono de la bandeja captura una región"
        }
        "Double-click always works. Also handy when hotkeys don't reach Snap It, such as over windows running as administrator." => {
            "El doble clic siempre funciona. También es útil cuando los atajos no llegan a Snap It, por ejemplo sobre ventanas de administrador."
        }
        "Add Snap It to the Explorer context menu" => {
            "Añadir Snap It al menú contextual del Explorador"
        }
        "Right-click image files for \"Edit with Snap It\" and \"Pin with Snap It\"." => {
            "Clic derecho en imágenes para \"Editar con Snap It\" y \"Fijar con Snap It\"."
        }
        "Check for new versions at startup" => "Buscar nuevas versiones al iniciar",
        "Asks before downloading; updates open in your browser." => {
            "Pregunta antes de descargar; las actualizaciones se abren en el navegador."
        }
        "Release repository (owner/repo)" => "Repositorio de versiones (propietario/repo)",
        "Check now" => "Buscar ahora",
        "Check for updates now" => "Buscar actualizaciones ahora",
        "Open settings folder" => "Abrir carpeta de ajustes",
        "Report a bug" => "Informar de un error",
        "Opens a pre-filled GitHub issue in your browser" => {
            "Abre una incidencia prellenada en GitHub en tu navegador"
        }

        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::Action;

    #[test]
    fn resolve_language_cases() {
        assert_eq!(resolve(Language::System, true), Language::Es);
        assert_eq!(resolve(Language::System, false), Language::En);
        assert_eq!(resolve(Language::En, true), Language::En);
        assert_eq!(resolve(Language::En, false), Language::En);
        assert_eq!(resolve(Language::Es, true), Language::Es);
        assert_eq!(resolve(Language::Es, false), Language::Es);
    }

    #[test]
    fn serde_lowercase_roundtrip() {
        assert_eq!(Language::default(), Language::System);
        for (lang, expected) in [
            (Language::System, "\"system\""),
            (Language::En, "\"en\""),
            (Language::Es, "\"es\""),
        ] {
            let json = serde_json::to_string(&lang).unwrap();
            assert_eq!(json, expected);
            let back: Language = serde_json::from_str(&json).unwrap();
            assert_eq!(back, lang);
        }
    }

    #[test]
    fn set_and_current_state() {
        let prev = current();
        set(Language::Es);
        assert_eq!(current(), Language::Es);
        assert!(is_spanish());
        assert_eq!(t("Save"), "Guardar");
        set(Language::En);
        assert_eq!(current(), Language::En);
        assert!(!is_spanish());
        assert_eq!(t("Save"), "Save");
        set(prev);
    }

    #[test]
    fn all_action_labels_have_spanish_translation() {
        for action in Action::all() {
            let label = action.label();
            let es = translate_es(label).unwrap_or_else(|| {
                panic!("missing Spanish translation for Action::{action:?} label {label:?}")
            });
            assert!(
                !es.trim().is_empty(),
                "empty Spanish translation for Action::{action:?} label {label:?}"
            );
        }
    }

    #[test]
    fn fallback_and_non_empty_strings() {
        assert_eq!(translate_es("__untranslated_key__"), None);
        for key in [
            "General",
            "Capture",
            "After capture",
            "Hotkeys",
            "Recording",
            "System",
            "Language",
            "Save",
            "Cancel",
            "Appearance",
            "Image format",
        ] {
            let es = translate_es(key).unwrap_or_else(|| panic!("missing key {key:?}"));
            assert!(!es.trim().is_empty(), "empty translation for {key:?}");
        }
    }
}
