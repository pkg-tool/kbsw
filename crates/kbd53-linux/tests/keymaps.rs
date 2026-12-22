//! Real XKB rules and symbol includes, without a display server or input devices.
#![cfg(target_os = "linux")]

use kbd53_core::layout::{retype_word, LayoutMap};
use kbd53_linux::keymap::build_for_code;

fn convert(text: &str, from: &LayoutMap, to: &LayoutMap) -> String {
    let keys: Vec<_> = text
        .chars()
        .map(|c| from.encode(c).unwrap_or_else(|| panic!("unmapped {c}")))
        .collect();
    retype_word(&keys, to).expect("all of these physical keys map to text")
}

#[test]
fn russian_mac_inherits_letters_and_overrides_punctuation() {
    let us = build_for_code("us").expect("US keyboard");
    let ru = build_for_code("ru").expect("Russian keyboard");
    let mac = build_for_code("ru+mac").expect("Russian Macintosh keyboard");

    assert_eq!(convert("Ghbdtn^ vbh&", &us, &mac), "Привет, мир.");
    assert_eq!(convert("Ghbdtn^ vbh&", &us, &ru), "Привет: мир?");
    assert_eq!(convert("Руддщ цщкдв!", &mac, &us), "Hello world!");
    assert_eq!(convert("еуые", &ru, &us), "test");
    assert_eq!(convert(",eath k.,k.", &us, &mac), "буфер люблю");
    assert_eq!(mac.decode(43, true), Some('Ё'));
    assert_eq!(mac.encode('ё'), Some((43, false)));
    assert_eq!(ru.encode('ё'), Some((41, false)));
    assert_eq!(mac.encode('.'), Some((8, true)));
    assert_eq!(ru.encode('.'), Some((53, false)));
    assert_eq!(ru.decode(16, false), Some('й'));
    assert_eq!(ru.decode(16, true), Some('Й'));
    assert_eq!(us.decode(16, false), Some('q'));
    assert_eq!(us.decode(16, true), Some('Q'));
}

#[test]
fn layout_aliases_in_phonetic_russian_are_resolved() {
    let layout = build_for_code("ru+phonetic").expect("Russian phonetic keyboard");
    assert_eq!(layout.decode(16, false), Some('я'));
    assert_eq!(layout.decode(16, true), Some('Я'));
    assert_eq!(layout.encode('а'), Some((30, false)));
    assert_eq!(layout.decode(44, true), Some('З'));
}

#[test]
fn only_printable_levels_are_replayable() {
    let de = build_for_code("de").expect("German keyboard");
    let intl = build_for_code("us+intl").expect("American international keyboard");
    assert_eq!(de.decode(21, false), Some('z'));
    assert_eq!(de.decode(44, false), Some('y'));
    assert_eq!(de.decode(40, false), Some('ä'));
    assert_eq!(de.decode(40, true), Some('Ä'));
    assert_eq!(de.decode(12, false), Some('ß'));
    assert_eq!(de.decode(41, false), None, "dead circumflex");
    assert_eq!(de.decode(41, true), Some('°'));
    assert_eq!(intl.decode(7, false), Some('6'));
    assert_eq!(intl.decode(7, true), None, "dead circumflex");
    assert_eq!(intl.encode('^'), None);
    assert_eq!(intl.decode(40, false), None, "dead acute");
    let plain = build_for_code("de+nodeadkeys").expect("German without dead keys");
    assert_eq!(plain.decode(41, false), Some('^'));
    assert_eq!(plain.decode(13, false), Some('´'));
}

#[test]
fn all_advertised_characters_round_trip_and_controls_never_become_text() {
    for code in ["us", "ru", "ru+mac", "de", "gb", "us+intl", "ru+phonetic"] {
        let map = build_for_code(code).unwrap_or_else(|e| panic!("missing {code}: {e}"));
        for shifted in [false, true] {
            assert_eq!(map.decode(57, shifted), Some(' '), "{code}");
            for key in [1, 14, 15, 28, 29, 42, 58, 59, 71, 96, 103, 111] {
                assert_eq!(map.decode(key, shifted), None, "{code} key {key}");
            }
            for key in map.codes() {
                if let Some(ch) = map.decode(key, shifted) {
                    assert!(!ch.is_control());
                    let (key, shift) = map.encode(ch).expect("must be replayable");
                    assert_eq!(map.decode(key, shift), Some(ch), "{code}");
                }
            }
        }
    }
}

#[test]
fn invalid_descriptors_never_fall_back_to_another_keyboard() {
    for code in ["ru+bogus", "us+", "+mac", "", "zz", "us,ru", "us+intl+mac"] {
        assert!(build_for_code(code).is_err(), "{code:?}");
    }
}
