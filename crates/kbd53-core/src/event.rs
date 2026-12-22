//! Modifier state, raw input and decoded keystrokes.

use std::time::Instant;

use crate::layout::LayoutId;

/// Bits of the modifiers that are held when the event is observed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ModState(u8);

impl ModState {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1);
    pub const CTRL: Self = Self(1 << 1);
    pub const ALT: Self = Self(1 << 2);
    pub const META: Self = Self(1 << 3);
    pub const CAPS_LOCK: Self = Self(1 << 4);

    #[must_use]
    pub const fn empty() -> Self {
        Self::NONE
    }

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Clear the bits set in `other`.
    #[must_use]
    pub const fn remove(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// True if any "command" modifier (Ctrl/Alt/Meta) is pressed — a
    /// signal that the current input is a shortcut, not text.
    #[must_use]
    pub fn has_command(self) -> bool {
        self.contains(Self::CTRL) || self.contains(Self::ALT) || self.contains(Self::META)
    }
}

impl std::ops::BitOr for ModState {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for ModState {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Kind of a key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    Press,
    Release,
    Repeat,
}

/// A decoded XKB key produces at most one visible character.
#[derive(Debug, Clone)]
pub struct KeyEvent {
    pub raw_code: u32,
    pub layout: LayoutId,
    pub modifiers: ModState,
    pub kind: EventKind,
    pub text: Option<char>,
    pub timestamp: Instant,
}

/// A physical key event before layout decoding.
///
/// Platform readers own event framing and modifier bookkeeping, but the
/// orchestrator owns layout selection.  Keeping this record free of text and
/// `LayoutId` makes the channel order authoritative: a compositor-level
/// layout toggle is applied before the following raw key is decoded.
#[derive(Debug, Clone)]
pub struct RawKeyEvent {
    /// Platform-native key code (evdev `KEY_*` on Linux).
    pub raw_code: u32,
    /// Modifier state snapshot taken by the platform reader for this event.
    pub modifiers: ModState,
    pub kind: EventKind,
    pub timestamp: Instant,
}

impl RawKeyEvent {
    /// Pointer presses can belong to our own tray menu. Other resets are unconditional.
    pub const POINTER: u32 = 0x110;
    /// Contact starts before a touchpad user has moved the cursor to the panel.
    pub const TOUCHPAD: u32 = 0x14a;

    /// Lose the current typing context, e.g. after lost events.
    /// Linux reserves key code zero, so it can never denote a physical stroke.
    #[must_use]
    pub fn reset(timestamp: Instant) -> Self {
        Self::press(0, timestamp)
    }

    #[must_use]
    pub fn press(raw_code: u32, timestamp: Instant) -> Self {
        Self {
            raw_code,
            modifiers: ModState::empty(),
            kind: EventKind::Press,
            timestamp,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modstate_bits() {
        let m = ModState::SHIFT | ModState::CTRL;
        assert!(m.contains(ModState::SHIFT));
        assert!(m.contains(ModState::CTRL));
        assert!(!m.contains(ModState::ALT));
        assert!(m.has_command());
    }

    #[test]
    fn modstate_empty() {
        assert!(ModState::empty().is_empty());
        assert!(!ModState::SHIFT.is_empty());
        assert!(!ModState::SHIFT.has_command());
    }

    #[test]
    fn modifier_releases_only_clear_the_matching_key() {
        for modifier in [ModState::CTRL, ModState::ALT, ModState::META] {
            let mut active = ModState::SHIFT | ModState::CAPS_LOCK;
            assert!(!active.has_command());
            active |= modifier;
            assert!(active.has_command());
            assert_eq!(active | modifier, active);
            assert_eq!(
                active.remove(ModState::SHIFT),
                modifier | ModState::CAPS_LOCK
            );
            assert_eq!(
                active.remove(modifier).remove(ModState::SHIFT),
                ModState::CAPS_LOCK
            );
            assert!(!ModState::CAPS_LOCK.is_empty());
            assert!(!active.remove(modifier).has_command());
        }
    }
}
