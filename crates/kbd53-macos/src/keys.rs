//! Quartz positions shared between the event tap and UCKeyTranslate.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use kbd53_core::{EventKind, LayoutMap, ModState, RawKeyEvent};
use kbd53_platform::window::Shortcuts;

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

/// Enabled macOS symbolic bindings, as reported by HIToolbox. Other event
/// taps and shortcuts local to individual apps are not part of this list.
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub(crate) struct SystemShortcuts {
    pub f12: bool,
    pub shift_f12: bool,
    pub f15: bool,
    pub shift_f15: bool,
}

impl SystemShortcuts {
    pub(crate) fn resolve(keys: Shortcuts, read: impl FnOnce() -> Option<Self>) -> Shortcuts {
        if keys == Shortcuts::default() {
            return keys;
        }
        // An unavailable system list must not disable the user's keys.
        let Some(system) = read() else {
            return keys;
        };
        let free = |code: &u32, undo| match code {
            88 => !(system.f12 || undo && system.shift_f12),
            119 => !(system.f15 || undo && system.shift_f15),
            _ => false,
        };
        Shortcuts {
            word: keys.word.filter(|code| free(code, true)),
            case: keys.case.filter(|code| free(code, false)),
        }
    }
}

// Publish both bindings together. The tap must not see an intermediate
// configuration while the service moves a shortcut between actions.
pub(crate) fn store_shortcuts(slot: &AtomicU32, keys: Shortcuts) {
    let encode = |key: Option<u32>| key.filter(|k| matches!(k, 88 | 119)).unwrap_or(0);
    let word = encode(keys.word);
    let case = encode(keys.case.filter(|code| Some(*code) != keys.word));
    slot.store(word | (case << 16), Ordering::Release);
}

pub(crate) fn load_shortcuts(slot: &AtomicU32) -> Shortcuts {
    let bits = slot.load(Ordering::Acquire);
    let decode = |key| (key != 0).then_some(key);
    Shortcuts {
        word: decode(bits & 0xffff),
        case: decode(bits >> 16),
    }
}

#[derive(Default)]
pub(crate) struct Keyboard {
    sides: u64,
    reserved: [bool; 2],
}

impl Keyboard {
    fn reserve(&mut self, code: u32, kind: EventKind, flags: u64, keys: Shortcuts) -> bool {
        let held = match code {
            88 => &mut self.reserved[0],
            119 => &mut self.reserved[1],
            _ => return false,
        };
        // Only the word shortcut reserves its Shift combination for undo.
        // Repeats and releases follow the press even across pause or reload.
        match kind {
            EventKind::Press => {
                *held = flags & (CAPS_LOCK | CONTROL | OPTION | COMMAND) == 0
                    && (keys.word == Some(code) || (keys.case == Some(code) && flags & SHIFT == 0));
                *held
            }
            EventKind::Repeat => *held,
            EventKind::Release => std::mem::take(held),
        }
    }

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
        shortcuts: Shortcuts,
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
        let (Some(raw_code), Some(kind)) = (code, kind) else {
            self.sides = 0;
            return (RawKeyEvent::reset(timestamp), false);
        };
        let swallow = self.reserve(raw_code, kind, flags, shortcuts);
        if flags & CAPS_LOCK != 0 {
            self.sides = 0;
            return (RawKeyEvent::reset(timestamp), swallow);
        }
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

    fn word(code: u32) -> Shortcuts {
        Shortcuts {
            word: (code != 0).then_some(code),
            case: None,
        }
    }

    #[test]
    fn system_bindings_block_each_word_pair_but_only_bare_case_keys() {
        let empty = Shortcuts::default();
        assert_eq!(
            SystemShortcuts::resolve(empty, || panic!("unnecessary query")),
            empty
        );
        let shift = SystemShortcuts {
            shift_f12: true,
            shift_f15: true,
            ..Default::default()
        };
        let bare = SystemShortcuts {
            f12: true,
            f15: true,
            ..Default::default()
        };
        for (word, case) in [(88, 119), (119, 88)] {
            let both = Shortcuts {
                word: Some(word),
                case: Some(case),
            };
            assert_eq!(SystemShortcuts::resolve(both, || None), both);
            assert_eq!(SystemShortcuts::resolve(both, || Some(bare)), empty);
            assert_eq!(
                SystemShortcuts::resolve(both, || Some(shift)),
                Shortcuts {
                    word: None,
                    case: Some(case)
                }
            );
        }
    }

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
            let (event, swallowed) =
                keys.key(mac, phase, flags, Shortcuts::default(), Instant::now());
            assert!(!swallowed);
            assert_eq!((event.raw_code, event.kind), (code, kind));
        }
    }

    #[test]
    fn caps_shortcuts_cannot_be_mistaken_for_a_pair_of_plain_caps_taps() {
        for modifier in [COMMAND, CONTROL, OPTION, SHIFT] {
            let mut keys = Keyboard::default();
            for flags in [modifier | CAPS_LOCK, modifier] {
                let (event, swallowed) =
                    keys.key(0x39, None, flags, Shortcuts::default(), Instant::now());
                assert_eq!(event.raw_code, 0);
                assert!(!swallowed);
            }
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
                let (event, swallowed) =
                    keys.key(mac, None, bits, Shortcuts::default(), Instant::now());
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
            let (event, swallowed) =
                keys.key(mac, None, flags, Shortcuts::default(), Instant::now());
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
            let (event, _) = keys.key(mac, None, flags, word(88), Instant::now());
            assert_eq!(
                (event.raw_code, event.kind, event.modifiers),
                (raw_code, Press, modifier)
            );
            let (_, swallowed) = keys.key(0x6f, Some(Press), flags, word(88), Instant::now());
            assert!(!swallowed);
            let (event, _) = keys.key(mac, None, 0, word(88), Instant::now());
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
            let (event, swallowed) =
                keys.key(0x6f, Some(kind), flags, word(shortcut), Instant::now());
            assert_eq!(swallowed, expected);
            assert_eq!((event.raw_code, event.kind), (88, kind));
        }
        for (mac, flags) in [(0, CAPS_LOCK), (0xffff, 0)] {
            let (event, swallowed) = keys.key(
                mac,
                Some(Press),
                flags,
                Shortcuts::default(),
                Instant::now(),
            );
            assert!(!swallowed);
            assert_eq!(event.raw_code, 0);
        }
        let (_, swallow) = keys.key(0x71, Some(Press), 0, word(119), Instant::now());
        assert!(swallow);
        let (_, swallow) = keys.key(0x00, Some(Press), 0, word(30), Instant::now());
        assert!(!swallow);
    }

    #[test]
    fn case_shortcut_only_reserves_bare_presses_and_their_releases() {
        let mut keyboard = Keyboard::default();
        let binding = Shortcuts {
            word: None,
            case: Some(119),
        };
        for flags in [SHIFT, CONTROL, COMMAND, OPTION, CAPS_LOCK] {
            for (kind, flags) in [(Press, flags), (Repeat, 0), (Release, 0)] {
                assert!(
                    !keyboard
                        .key(0x71, Some(kind), flags, binding, Instant::now())
                        .1
                );
            }
        }
    }

    #[test]
    fn simultaneous_shortcuts_keep_their_own_releases_after_disabling_both() {
        let slot = AtomicU32::new(0);
        let mut keyboard = Keyboard::default();
        let mut send = |mac, kind, flags| {
            keyboard
                .key(
                    mac,
                    Some(kind),
                    flags,
                    load_shortcuts(&slot),
                    Instant::now(),
                )
                .1
        };
        assert!(!send(0x71, Press, 0));
        store_shortcuts(
            &slot,
            Shortcuts {
                word: Some(88),
                case: Some(119),
            },
        );
        assert!(!send(0x71, Release, 0));
        assert!(send(0x6f, Press, SHIFT));
        assert!(send(0x71, Press, 0));
        store_shortcuts(&slot, Shortcuts::default());
        assert!(send(0x6f, Repeat, 0));
        assert!(send(0x71, Repeat, SHIFT));
        assert!(send(0x6f, Release, COMMAND));
        assert!(send(0x71, Release, SHIFT));
        assert!(!send(0x71, Press, 0));
        assert!(!send(0x6f, Press, 0));
    }
}
