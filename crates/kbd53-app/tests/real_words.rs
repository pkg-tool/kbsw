//! Exercise the real XKB maps with synthetic strokes. KBD53_TEST_DICTS may
//! optionally point at a directory of unpacked dictionaries.
#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::time::Instant;

use kbd53_app::dictionary;
use kbd53_core::buffer::BufferConfig;
use kbd53_core::layout::KeyRoles;
use kbd53_core::rules::{cycle_word_text, cycle_word_units, previous_word_plan, Dictionaries};
use kbd53_core::{
    Decision, Detector, EventKind, KeyEvent, KeystrokeBuffer, Layout, LayoutId, ModState,
    ReplacementUnit,
};

fn fixtures() -> ([Layout; 2], Dictionaries) {
    let layouts = [(0, "us", "en"), (1, "ru+mac", "ru")].map(|(id, code, language)| Layout {
        id: LayoutId(id),
        code: code.into(),
        language: language.into(),
        display_name: code.into(),
        map: kbd53_linux::keymap::build_for_code(code).unwrap(),
    });
    let dirs = std::env::var_os("KBD53_TEST_DICTS").map(PathBuf::from);
    if let Some(dir) = &dirs {
        for lang in ["en", "ru"] {
            let summary = dictionary::source_summary(lang, dirs.as_slice()).unwrap();
            assert!(
                summary.contains("index.dic"),
                "No {lang} dictionary in {dir:?}"
            );
        }
    }
    let dicts = dictionary::build(&["en".into(), "ru".into()], &layouts, dirs.as_slice());
    if dirs.is_some() {
        // Inflected forms from the packaged affix rules, absent from the
        // fallback lists. A stems-only build must not pass the release check.
        for (id, word) in [(0, "jumping"), (1, "деревьями"), (1, "красивыми")] {
            assert!(dicts.contains(LayoutId(id), word), "missing {word}");
        }
    }
    (layouts, dicts)
}

fn strokes(input: &str, from: &Layout) -> Vec<ReplacementUnit> {
    input
        .chars()
        .map(|ch| {
            let (code, shift) = from
                .map
                .encode(ch)
                .unwrap_or_else(|| panic!("{}: {ch:?}", from.code));
            ReplacementUnit::new(code, shift, ch)
        })
        .collect()
}

fn auto(input: &str, from: &Layout, layouts: &[Layout], detector: &Detector) -> String {
    let mut buffer = KeystrokeBuffer::new(
        BufferConfig {
            min_word_len: 1,
            ..BufferConfig::default()
        },
        KeyRoles::from_layouts(layouts),
    );
    let mut text = String::new();
    for stroke in strokes(input, from) {
        text.push(stroke.original);
        let event = KeyEvent {
            raw_code: stroke.raw_code,
            layout: from.id,
            timestamp: Instant::now(),
            modifiers: if stroke.shift {
                ModState::SHIFT
            } else {
                ModState::empty()
            },
            text: Some(stroke.original),
            kind: EventKind::Press,
        };
        if let Some(word) = buffer.push(&event) {
            if let Decision::Switch {
                to,
                retype,
                backspaces,
                ..
            } = detector.decide(&word, layouts)
            {
                for _ in 0..=backspaces {
                    text.pop().unwrap();
                }
                text.push_str(&retype);
                let target = layouts.iter().find(|l| l.id == to).unwrap();
                text.push(word.separator_in(target).unwrap());
            }
        }
    }
    text
}

fn manual(input: &str, from: &Layout, layouts: &[Layout], dicts: &Dictionaries) -> String {
    let units = strokes(input, from);
    let plan = previous_word_plan(&units, from.id, layouts, dicts).expect("word before caret");
    assert_ne!(plan.target, from.id);
    assert_eq!(plan.backspaces, plan.text.chars().count());
    // On a two-layout desktop the first cycle step should match the ordinary
    // manual correction. Coming back must restore even ambiguous punctuation.
    let target = layouts.iter().find(|l| l.id == plan.target).unwrap();
    let word = cycle_word_units(&units, from.id, layouts, dicts).expect("cycle word");
    assert_eq!(word.len(), plan.backspaces, "span for {input:?}");
    assert_eq!(
        cycle_word_text(word, from.id, target, dicts),
        plan.text,
        "cycle {input:?}"
    );
    let prefix = input
        .chars()
        .take(units.len() - plan.backspaces)
        .collect::<String>();
    assert_eq!(
        cycle_word_text(word, from.id, from, dicts),
        &input[prefix.len()..]
    );
    prefix + &plan.text
}

#[test]
fn words_on_real_keymaps() {
    let (layouts, dicts) = fixtures();
    let detector = Detector::new(dicts.clone(), 3);
    for (from, input, expected) in [
        (0, "ghbdtn ", "привет "),
        (0, "GHBDTN ", "ПРИВЕТ "),
        (0, "Ghbdtn^ ", "Привет, "),
        (0, "Ghbdtn& ", "Привет. "),
        (0, "Ghbdtn, ", "Привет, "),
        (0, "K.,k.. ", "Люблю. "),
        (0, ",eath ", "буфер "),
        (0, ";le ", "жду "),
        (0, "\\;br ", "ёжик "),
        (1, "руддщ ", "hello "),
        (1, "Руддщб ", "Hello, "),
        (1, "ЦЩКДВ ", "WORLD "),
        (1, "Руддщ, ", "Hello, "),
        (1, "Руддщ. ", "Hello. "),
        (0, "[ghbdtn] ", "[привет] "),
    ] {
        let source = &layouts[from];
        assert_eq!(
            auto(input, source, &layouts, &detector),
            expected,
            "auto {input}"
        );
        assert_eq!(
            manual(input, source, &layouts, &dicts),
            expected,
            "manual {input}"
        );
    }
}

#[test]
fn unknown_words_only_change_on_request_and_keep_internal_letters() {
    let (layouts, dicts) = fixtures();
    let detector = Detector::new(dicts.clone(), 3);
    let source = &layouts[0];
    for (input, expected) in [
        ("qz,zx", "йябяч"),
        ("qz.zx", "йяюяч"),
        ("qz;zx", "йяжяч"),
        ("qz[zx", "йяхяч"),
        ("qz]zx", "йяъяч"),
        ("qz'zx", "йяэяч"),
        ("qz\\zx", "йяёяч"),
        ("qz,zx.", "йябяч."),
        ("test,qzz", "test,йяя"),
        ("test,qz,zx", "test,йябяч"),
    ] {
        let typed = format!("hello {input}  ");
        assert_eq!(auto(&typed, source, &layouts, &detector), typed);
        for spaces in ["", "  "] {
            let text = format!("hello {input}{spaces}");
            assert_eq!(
                manual(&text, source, &layouts, &dicts),
                format!("hello {expected}{spaces}")
            );
        }
    }
}

#[test]
fn built_in_words_round_trip_with_physical_punctuation() {
    let (layouts, dicts) = fixtures();
    let detector = Detector::new(dicts.clone(), 3);
    for (n, raw, extra) in [
        (
            0,
            include_str!("../../../dicts/ru.txt"),
            "хлеб подъезд съездить подъёмник овощи жизнь делаю работаю",
        ),
        (
            1,
            include_str!("../../../dicts/en.txt"),
            "breakfast coffee Monday Wednesday kitchen parents excited",
        ),
    ] {
        let from = &layouts[n];
        let target = &layouts[1 - n];
        let mut built_in = 0;
        let mut kept = Vec::new();
        let ordinary_words = extra
            .split_whitespace()
            .filter(|word| dicts.contains(target.id, word));
        let words = raw
            .lines()
            .filter(|w| w.chars().count() >= 3 && w.chars().all(char::is_alphabetic));
        for (word, builtin) in words
            .map(|w| (w, true))
            .chain(ordinary_words.map(|w| (w, false)))
        {
            built_in += usize::from(builtin);
            let as_typed = |text: &str| {
                kbd53_core::replacement::replacement_text(&strokes(text, target), &from.map)
            };
            let ambiguous = dicts.contains(from.id, &as_typed(word));
            for mark in ["", ",", ".", "!", "?"] {
                let expected = format!("{word}{mark} ");
                let input = as_typed(&expected);
                assert_eq!(auto(&expected, target, &layouts, &detector), expected);
                assert_eq!(
                    manual(&input, from, &layouts, &dicts),
                    expected,
                    "manual {input:?}"
                );
                let corrected = auto(&input, from, &layouts, &detector);
                // e.g. "bye." typed in ru+mac is itself a valid Russian word, "иную".
                if corrected == input {
                    if builtin && mark.is_empty() {
                        kept.push(input.trim().to_owned());
                    }
                    assert!(
                        ambiguous || dicts.contains(from.id, input.trim_end()),
                        "missed {input:?} → {expected:?}"
                    );
                } else {
                    assert_eq!(corrected, expected, "auto {input:?}");
                }
            }
        }
        assert!(built_in > 0);
        println!(
            "{} → {} (no punctuation): manual {built_in}/{built_in}, automatic {}/{built_in}, ambiguous {kept:?}",
            from.code, target.code, built_in - kept.len()
        );
    }
}
