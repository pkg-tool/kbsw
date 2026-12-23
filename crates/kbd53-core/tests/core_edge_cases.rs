//! Edge-case tests covering buffer edits, detector guards, and manual conversion.

use std::time::{Duration, Instant};

use kbd53_core::buffer::{BufferConfig, Terminator};
use kbd53_core::layout::KeyRoles;
use kbd53_core::rules::{
    best_layout_for_replacement_units, cycle_word_text, cycle_word_units, previous_word_plan,
    Dictionaries,
};
use kbd53_core::{
    Decision, Detector, EventKind, KeyEvent, KeystrokeBuffer, Layout, LayoutId, LayoutMap,
    ModState, Word,
};

mod common;
use common::{layouts as us_ru_layouts, units, RU, US};
const ALT: LayoutId = LayoutId(2);

fn key_press(layout: &Layout, ch: char, timestamp: Instant) -> KeyEvent {
    let (raw_code, shift) = layout.map.encode(ch).expect("fixture must map key");
    KeyEvent {
        raw_code,
        layout: layout.id,
        modifiers: if shift {
            ModState::SHIFT
        } else {
            ModState::empty()
        },
        kind: EventKind::Press,
        text: Some(ch),
        timestamp,
    }
}

#[test]
fn word_separator_in_preserves_target_punctuation_rules() {
    let [us, ru] = us_ru_layouts();
    let (shift7_code, shift7_shift) = us.map.encode('&').expect("Shift+7");
    let (dot_code, dot_shift) = us.map.encode('.').expect("dot");
    let (comma_code, comma_shift) = us.map.encode(',').expect("comma");

    let amp_word = Word {
        text: "ghbdtn".into(),
        layout: US,
        keystrokes: vec![],
        terminator: Terminator::Punctuation('&'),
        terminator_stroke: Some((shift7_code, shift7_shift)),
    };
    assert_eq!(
        amp_word.separator_in(&ru),
        Some('.'),
        "US '&' should translate to ru+mac '.'"
    );

    let ru_period_word = Word {
        text: "привет".into(),
        layout: RU,
        keystrokes: vec![],
        terminator: Terminator::Punctuation('.'),
        terminator_stroke: Some((shift7_code, shift7_shift)),
    };
    assert_eq!(
        ru_period_word.separator_in(&us),
        Some('.'),
        "ru+mac '.' must stay '.' instead of becoming US '&'"
    );

    let dot_word = Word {
        text: "ghbdtn".into(),
        layout: US,
        keystrokes: vec![],
        terminator: Terminator::Punctuation('.'),
        terminator_stroke: Some((dot_code, dot_shift)),
    };
    assert_eq!(
        dot_word.separator_in(&ru),
        Some('.'),
        "US '.' must stay '.' when target maps the key to a letter"
    );

    let mut punct_alt = ru.clone();
    punct_alt.id = ALT;
    punct_alt.map.insert(comma_code, ';', ':');
    let comma_word = Word {
        text: "abc".into(),
        layout: US,
        keystrokes: vec![],
        terminator: Terminator::Punctuation(','),
        terminator_stroke: Some((comma_code, comma_shift)),
    };
    assert_eq!(
        comma_word.separator_in(&punct_alt),
        Some(';'),
        "when both visible and mapped glyphs are punctuation, mapped wins"
    );
}

#[test]
fn backspace_edits_buffer_and_respects_idle_and_discard_boundaries() {
    let layouts = us_ru_layouts();
    let cfg = BufferConfig {
        idle_reset: Duration::from_millis(100),
        min_word_len: 3,
        max_word_len: 64,
    };
    let mut buf = KeystrokeBuffer::new(cfg.clone(), KeyRoles::from_layouts(&layouts));
    let t0 = Instant::now();

    assert!(!buf.backspace(t0), "empty buffer cannot backspace");

    for ch in ['a', 'b', 'c', 'x'] {
        assert!(buf.push(&key_press(&layouts[0], ch, t0)).is_none());
    }
    // Exactly at idle_reset (not strictly greater): backspace succeeds and refreshes timestamp.
    let at_limit = t0 + cfg.idle_reset;
    assert!(
        buf.backspace(at_limit),
        "backspace at exact idle_reset boundary should succeed"
    );
    let emitted = buf
        .push(&key_press(&layouts[0], ' ', at_limit))
        .expect("abc should remain after popping x");
    assert_eq!(emitted.text, "abc");

    // Strictly past idle_reset: backspace fails and leaves the word expired.
    for ch in ['a', 'b', 'c', 'x'] {
        buf.push(&key_press(&layouts[0], ch, t0));
    }
    assert!(
        !buf.backspace(t0 + cfg.idle_reset + Duration::from_millis(1)),
        "backspace past idle_reset must return false"
    );

    // Discarding state blocks backspace until a space resets it.
    buf.reset();
    buf.push(&key_press(&layouts[0], 'a', t0));
    buf.discard_until_space();
    assert!(
        !buf.backspace(t0),
        "discarding buffer must reject backspace"
    );
    buf.push(&key_press(&layouts[0], 'b', t0));
    buf.push(&key_press(&layouts[0], 'c', t0));
    buf.push(&key_press(&layouts[0], 'd', t0));
    assert!(
        buf.push(&key_press(&layouts[0], ' ', t0)).is_none(),
        "discard flag must stay active until space"
    );

    // Popping the final character resets cleanly.
    buf.push(&key_press(&layouts[0], 'a', t0));
    assert!(buf.backspace(t0));
    assert!(!buf.backspace(t0));
}

#[test]
fn push_at_exact_idle_reset_boundary_keeps_current_word() {
    let layouts = us_ru_layouts();
    let idle = Duration::from_millis(100);
    let cfg = BufferConfig {
        idle_reset: idle,
        min_word_len: 3,
        max_word_len: 64,
    };
    let mut buf = KeystrokeBuffer::new(cfg, KeyRoles::from_layouts(&layouts));
    let t0 = Instant::now();

    buf.push(&key_press(&layouts[0], 'a', t0));
    buf.push(&key_press(&layouts[0], 'b', t0));
    let at_limit = t0 + idle;
    buf.push(&key_press(&layouts[0], 'c', at_limit));
    let word = buf
        .push(&key_press(&layouts[0], ' ', at_limit))
        .expect("event at exact idle_reset boundary must not discard");
    assert_eq!(word.text, "abc");
}

#[test]
fn detector_rejects_unsafe_terminators_control_edges_and_digit_targets() {
    let [us, ru] = us_ru_layouts();
    let layouts = [us.clone(), ru.clone()];
    let mut dicts = Dictionaries::new();
    dicts.insert(RU, ["привет".into()].into());
    let detector = Detector::new(dicts, 3);
    let strokes: Vec<(u32, bool)> = "ghbdtn"
        .chars()
        .map(|c| us.map.encode(c).expect("fixture key"))
        .collect();

    for terminator in [
        Terminator::NonText,
        Terminator::CommandModifier,
        Terminator::MaxLength,
        Terminator::Whitespace('\n'),
    ] {
        let word = Word {
            text: "ghbdtn".into(),
            layout: US,
            keystrokes: strokes.clone(),
            terminator,
            terminator_stroke: None,
        };
        assert_eq!(
            detector.decide(&word, &layouts),
            Decision::Keep,
            "unsafe terminator {terminator:?} must not auto-switch"
        );
    }

    // Control char on edge is trimmed from target_core, so the guard on word.text must catch it.
    let mut ctrl_strokes = strokes;
    ctrl_strokes.push((99, false));
    let ctrl_word = Word {
        text: "ghbdtn\x07".into(),
        layout: US,
        keystrokes: ctrl_strokes,
        terminator: Terminator::Whitespace(' '),
        terminator_stroke: Some((57, false)),
    };
    assert_eq!(detector.decide(&ctrl_word, &layouts), Decision::Keep);

    // Target word containing a digit (even though source text has no digits) looks like an id.
    let mut src_map = LayoutMap::new();
    let mut dst_map = LayoutMap::new();
    for (code, s, d) in [(30, 'a', 'a'), (31, 'b', '5'), (32, 'c', 'c')] {
        src_map.insert(code, s, s.to_ascii_uppercase());
        dst_map.insert(code, d, d);
    }
    src_map.insert(57, ' ', ' ');
    dst_map.insert(57, ' ', ' ');
    let id_layouts = [
        Layout {
            id: US,
            code: "src".into(),
            language: "en".into(),
            display_name: "SRC".into(),
            map: src_map,
        },
        Layout {
            id: RU,
            code: "dst".into(),
            language: "ru".into(),
            display_name: "DST".into(),
            map: dst_map,
        },
    ];
    let mut id_dicts = Dictionaries::new();
    id_dicts.insert(RU, ["a5c".into()].into());
    let id_detector = Detector::new(id_dicts, 3);
    let id_word = Word {
        text: "abc".into(),
        layout: US,
        keystrokes: vec![(30, false), (31, false), (32, false)],
        terminator: Terminator::Whitespace(' '),
        terminator_stroke: Some((57, false)),
    };
    assert_eq!(
        id_detector.decide(&id_word, &id_layouts),
        Decision::Keep,
        "target containing a digit must be treated as an identifier"
    );
}

#[test]
fn cycle_boundaries_account_for_later_layouts_and_keep_the_exact_suffix() {
    let [us, ru] = us_ru_layouts();
    let mut de = us.clone();
    de.id = ALT;
    de.map.insert(44, 'y', 'Y');
    let layouts = [us, de, ru];
    let mut dicts = Dictionaries::new();
    dicts.insert(US, ["test".into()].into());
    dicts.insert(RU, ["мир".into(), "люблю".into(), "лю".into()].into());

    for (input, original, german, russian) in [
        ("test qz,zx  ", "qz,zx  ", "qy,yx  ", "йябяч  "),
        ("test ,qzz", ",qzz", ",qyy", "бйяя"),
        ("test,qzz", "qzz", "qyy", "йяя"),
        ("qzz,vbh.  ", "vbh.  ", "vbh.  ", "мир.  "),
        ("test K.,k.. ", "K.,k.. ", "K.,k.. ", "Люблю. "),
        ("x&qzz", "qzz", "qyy", "йяя"),
        ("test z", "z", "y", "я"),
    ] {
        let history = units(&layouts[0], input);
        let word = cycle_word_units(&history, US, &layouts, &dicts).expect(input);
        assert_eq!(word, units(&layouts[0], original), "{input}");
        for (target, expected) in layouts.iter().zip([original, german, russian]) {
            assert_eq!(
                cycle_word_text(word, US, target, &dicts),
                expected,
                "{input}"
            );
        }
    }

    for input in ["", "  ", "... "] {
        assert!(cycle_word_units(&units(&layouts[0], input), US, &layouts, &dicts).is_none());
    }
    let mut history = units(&layouts[0], "test");
    history.push(kbd53_core::ReplacementUnit::new(28, false, '\n'));
    assert!(cycle_word_units(&history, US, &layouts, &dicts).is_none());
}

#[test]
fn manual_word_handles_wide_start_prefix_fallback_and_embedded_punctuation() {
    let layouts = us_ru_layouts();
    let mut dicts = Dictionaries::new();
    dicts.insert(US, ["test".into()].into());
    dicts.insert(RU, ["мир".into()].into());

    // Unknown prefix separated by comma (Russian б): whole run "qz,zx" must convert.
    let unknown_run = units(&layouts[0], "qz,zx");
    let plan = previous_word_plan(&unknown_run, US, &layouts, &dicts).expect("plan");
    assert_eq!(plan.target, RU);
    assert_eq!(plan.text, "йябяч");
    assert_eq!(plan.backspaces, 5);

    // Recognised prefix before comma: keep "test," untouched and convert only "qzz".
    let mixed_run = units(&layouts[0], "test,qzz");
    let plan = previous_word_plan(&mixed_run, US, &layouts, &dicts).expect("plan");
    assert_eq!(plan.target, RU);
    assert_eq!(plan.text, "йяя");
    assert_eq!(plan.backspaces, 3);

    // Known target word after an unknown word joined by comma (vbh = мир).
    let joined_hit = units(&layouts[0], "qzz,vbh");
    let plan = previous_word_plan(&joined_hit, US, &layouts, &dicts).expect("plan");
    assert_eq!(plan.target, RU);
    assert_eq!(plan.text, "мир");
    assert_eq!(plan.backspaces, 3);

    // Boundary glyph whose rendering changes in target ('&' -> '.') must stay outside wide_start.
    let bounded = units(&layouts[0], "x&qzz");
    let plan = previous_word_plan(&bounded, US, &layouts, &dicts).expect("plan");
    assert_eq!(plan.target, RU);
    assert_eq!(plan.text, "йяя");
    assert_eq!(plan.backspaces, 3);
}

#[test]
fn manual_word_keeps_letter_that_becomes_punctuation_in_target_inside_wide_run() {
    let mut cur_map = LayoutMap::new();
    let mut dst_map = LayoutMap::new();
    // 30: letter in both; 51: letter in cur, comma in dst; 52: dot in cur, letter in dst.
    cur_map.insert(30, 'ф', 'Ф');
    dst_map.insert(30, 'a', 'A');
    cur_map.insert(51, 'б', 'Б');
    dst_map.insert(51, ',', '<');
    cur_map.insert(52, '.', '>');
    dst_map.insert(52, 'q', 'Q');
    cur_map.insert(57, ' ', ' ');
    dst_map.insert(57, ' ', ' ');
    let layouts = [
        Layout {
            id: US,
            code: "cur".into(),
            language: "ru".into(),
            display_name: "CUR".into(),
            map: cur_map,
        },
        Layout {
            id: RU,
            code: "dst".into(),
            language: "en".into(),
            display_name: "DST".into(),
            map: dst_map,
        },
    ];
    let run = units(&layouts[0], "фб.ф");
    let plan = previous_word_plan(&run, US, &layouts, &Dictionaries::new()).expect("plan");
    assert_eq!(plan.target, RU);
    assert_eq!(plan.text, "a,qa");
    assert_eq!(plan.backspaces, 4);

    // Keep the period following an already valid source word. The last
    // letter alone maps to punctuation, so there is no shared letter anchor.
    let mut dicts = Dictionaries::new();
    dicts.insert(US, ["ф".into()].into());
    let run = units(&layouts[0], "ф.б");
    let plan = previous_word_plan(&run, US, &layouts, &dicts).unwrap();
    assert_eq!(plan.text, ",");
    assert_eq!(plan.backspaces, 1);
}

#[test]
fn best_layout_returns_none_without_hits_and_keeps_first_layout_on_tie() {
    let [us, ru] = us_ru_layouts();
    let mut ru_alt = ru.clone();
    ru_alt.id = ALT;
    ru_alt.code = "ru+alt".into();
    let layouts = [us.clone(), ru, ru_alt];

    // No dictionary hits: must return None even when input matches layout 0 text.
    let unknown = units(&us, "qzz");
    assert_eq!(
        best_layout_for_replacement_units(&unknown, &layouts, &Dictionaries::new()),
        None
    );

    // Two target layouts tie with identical (hits=1, same_text=false): first wins.
    let mut dicts = Dictionaries::new();
    dicts.insert(RU, ["привет".into()].into());
    dicts.insert(ALT, ["привет".into()].into());
    let typed = units(&us, "ghbdtn");
    assert_eq!(
        best_layout_for_replacement_units(&typed, &layouts, &dicts),
        Some(RU)
    );
}

#[test]
fn short_prefix_only_extends_complete_recognized_words_in_the_requested_direction() {
    use kbd53_core::rules::short_prefix;
    let [us, ru] = us_ru_layouts();
    let mut dicts = Dictionaries::new();
    dicts.insert(US, ["i", "am", "z", "on", "yt"].map(String::from).into());
    dicts.insert(RU, ["я", "ты", "не", "те", "вам"].map(String::from).into());

    for (from, to, input, expected) in [
        (&us, &ru, "hello Z  ns ", "Я  ты "),
        (&us, &ru, "z z z ", "я я "),
        (&ru, &us, "Ш фь ", "I am "),
        (&us, &ru, "hello z   ", "я   "),
    ] {
        let edit = short_prefix(&units(from, input), from, to, &dicts).unwrap();
        assert_eq!(edit.target, to.id);
        assert_eq!(edit.text, expected);
        assert_eq!(edit.backspaces, expected.chars().count());
    }

    // Reject a missing boundary, uppercase abbreviations, code, recognized
    // source words, missing target words, and words outside the allowlist.
    for input in ["z", "NS ", "nS ", "x = z ", "yt ", "jy ", "nt ", "dfv "] {
        assert!(
            short_prefix(&units(&us, input), &us, &ru, &dicts).is_none(),
            "{input}"
        );
    }
    let mut stale = units(&us, "z ");
    stale[0].original = 'x';
    assert!(short_prefix(&stale, &us, &ru, &dicts).is_none());
    let mut same = ru.clone();
    same.id = US;
    dicts.insert(US, ["я".to_owned()].into());
    assert!(short_prefix(&units(&us, "z "), &us, &same, &dicts).is_none());
}

#[test]
fn remapped_space_still_separates_words() {
    let [us, mut ru] = us_ru_layouts();
    // A custom map may have a letter on a key used as whitespace in the source.
    ru.map.insert(57, 'а', 'А');
    let mut dicts = Dictionaries::new();
    dicts.insert(RU, ["мая".into()].into());
    let input = units(&us, "v z");
    let plan = previous_word_plan(&input, US, &[us, ru], &dicts).unwrap();
    assert_eq!(plan.text, "я");
    assert_eq!(plan.backspaces, 1);
}
