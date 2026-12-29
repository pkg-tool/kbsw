//! Focus metadata and explicit requests for a selection in the focused field.

use std::time::{Duration, Instant};

use kbd53_core::ModState;

use crate::error::PlatformError;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppId(pub String);

impl AppId {
    // Selecting terminal output does not make it an editable range. Typing
    // there can run shortcuts or append unrelated text at a shell prompt.
    pub fn is_terminal(&self) -> bool {
        let name = self.0.rsplit('.').next().unwrap_or_default();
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
                | "iterm2"
                | "alacritty"
                | "wezterm"
                | "ghostty"
                | "tilix"
                | "terminator"
                | "urxvt"
        )
    }
}

/// The token distinguishes independent windows of the same application.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Focus {
    pub app: Option<AppId>,
    pub token: u64,
    pub restricted: bool,
}

/// Bound the text retrieved for a single manual correction, in Unicode scalars.
pub const MAX_SELECTION_CHARS: usize = 256;

/// A selection can be published at any point in a mouse drag. The interval
/// distinguishes that drag from an old PRIMARY retained by the application.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SelectionGesture {
    pub start: Instant,
    pub end: Instant,
    /// The last selection key, or None for a pointer drag. Some editors
    /// publish a drag before the button is released.
    pub key: Option<u32>,
}

/// No Debug implementation. Selection contents must stay out of diagnostics.
#[derive(Clone, PartialEq, Eq)]
pub struct Selection {
    pub text: String,
    /// Opaque identity of the selection range or owner within the current focus.
    pub token: u64,
}

impl Selection {
    /// Validate decoded text before a manual edit. A backend may impose
    /// additional restrictions or use an empty transfer to request a fallback.
    pub fn valid_text(text: &str) -> bool {
        !text.is_empty()
            && text
                .chars()
                .enumerate()
                .all(|(index, ch)| index < MAX_SELECTION_CHARS && !ch.is_control())
    }
}

/// Physical shortcuts reserved from applications, in evdev key codes.
/// Only word correction owns its Shift combination for undo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shortcuts {
    pub word: Option<u32>,
    pub case: Option<u32>,
}

pub trait ActiveAppObserver: Send {
    /// Only the desktop's Select All chord may start a fresh field after
    /// Backspace. Control+A on macOS moves the caret instead.
    fn select_all_modifier(&self) -> ModState {
        ModState::CTRL
    }

    /// False when the desktop only reports a caret token, without an app ID.
    fn identifies_apps(&self) -> bool {
        true
    }

    /// Notify the event loop when the foreground application may change.
    /// This callback only wakes the loop. It must not read input or block.
    /// The observer owns the subscription and stops it on drop.
    fn watch_focus(&mut self, _notify: Box<dyn Fn() + Send + Sync>) -> bool {
        false
    }

    /// Notify on both edges of a login, lock or sleep transition. The
    /// previous edit must expire even if the same field regains focus
    /// before the event loop can sample it. The observer owns the watch.
    fn watch_session(&mut self, _notify: Box<dyn Fn() + Send + Sync>) -> bool {
        false
    }

    /// Return the current context. An error must invalidate pending edits.
    fn focus(&mut self) -> Result<Focus, PlatformError>;

    /// A background observation may wait for a desktop menu to open.
    /// An actual edit still needs a fresh, timely context check.
    fn idle_focus(&mut self) -> Result<Focus, PlatformError> {
        self.focus()
    }

    /// Desktops that return input source and window together can avoid
    /// another round trip and a race with a per-window layout change.
    fn context(&mut self) -> Result<(Focus, Option<String>), PlatformError> {
        self.focus().map(|focus| (focus, None))
    }

    /// Time to drain directly handled keys before an asynchronous Unicode
    /// commit. Most clients use one queue and do not require a delay.
    fn commit_delay(&self) -> Result<Duration, PlatformError> {
        Ok(Duration::ZERO)
    }

    /// Check a run of single-unit characters using caret metadata only.
    /// A leading letter needs the start of the field. A connector between
    /// two dictionary words can also occur in the middle of a line.
    /// No text or selection contents may be requested for this check.
    /// None means this client cannot report a position. False permits
    /// only the independent suffix. If even that minimum length cannot
    /// be verified, or the field has a selection, abort the entire edit.
    fn typing_matches(
        &mut self,
        _focus: &Focus,
        _length: usize,
        _minimum: usize,
        _from_start: bool,
        _last_press: Instant,
    ) -> Result<Option<bool>, PlatformError> {
        Ok(None)
    }

    /// Read only the active selection on a manual request. An unsafe or
    /// unreadable selection must abort the edit instead of erasing a word.
    fn selection(
        &mut self,
        _focus: &Focus,
        _gesture: SelectionGesture,
    ) -> Result<Option<Selection>, PlatformError> {
        Ok(None)
    }

    fn has_panel(&self) -> bool {
        false
    }

    /// Reserve each command independently. Empty controls release both.
    fn controls_changed(&mut self, _keys: Shortcuts) {}

    /// Return the keys the desktop actually accepted, by role. A failed
    /// grab must leave both the keystroke and the text to its owner.
    fn active_shortcuts(&self, requested: Shortcuts) -> Shortcuts {
        requested
    }

    /// Only clicks inside our own panel preserve the application's caret.
    /// Pass the hardware event time for clicks, or None for a focus check.
    fn on_panel(&self, _event: Option<Instant>) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_limits_count_scalars_and_exclude_controls() {
        for ch in ["a", "я", "😀"] {
            assert!(Selection::valid_text(&ch.repeat(MAX_SELECTION_CHARS)));
            assert!(!Selection::valid_text(&ch.repeat(MAX_SELECTION_CHARS + 1)));
        }
        for invalid in ["", "a\0b", "a\nb", "a\tb", "a\u{85}b"] {
            assert!(!Selection::valid_text(invalid));
        }
        assert!(Selection::valid_text("123 *"));
    }
}
