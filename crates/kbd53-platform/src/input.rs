//! Physical keyboard events and edits to the focused text field.

use std::time::Duration;

use kbd53_core::{Layout, LayoutId, RawKeyEvent};

use crate::error::PlatformError;

pub trait InputSource: Send {
    /// Block for at most `timeout`. A reset event invalidates all pending edits.
    fn poll(&mut self, timeout: Duration) -> Result<Option<RawKeyEvent>, PlatformError>;

    /// Event streams without releases cannot tell when a separator is held.
    fn reports_releases(&self) -> bool {
        true
    }
}

pub trait InputInjector: Send {
    /// Reject unrepresentable payloads before changing the layout or erasing text.
    fn validate_text(&self, _layout: &Layout, _text: &str) -> Result<(), PlatformError> {
        Ok(())
    }

    /// Time spent pacing an erase-only pass before an asynchronous insert.
    fn erase_delay(&self, _count: u32) -> Duration {
        Duration::ZERO
    }

    /// Erase the previous characters and type the replacement, in that order.
    /// A zero count types directly over a verified selection without Backspace.
    /// Empty text with a positive count sends just the erasures.
    /// Check for new physical input before each batch of complete keystrokes.
    fn replace(
        &mut self,
        count: u32,
        text: &str,
        check_input: &dyn Fn() -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError>;

    /// Press in order, then release in reverse. Only for desktop shortcuts.
    fn shortcut(&mut self, _keys: &[u16]) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("desktop shortcut".into()))
    }

    fn set_layout_context(&mut self, _layouts: &[Layout], _current: LayoutId) {}
}
