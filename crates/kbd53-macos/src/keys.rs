//! Quartz positions shared between the event tap and UCKeyTranslate.

use std::time::Instant;

use kbd53_core::{EventKind, LayoutMap, ModState, RawKeyEvent};

// HIToolbox/Events.h kVK_* -> Linux input-event-codes.h KEY_*.
// The engine uses evdev positions even on Mac. Code 0 is a reset there,
// but *Mac* code 0 is A. Keep the table independent of the selected language.
#[rustfmt::skip]
const POSITIONS: [u32; 128] = [
    // mac     0    1    2    3    4    5    6    7
    /* 00 */  30,  31,  32,  33,  35,  34,  44,  45, // A S D F H G Z X
    /* 08 */  46,  47,  86,  48,  16,  17,  18,  19, // C V ISO B Q W E R
    /* 10 */  21,  20,   2,   3,   4,   5,   7,   6, // Y T 1 2 3 4 6 5
    /* 18 */  13,  10,   8,  12,   9,  11,  27,  24,
    /* 20 */  22,  26,  23,  25,  28,  38,  36,  40,
    /* 28 */  37,  39,  43,  51,  53,  49,  50,  52,
    /* 30 */  15,  57,  41,  14,   0,   1, 126, 125,
    /* 38 */  42,  58,  56,  29,  54, 100,  97, 464,
    /* 40 */ 187,  83,   0,  55,   0,  78,   0,  69,
    /* 48 */ 115, 114, 113,  98,  96,   0,  74, 188,
    /* 50 */ 189, 117,  82,  79,  80,  81,  75,  76,
    /* 58 */  77,  71, 190,  72,  73, 124,  89, 121,
    /* 60 */  63,  64,  65,  61,  66,  67,  94,  87,
    /* 68 */  93, 183, 186, 184,   0,  68, 127,  88, // F12 is 0x6f
    /* 70 */   0, 119, 138, 102, 104, 111,  62, 107, // F15 serves as Pause
    /* 78 */  60, 109,  59, 105, 106, 108, 103,   0,
];

pub fn physical_code(mac_code: u16) -> Option<u32> {
    POSITIONS
        .get(usize::from(mac_code))
        .copied()
        .filter(|&k| k != 0)
}

/// Restrict both layout decoding and injection to the main typing block.
pub(crate) fn is_typing_code(code: u32) -> bool {
    matches!(code, 2..=13 | 16..=27 | 30..=41 | 43..=53 | 57 | 86 | 89 | 124)
}

/// Supply matching physical keys as well as Unicode, for clients that
/// perform their own translation using the active keyboard layout.
pub(crate) fn typing_key(map: &LayoutMap, ch: char) -> Option<(u16, bool)> {
    if ch.is_control() {
        return None;
    }
    if ch == ' ' {
        return Some((0x31, false));
    }
    let (code, shift) = map.encode(ch).filter(|&(key, _)| is_typing_code(key))?;
    let mac = POSITIONS.iter().position(|&raw| raw == code)?;
    Some((mac as u16, shift))
}

// IOKit/hidsystem/IOLLEvent.h, including the side-specific NX_DEVICE* flags.
const CAPS_LOCK: u64 = 1 << 16;
const SHIFT: u64 = 1 << 17;
const CONTROL: u64 = 1 << 18;
const OPTION: u64 = 1 << 19;
const COMMAND: u64 = 1 << 20;

#[derive(Default)]
pub(crate) struct Keyboard {
    sides: u64,
    reserved: Option<u32>,
}

impl Keyboard {
    fn modifier(&mut self, mac: u16, flags: u64) -> Option<EventKind> {
        let (side, pair, aggregate) = match mac {
            0x38 => (0x02, 0x06, SHIFT),
            0x3c => (0x04, 0x06, SHIFT),
            0x3b => (0x01, 0x2001, CONTROL),
            0x3e => (0x2000, 0x2001, CONTROL),
            0x3a => (0x20, 0x60, OPTION),
            0x3d => (0x40, 0x60, OPTION),
            0x37 => (0x08, 0x18, COMMAND),
            0x36 => (0x10, 0x18, COMMAND),
            _ => return None,
        };
        // The aggregate bit stays set if the *other* Shift is still held.
        // Some devices send only the aggregate flag and the changing code.
        let down = if flags & pair != 0 {
            flags & side != 0
        } else {
            flags & aggregate != 0 && self.sides & side == 0
        };
        if down {
            self.sides |= side;
            Some(EventKind::Press)
        } else {
            self.sides &= !side;
            Some(EventKind::Release)
        }
    }

    /// None for the phase means flagsChanged. Only the reserved key and its
    /// matching repeats and release may be consumed. Shift always passes.
    pub(crate) fn key(
        &mut self,
        mac: u16,
        phase: Option<EventKind>,
        flags: u64,
        shortcut: u32,
        timestamp: Instant,
    ) -> (RawKeyEvent, bool) {
        // Quartz sends one flagsChanged per Caps Lock transition. Keep the
        // lock held until the second tap. Any actual typing while it is on
        // still invalidates the history in the guard below.
        if mac == 0x39 && phase.is_none() && flags & (COMMAND | CONTROL | OPTION | SHIFT) == 0 {
            let mut event = RawKeyEvent::press(58, timestamp);
            if flags & CAPS_LOCK == 0 {
                event.kind = EventKind::Release;
            }
            return (event, false);
        }
        let code = physical_code(mac);
        let kind = phase.or_else(|| self.modifier(mac, flags));
        // The text model has two levels. A latched Caps Lock or unknown
        // modifier must never leave a stale word available for replacement.
        let (Some(raw_code), Some(kind), 0) = (code, kind, flags & CAPS_LOCK) else {
            *self = Self::default();
            return (RawKeyEvent::reset(timestamp), false);
        };
        let mut modifiers = ModState::empty();
        for (flag, bit) in [
            (SHIFT, ModState::SHIFT),
            (CONTROL, ModState::CTRL),
            (OPTION, ModState::ALT),
            (COMMAND, ModState::META),
        ] {
            if flags & flag != 0 {
                modifiers |= bit;
            }
        }
        if kind == EventKind::Press
            && matches!(raw_code, 88 | 119)
            && raw_code == shortcut
            && !modifiers.has_command()
        {
            self.reserved = Some(raw_code);
        }
        let swallow = self.reserved == Some(raw_code);
        if swallow && kind == EventKind::Release {
            self.reserved = None;
        }
        (
            RawKeyEvent {
                raw_code,
                modifiers,
                kind,
                timestamp,
            },
            swallow,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EventKind::{Press, Release, Repeat};

    #[test]
    fn quartz_keys_and_layout_share_physical_positions() {
        let mac = [0x05, 0x04, 0x0b, 0x02, 0x11, 0x2d, 0x31];
        assert_eq!(
            mac.map(|k| physical_code(k).unwrap()),
            [34, 35, 48, 32, 20, 49, 57]
        );
        assert_eq!(physical_code(0), Some(30)); // A, not reset
        assert_eq!(physical_code(0x0a), Some(86));
        assert_eq!(physical_code(0x33), Some(14));
        assert_eq!(physical_code(0x71), Some(119));
        assert_eq!(physical_code(0x7b), Some(105));
        assert_eq!(physical_code(u16::MAX), None);
        let mut map = LayoutMap::new();
        map.insert(34, 'п', 'П');
        assert_eq!(typing_key(&map, 'П'), Some((0x05, true)));
        assert_eq!(typing_key(&map, ' '), Some((0x31, false)));
        assert_eq!(typing_key(&map, '\n'), None);
        assert_eq!(typing_key(&map, 'a'), None);
    }

    #[test]
    fn layout_cannot_turn_text_into_a_command() {
        for key in [0, 14, 28, 42, 88, 119] {
            let mut map = LayoutMap::new();
            map.insert(key, 'a', 'A');
            assert_eq!(typing_key(&map, 'a'), None);
        }
        for (mac, code) in POSITIONS.iter().copied().enumerate() {
            if is_typing_code(code) {
                let mut map = LayoutMap::new();
                map.insert(code, 'ж', 'Ж');
                assert_eq!(typing_key(&map, 'ж'), Some((mac as u16, false)));
                assert_eq!(typing_key(&map, 'Ж'), Some((mac as u16, true)));
            }
        }
    }

    #[test]
    fn caps_taps_bracket_the_lock_but_locked_text_still_resets_history() {
        let mut keys = Keyboard::default();
        for (mac, phase, flags, code, kind) in [
            (0x39, None, CAPS_LOCK, 58, Press),
            (0x39, None, 0, 58, Release),
            (0x39, None, CAPS_LOCK, 58, Press),
            (0x05, Some(Press), CAPS_LOCK, 0, Press),
            (0x39, None, 0, 58, Release),
        ] {
            let (event, swallowed) = keys.key(mac, phase, flags, 0, Instant::now());
            assert!(!swallowed);
            assert_eq!((event.raw_code, event.kind), (code, kind));
        }
    }

    #[test]
    fn both_shift_keys_have_independent_releases() {
        for device_bits in [true, false] {
            let mut keys = Keyboard::default();
            for (mac, raw_code, flags, expected) in [
                (0x38, 42, SHIFT | 2, Press),
                (0x3c, 54, SHIFT | 6, Press),
                (0x38, 42, SHIFT | 4, Release),
                (0x3c, 54, 0, Release),
            ] {
                let bits = if device_bits { flags } else { flags & SHIFT };
                let (event, swallowed) = keys.key(mac, None, bits, 0, Instant::now());
                assert!(!swallowed);
                assert_eq!((event.raw_code, event.kind), (raw_code, expected));
                assert_eq!(event.modifiers.is_empty(), flags == 0);
            }
        }
    }

    #[test]
    fn aggregate_flags_allow_immediate_retap_of_the_same_shift() {
        let mut keys = Keyboard::default();
        // A release can be the first event at startup or after a reset.
        // Some keyboards never report the device-specific left/right bits.
        for (mac, flags, expected) in [
            (0x38, 0, Release),
            (0x38, SHIFT, Press),
            (0x38, 0, Release),
            (0x38, SHIFT, Press),
            (0x3c, SHIFT, Press),
            (0x38, SHIFT, Release),
            (0x38, SHIFT, Press),
            (0x3c, SHIFT, Release),
            (0x38, 0, Release),
        ] {
            let (event, swallowed) = keys.key(mac, None, flags, 0, Instant::now());
            assert!(!swallowed);
            assert_eq!(event.kind, expected);
        }
    }

    #[test]
    fn both_sides_of_command_modifiers_prevent_shortcuts() {
        let mut keys = Keyboard::default();
        for (mac, raw_code, flags, modifier) in [
            (0x3b, 29, CONTROL | 0x01, ModState::CTRL),
            (0x3e, 97, CONTROL | 0x2000, ModState::CTRL),
            (0x3a, 56, OPTION | 0x20, ModState::ALT),
            (0x3d, 100, OPTION | 0x40, ModState::ALT),
            (0x37, 125, COMMAND | 0x08, ModState::META),
            (0x36, 126, COMMAND | 0x10, ModState::META),
        ] {
            let (event, _) = keys.key(mac, None, flags, 88, Instant::now());
            assert_eq!(
                (event.raw_code, event.kind, event.modifiers),
                (raw_code, Press, modifier)
            );
            let (_, swallowed) = keys.key(0x6f, Some(Press), flags, 88, Instant::now());
            assert!(!swallowed);
            let (event, _) = keys.key(mac, None, 0, 88, Instant::now());
            assert_eq!((event.raw_code, event.kind), (raw_code, Release));
        }
    }

    #[test]
    fn shortcut_reservation_follows_the_original_press() {
        let mut keys = Keyboard::default();
        for (kind, flags, shortcut, expected) in [
            (Press, COMMAND, 88, false),
            (Release, 0, 88, false),
            (Press, SHIFT, 88, true),
            (Repeat, 0, 88, true),
            (Release, 0, 0, true),
            (Press, 0, 0, false),
            (Release, 0, 88, false),
        ] {
            let (event, swallowed) = keys.key(0x6f, Some(kind), flags, shortcut, Instant::now());
            assert_eq!(swallowed, expected);
            assert_eq!((event.raw_code, event.kind), (88, kind));
        }
        for (mac, flags) in [(0, CAPS_LOCK), (0xffff, 0)] {
            let (event, swallowed) = keys.key(mac, Some(Press), flags, 0, Instant::now());
            assert!(!swallowed);
            assert_eq!(event.raw_code, 0);
        }
        let (_, swallow) = keys.key(0x71, Some(Press), 0, 119, Instant::now());
        assert!(swallow);
        let (_, swallow) = keys.key(0x00, Some(Press), 0, 30, Instant::now());
        assert!(!swallow);
    }
}
