//! Exercise short prefixes using real XKB maps and synthetic keystrokes.
#![cfg(target_os = "linux")]

use std::path::PathBuf;

use kbd53_app::dictionary;
use kbd53_core::buffer::Terminator;
use kbd53_core::rules::{short_prefix, Dictionaries};
use kbd53_core::{Decision, Detector, Layout, LayoutId, ReplacementUnit, Word};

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
        for language in ["en", "ru"] {
            let summary = dictionary::source_summary(language, dirs.as_slice()).unwrap();
            assert!(
                summary.contains("index.dic"),
                "No {language} dictionary in {dir:?}"
            );
        }
    }
    let dicts = dictionary::build(&["en".into(), "ru".into()], &layouts, dirs.as_slice());
    (layouts, dicts)
}

fn strokes(input: &str, from: &Layout) -> Vec<ReplacementUnit> {
    input
        .chars()
        .map(|ch| {
            let (code, shift) = from.map.encode(ch).unwrap();
            ReplacementUnit::new(code, shift, ch)
        })
        .collect()
}

#[test]
fn short_words_immediately_before_a_confirmed_correction() {
    let (layouts, dicts) = fixtures();
    let detector = Detector::new(dicts.clone(), 3);
    for (n, input, expected) in [
        (0, "z [jxe", "я хочу"),
        (0, "Z yt [jxe", "Я не хочу"),
        (0, "ns ghbdtn", "ты привет"),
        (0, "hello z  yt   [jxe", "hello я  не   хочу"),
        (0, "z ns yt [jxe", "z ты не хочу"),
        (0, "hello ghbdtn", "hello привет"),
        (0, "I ghbdtn", "I привет"),
        (0, "we ghbdtn", "we привет"),
        (0, "IT ghbdtn", "IT привет"),
        (1, "Ш дщму", "I love"),
        (1, "Ш фь цщклштп", "I am working"),
        (1, "ещ цщкл", "to work"),
        (1, "ше шы пщщв", "it is good"),
    ] {
        let source = &layouts[n];
        let target = &layouts[1 - n];
        let (before, last) = input.rsplit_once(' ').unwrap();
        let word = Word {
            layout: source.id,
            text: last.into(),
            keystrokes: strokes(last, source)
                .iter()
                .map(|u| (u.raw_code, u.shift))
                .collect(),
            terminator: Terminator::Whitespace(' '),
            terminator_stroke: source.map.encode(' '),
        };
        let Decision::Switch {
            to,
            retype,
            backspaces,
            ..
        } = detector.decide(&word, &layouts)
        else {
            panic!("expected confirmation for {last}");
        };
        assert_eq!(to, target.id);
        assert_eq!(backspaces, last.chars().count());
        let mut prefix = format!("{before} ");
        if let Some(plan) = short_prefix(&strokes(&prefix, source), source, target, &dicts) {
            assert_eq!(plan.target, to);
            assert_eq!(plan.backspaces, plan.text.chars().count());
            for _ in 0..plan.backspaces {
                prefix.pop().unwrap();
            }
            prefix.push_str(&plan.text);
        }
        assert_eq!(prefix + &retype, expected, "{input}");
    }
}

#[test]
fn skip_abbreviations_structured_tokens_and_incomplete_words() {
    let ([us, ru], dicts) = fixtures();
    for input in [
        "",
        " ",
        "z",
        "z,",
        "z, ",
        "z. ",
        "foo.z ",
        "ABC ",
        "NS ",
        "nS ",
        "Z9 ",
        "99 ",
        "vs ",
        "a ",
        "B ",
        "x = z ",
        "n_s ",
        "hello, z ",
        "z hello ",
    ] {
        assert!(
            short_prefix(&strokes(input, &us), &us, &ru, &dicts).is_none(),
            "{input:?}"
        );
    }
    assert!(short_prefix(&strokes("шт ", &ru), &ru, &us, &dicts).is_none());
    let mut stale = strokes("z ", &us);
    stale[0].original = 'я';
    assert!(short_prefix(&stale, &us, &ru, &dicts).is_none());
}

#[test]
fn respect_source_word_lists_and_only_extend_known_language_pairs() {
    let ([us, mut ru], mut dicts) = fixtures();
    let units = strokes("ns ", &us);
    assert!(short_prefix(&units, &us, &ru, &Dictionaries::new()).is_none());
    ru.language = "uk".into();
    assert!(short_prefix(&units, &us, &ru, &dicts).is_none());
    ru.language = "ru".into();
    dicts.insert(us.id, ["ns".into()].into());
    assert!(short_prefix(&units, &us, &ru, &dicts).is_none());
}
