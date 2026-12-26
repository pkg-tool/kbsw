//! Select the native desktop integration at startup.

mod atspi;
pub mod gnome;
pub(super) mod primary;
mod watch;
mod x11;

use kbd53_platform::{ActiveAppObserver, AppId, LayoutController, PlatformError};

// On X11 and on older GNOME Wayland sessions an IBus commit can
// overtake a direct key, including Backspace and Space.
const COMMIT_DELAY: std::time::Duration = std::time::Duration::from_millis(50);

// Selecting terminal output does not make it an editable range. Typing
// there can run shortcuts or append unrelated text at a shell prompt.
fn terminal(app: &AppId) -> bool {
    let name = app.0.rsplit('.').next().unwrap_or_default();
    matches!(
        name.to_ascii_lowercase().as_str(),
        "terminal"
            | "console"
            | "kgx"
            | "ptyxis"
            | "gnome-terminal"
            | "gnome-terminal-server"
            | "xfce4-terminal"
            | "mate-terminal"
            | "konsole"
            | "xterm"
            | "uxterm"
            | "kitty"
            | "alacritty"
            | "wezterm"
            | "ghostty"
            | "tilix"
            | "terminator"
            | "urxvt"
    )
}

pub struct Desktop {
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
    Err(PlatformError::Unsupported(format!(
        "no keyboard layout backend for desktop {name:?}; use GNOME on Wayland or an X11 session"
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
