//! Focus metadata and explicit requests for a selection in the focused field.

use std::time::Instant;

use crate::error::PlatformError;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppId(pub String);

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

pub trait ActiveAppObserver: Send {
    /// Return the current context. An error must invalidate pending edits.
    fn focus(&mut self) -> Result<Focus, PlatformError>;

    /// Desktops that return input source and window together can avoid
    /// another round trip and a race with a per-window layout change.
    fn context(&mut self) -> Result<(Focus, Option<String>), PlatformError> {
        self.focus().map(|focus| (focus, None))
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

    /// Update the panel and reserve the active shortcut (evdev code) with
    /// and without Shift. Pausing or disabling the key releases both.
    fn controls_changed(&mut self, _shortcut: Option<u32>) {}

    /// Only clicks inside our own panel preserve the application's caret.
    fn on_panel(&self) -> bool {
        false
    }
}
