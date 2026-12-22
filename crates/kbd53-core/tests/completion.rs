//! Physical key -> segmented word -> replacement, with no system input.

use std::time::{Duration, Instant};

use kbd53_core::buffer::{BufferConfig, Terminator};
use kbd53_core::layout::KeyRoles;
use kbd53_core::rules::{best_layout_for_replacement_units, sentence_plan, Dictionaries};
use kbd53_core::{
    Decision, Detector, EventKind, KeyEvent, KeystrokeBuffer, LayoutId, ModState, Word,
};

mod common;
use common::{layouts, units, RU, US};

fn dictionaries() -> Dictionaries {
    let mut dicts = Dictionaries::new();
    dicts.insert(
        US,
        ["hello", "world", "test", "it", "br", "to", "dc", "le"]
            .map(String::from)
            .into(),
    );
    dicts.insert(
        RU,
        [
            "привет",
            "мир",
            "люблю",
            "буфер",
            "ёжик",
            "да",
            "шею",
            "ещё",
            "всё",
            "жду",
        ]
        .map(String::from)
        .into(),
    );
    dicts
}

fn decisions(active: LayoutId, text: &str) -> Vec<Decision> {
    let layouts = layouts();
    let detector = Detector::new(dictionaries(), 3);
    let mut buffer =
        KeystrokeBuffer::new(BufferConfig::default(), KeyRoles::from_layouts(&layouts));
    let map = &layouts[active.0 as usize].map;
    let mut timestamp = Instant::now();
    let mut changes = Vec::new();
    for ch in text.chars() {
        if ch == '⏳' {
            timestamp += Duration::from_secs(3);
            continue;
        }
        let (raw_code, shift) = map.encode(ch).expect("fixture key");
        let event = KeyEvent {
            raw_code,
            layout: active,
            timestamp,
            modifiers: if shift {
                ModState::SHIFT
            } else {
                ModState::empty()
            },
            text: Some(ch),
            kind: EventKind::Press,
        };
        if let Some(word) = buffer.push(&event) {
            let decision = detector.decide(&word, &layouts);
            if decision != Decision::Keep {
                changes.push(decision);
            }
        }
    }
    changes
}

#[test]
fn corrects_only_the_word_and_keeps_case_and_intended_punctuation() {
    for (from, to, input, output) in [
        (US, RU, "Ghbdtn ", "Привет"),
        (US, RU, "<eath ", "Буфер"),
        (RU, US, "РУДДЩ ", "HELLO"),
        (US, RU, ",eath ", "буфер"),
        (US, RU, "k.,k.. ", "люблю."),
        (US, RU, "\\;br ", "ёжик"),
        (US, RU, "dc\\ ", "всё"),
        (US, RU, "to\\ ", "ещё"),
        (US, RU, ";le ", "жду"),
        (US, RU, "Ghbdtn, ", "Привет,"),
        (US, RU, "Ghbdtn^", "Привет"),
        (US, RU, "Ghbdtn&", "Привет"),
        (RU, US, "ЭруддщЭ ", "\"hello\""),
    ] {
        assert_eq!(
            decisions(from, input),
            [Decision::Switch {
                from,
                to,
                retype: output.into(),
                backspaces: output.chars().count()
            }],
            "{input:?}"
        );
    }
}

#[test]
fn leaves_correct_unknown_short_and_structured_tokens_untouched() {
    for input in [
        "hello ",
        "unrecognised ",
        "lf] ",
        "it. ",
        "ghbdtn2 ",
        "2ghbdtn ",
        "https://example.com/ghbdtn ",
        "foo_ghbdtn ",
        "ghbdtn=5 ",
        "ghbdtn@example.org ",
        "s@ghbdtn ",
        "ghBdtn ",
        "ghbdtn() ",
        "ghbdtn_foo ",
        "ghbdtn+test ",
        "hello⏳ghbdtn ",
        "ghbdtn⏳ ",
    ] {
        assert!(decisions(US, input).is_empty(), "{input:?}");
    }
    assert!(decisions(RU, "привет ").is_empty());
    assert_eq!(decisions(US, "https://example.com/ghbdtn ghbdtn ").len(), 1);
}

#[test]
fn sentence_scoring_and_replacement_use_the_same_punctuation_reading() {
    let layouts = layouts();
    let dicts = dictionaries();
    for (from, to, input, expected) in [
        (0, 1, "Ghbdtn,  vbh!", "Привет,  мир!"),
        (0, 1, "  Ghbdtn^ vbh& ", "  Привет, мир. "),
        (0, 1, "K.,k..", "Люблю."),
        (0, 1, "dc\\ to\\ ;le \\;br", "всё ещё жду ёжик"),
        (0, 0, "it.", "it."),
        (0, 1, "......k.,k.........", "......люблю........"),
        (1, 0, "Руддщб цщкдвю", "Hello, world."),
        (1, 1, "Привет,  мир!", "Привет,  мир!"),
    ] {
        let run = units(&layouts[from], input);
        let target = &layouts[to];
        assert_eq!(
            best_layout_for_replacement_units(&run, &layouts, &dicts),
            Some(target.id),
            "{input:?}"
        );
        let plan = sentence_plan(&run, target, &dicts);
        assert_eq!(plan.backspaces, input.chars().count());
        assert_eq!(plan.text, expected, "{input:?}");
    }
}

#[test]
fn sentence_ties_keep_the_correct_text_even_when_that_layout_comes_last() {
    let layouts = layouts();
    let mut dicts = dictionaries();
    dicts.insert(US, ["ghbdtn".into()].into());
    let run = units(&layouts[1], "привет");
    assert_eq!(
        best_layout_for_replacement_units(&run, &layouts, &dicts),
        Some(RU)
    );
}

#[test]
fn equivalent_variants_use_the_first_matching_layout_but_disagreeing_edits_are_unsafe() {
    let [us, mac] = layouts();
    let mut standard = mac.clone();
    standard.id = LayoutId(2);
    standard.code = "ru".into();
    standard.map.insert(8, '7', '?');
    let mut layouts = [us, mac, standard];
    let mut dicts = dictionaries();
    dicts.insert(LayoutId(2), ["привет".into()].into());
    let detector = Detector::new(dicts, 3);
    let mut word = Word {
        text: "ghbdtn".into(),
        layout: US,
        keystrokes: "ghbdtn"
            .chars()
            .map(|c| layouts[0].map.encode(c).unwrap())
            .collect(),
        terminator: Terminator::Whitespace(' '),
        terminator_stroke: Some((57, false)),
    };
    assert!(matches!(
        detector.decide(&word, &layouts),
        Decision::Switch { to: RU, .. }
    ));
    layouts.swap(1, 2);
    assert!(matches!(
        detector.decide(&word, &layouts),
        Decision::Switch {
            to: LayoutId(2),
            ..
        }
    ));

    // Both render привет, but the punctuation would be different.
    word.terminator = Terminator::Punctuation('&');
    word.terminator_stroke = Some((8, true));
    assert_eq!(detector.decide(&word, &layouts), Decision::Keep);

    // Equal spelling in two distinct languages is still ambiguous.
    layouts[1].language = "uk".into();
    word.terminator = Terminator::Whitespace(' ');
    word.terminator_stroke = Some((57, false));
    assert_eq!(detector.decide(&word, &layouts), Decision::Keep);
}
