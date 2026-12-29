//! Physical keyboard events and edits to the focused text field.

use std::time::Duration;

use kbd53_core::{Layout, LayoutId, RawKeyEvent};
use kbd53_i18n::text;

use crate::error::PlatformError;

/// Physical positions reproducible with Shift alone, in evdev codes.
/// Include Space, ISO and international keys. Keypad text depends on Num Lock.
pub const fn is_typing_code(code: u32) -> bool {
    matches!(code, 2..=13 | 16..=27 | 30..=41 | 43..=53 | 57 | 86 | 89 | 124)
}

pub fn typing_codes() -> impl Iterator<Item = u32> {
    (2..=124).filter(|&code| is_typing_code(code))
}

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
    /// Native injectors may impose stricter limits than the keyboard map.
    fn validate_text(&self, layout: &Layout, text: &str) -> Result<(), PlatformError> {
        if text.chars().all(|ch| layout.map.encode(ch).is_some()) {
            Ok(())
        } else {
            Err(PlatformError::Unsupported(text::input_unsupported().into()))
        }
    }

    /// Time spent pacing an erase-only pass before an asynchronous insert.
    fn erase_delay(&self, _count: u32) -> Duration {
        Duration::ZERO
    }

    /// Erase the previous characters and type the replacement, in that order.
    /// A zero count types directly over a verified selection without Backspace.
    /// Empty text with a positive count sends just the erasures.
    /// Check for new physical input before each batch of complete keystrokes.
    /// Before continuing after a pause, also revalidate the focused field and
    /// layout via `check_field` or the platform's equivalent native probe.
    fn replace(
        &mut self,
        count: u32,
        text: &str,
        check_input: &dyn Fn() -> Result<(), PlatformError>,
        check_field: &mut dyn FnMut() -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError>;

    /// Press in order, then release in reverse. Only for desktop shortcuts.
    fn shortcut(&mut self, _keys: &[u16]) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            text::input_desktop_shortcut().into(),
        ))
    }

    fn set_layout_context(&mut self, _layouts: &[Layout], _current: LayoutId) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_positions_exclude_commands_and_keypad_keys() {
        let codes: Vec<_> = typing_codes().collect();
        assert_eq!(codes.len(), 51);
        assert!(codes.windows(2).all(|pair| pair[0] < pair[1]));
        for key in [2, 13, 16, 27, 30, 41, 43, 53, 57, 86, 89, 124] {
            assert!(codes.contains(&key));
        }
        for key in [0, 1, 14, 15, 28, 29, 42, 54, 55, 56, 58, 71, 82, 88, 119] {
            assert!(!is_typing_code(key));
        }
    }
}
