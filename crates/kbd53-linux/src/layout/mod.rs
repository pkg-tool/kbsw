//! Select the native desktop integration at startup.

mod atspi;
pub mod gnome;
pub(super) mod primary;
pub(crate) mod watch;
mod x11;

use kbd53_i18n::text;
use kbd53_platform::{ActiveAppObserver, LayoutController, PlatformError};

// On X11 and on older GNOME Wayland sessions an IBus commit can
// overtake a direct key, including Backspace and Space.
const COMMIT_DELAY: std::time::Duration = std::time::Duration::from_millis(50);

pub struct Desktop {
    pub session: crate::SessionAccess,
    pub layout: Box<dyn LayoutController>,
    pub window: Box<dyn ActiveAppObserver>,
    pub toggle_keys: Vec<u32>,
    pub method: &'static str,
}

pub fn create() -> Result<Desktop, PlatformError> {
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let name = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let gnome = name.to_ascii_lowercase().contains("gnome");
    if session == "x11"
        || (session != "wayland"
            && std::env::var_os("WAYLAND_DISPLAY").is_none()
            && std::env::var_os("DISPLAY").is_some())
    {
        if gnome {
            if let Some(desktop) = gnome::with_extension() {
                return Ok(desktop);
            }
        }
        return x11::connect();
    }
    if gnome {
        return gnome::connect();
    }
    Err(PlatformError::Unsupported(text::platform_desktop(
        format_args!("{name:?}"),
    )))
}

/// Map an XKB keyboard-layout token to the ISO-639-1 language code of
/// the text it produces. Falls back to the layout token itself for
/// unknown layouts so the user can still author dictionaries with
/// matching names.
pub(super) fn language_for_xkb_layout(layout: &str) -> &str {
    match layout {
        // English-speaking keyboards.
        "us" | "gb" | "ie" | "au" | "ca" | "nz" | "in" | "za" => "en",
        // Cyrillic.
        "ua" => "uk",
        "by" => "be",
        "kz" => "kk",
        // German-speaking.
        "de" | "at" | "ch" => "de",
        // French-speaking.
        "fr" | "be" | "ca-fr" => "fr",
        // Spanish.
        "es" | "latam" | "mx" => "es",
        // Italian.
        "it" => "it",
        // Pass-through for everything else: matches dictionary file
        // names if the user provides their own.
        other => other,
    }
}

pub(super) fn toggle_keycode(option: &str) -> Option<u32> {
    match option {
        "grp:caps_toggle" => Some(58),
        "grp:menu_toggle" => Some(127),
        "grp:sclk_toggle" => Some(70),
        _ => None,
    }
}
