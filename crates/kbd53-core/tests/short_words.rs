//! Short-word extensions must account for the entire candidate and its physical keys.

mod common;

use common::{layouts, units, RU, US};
use kbd53_core::detector::{RuleAction, TargetError, WordRules};
use kbd53_core::rules::{russian_short_prefix, short_prefix_with_rules, Dictionaries};
use kbd53_core::{LayoutId, ReplacementPlan};

fn dictionaries() -> Dictionaries {
    let mut dicts = Dictionaries::new();
    // The distributed English dictionary accepts single letters as abbreviations.
    dicts.insert(
        US,
        "abcdefghijklmnopqrstuvwxyz"
            .chars()
            .map(|c| c.to_string())
            .chain(["plan", "hello", "vs"].map(String::from))
            .collect(),
    );
    dicts.insert(
        RU,
        [
            "и", "а", "в", "с", "к", "о", "у", "я", "ты", "не", "мы", "но",
        ]
        .map(String::from)
        .into(),
    );
    dicts
}

fn expected(text: &str) -> ReplacementPlan {
    ReplacementPlan {
        target: RU,
        text: text.into(),
        backspaces: text.chars().count(),
    }
}

#[test]
fn each_physical_pair_preserves_case_and_the_space() {
    let [us, ru] = layouts();
    let dicts = dictionaries();
    let rules = WordRules::default();
    for (typed, output) in [
        ("b ", "и "),
        ("f ", "а "),
        ("d ", "в "),
        ("c ", "с "),
        ("r ", "к "),
        ("j ", "о "),
        ("e ", "у "),
    ] {
        for (input, text) in [
            (typed.into(), output.into()),
            (typed.to_uppercase(), output.to_uppercase()),
        ] {
            let keys = units(&us, &input);
            assert_eq!(
                russian_short_prefix(&keys, &us, &ru, &dicts, &rules),
                Some(expected(&text)),
                "{input:?}"
            );
            // These exceptions must not leak into the default or deferred suffix path.
            assert_eq!(
                short_prefix_with_rules(&keys, &us, &ru, &dicts, &rules),
                None
            );
        }
    }
}

#[test]
fn a_conjunction_can_introduce_a_preposition_or_up_to_two_known_words() {
    let [us, ru] = layouts();
    let dicts = dictionaries();
    let rules = WordRules::default();
    for (input, text) in [
        ("b d ", "и в "),
        ("F c ", "А с "),
        ("b r ", "и к "),
        ("f j ", "а о "),
        ("b e ", "и у "),
        ("B z ", "И я "),
        ("f yt ", "а не "),
        ("b z yt ", "и я не "),
        ("F ns yt ", "А ты не "),
    ] {
        assert_eq!(
            russian_short_prefix(&units(&us, input), &us, &ru, &dicts, &rules),
            Some(expected(text)),
            "{input:?}"
        );
    }
}

#[test]
fn incomplete_or_ambiguous_chains_never_offer_a_partial_edit() {
    let [us, ru] = layouts();
    let dicts = dictionaries();
    let rules = WordRules::default();
    for input in [
        "",
        " ",
        "b",
        "bb",
        "b,",
        " b ",
        "b  ",
        "b  yt ",
        "b yt  ",
        "b z  yt ",
        "b d",
        "b yt",
        "b D ",
        "b Z ",
        "f Ns ",
        "b nS ",
        "b z Yt ",
        "d yt ",
        "c d ",
        "b f ",
        "f b ",
        "b d z ",
        "b z d ",
        "b z z z ",
        "b ns yt z ",
        "b xx yt ",
        "b vs ",
        "b vs yt ",
        "b 1 ",
        "b, z ",
        "plan b ",
        "a ",
        "i ",
        "z ",
        "yt ",
    ] {
        assert_eq!(
            russian_short_prefix(&units(&us, input), &us, &ru, &dicts, &rules),
            None,
            "{input:?}"
        );
    }
}

#[test]
fn every_space_must_be_unshifted_and_present_in_both_maps() {
    let [us, mut ru] = layouts();
    let dicts = dictionaries();
    let rules = WordRules::default();
    let keys = units(&us, "b z yt ");
    for (i, key) in keys.iter().enumerate() {
        if key.original == ' ' {
            let mut shifted = keys.clone();
            shifted[i].shift = true;
            assert_eq!(
                russian_short_prefix(&shifted, &us, &ru, &dicts, &rules),
                None
            );
        }
    }
    let space = keys[1].raw_code;
    for replacement in [Some('а'), None] {
        ru.map.insert_levels(space, replacement, Some(' '));
        assert_eq!(russian_short_prefix(&keys, &us, &ru, &dicts, &rules), None);
    }
}

#[test]
fn stale_strokes_wrong_glyphs_and_phonetic_articles_cannot_authorize_an_edit() {
    let [us, ru] = layouts();
    let dicts = dictionaries();
    let rules = WordRules::default();
    let keys = units(&us, "b d ");
    for key in &keys {
        // A stale source map must veto the edit even if the target still looks valid.
        let mut stale = us.clone();
        stale.map.insert(key.raw_code, 'x', 'X');
        assert_eq!(
            russian_short_prefix(&keys, &stale, &ru, &dicts, &rules),
            None
        );
    }
    for (typed, lower, upper) in [
        ('a', 'а', 'А'),
        ('i', 'и', 'И'),
        ('b', 'а', 'А'),
        ('b', 'И', 'и'),
    ] {
        let mut mapped = ru.clone();
        mapped
            .map
            .insert(us.map.encode(typed).unwrap().0, lower, upper);
        for input in [typed, typed.to_ascii_uppercase()] {
            let keys = units(&us, &format!("{input} "));
            assert_eq!(
                russian_short_prefix(&keys, &us, &mapped, &dicts, &rules),
                None
            );
        }
    }
}

#[test]
fn both_languages_distinct_layouts_and_target_spellings_are_required() {
    let [us, ru] = layouts();
    let keys = units(&us, "b ");
    let rules = WordRules::default();
    let mut dicts = dictionaries();
    let mut source = us.clone();
    source.language = "de".into();
    let mut target = ru.clone();
    target.language.clear();
    assert_eq!(
        russian_short_prefix(&keys, &source, &ru, &dicts, &rules),
        None
    );
    assert_eq!(
        russian_short_prefix(&keys, &us, &target, &dicts, &rules),
        None
    );
    source = us.clone();
    source.id = LayoutId(9);
    assert_eq!(
        russian_short_prefix(&keys, &source, &ru, &dicts, &rules),
        None
    );
    source.id = RU;
    assert_eq!(
        russian_short_prefix(&keys, &source, &ru, &dicts, &rules),
        None
    );
    target = ru.clone();
    target.id = LayoutId(9);
    assert_eq!(
        russian_short_prefix(&keys, &us, &target, &dicts, &rules),
        None
    );
    dicts.insert(RU, ["и".into()].into());
    for input in ["f ", "b d ", "b yt "] {
        assert_eq!(
            russian_short_prefix(&units(&us, input), &us, &ru, &dicts, &rules),
            None
        );
    }
}

#[test]
fn respect_rules_on_the_lead_preposition_and_each_following_word() {
    let [us, ru] = layouts();
    let dicts = dictionaries();
    for (input, pattern, prefix, action) in [
        ("B ", "b", false, RuleAction::Keep),
        ("b ", "B", true, RuleAction::Use(RU)),
        ("f d ", "d", false, RuleAction::Keep),
        ("b z yt ", "z", false, RuleAction::Use(US)),
        ("b z yt ", "y", true, RuleAction::Keep),
        (
            "f ns ",
            "ns",
            false,
            RuleAction::Unavailable(TargetError::Missing),
        ),
    ] {
        let mut rules = WordRules::default();
        rules.insert(pattern, prefix, action);
        assert_eq!(
            russian_short_prefix(&units(&us, input), &us, &ru, &dicts, &rules),
            None,
            "{input:?}"
        );
    }
}

#[test]
fn a_lone_z_after_an_english_word_can_be_a_label() {
    let [us, ru] = layouts();
    let dicts = dictionaries();
    let rules = WordRules::default();
    for input in ["plan Z ", "Plan z ", "hello  Z  ", "a plan Z "] {
        assert_eq!(
            short_prefix_with_rules(&units(&us, input), &us, &ru, &dicts, &rules),
            None,
            "{input:?}"
        );
    }
    for (input, text) in [
        ("Z ", "Я "),
        ("x z ", "я "),
        ("unknown z ", "я "),
        ("plan yt ", "не "),
        ("hello Z yt ", "Я не "),
        ("hello z  ns ", "я  ты "),
    ] {
        assert_eq!(
            short_prefix_with_rules(&units(&us, input), &us, &ru, &dicts, &rules),
            Some(expected(text)),
            "{input:?}"
        );
    }
}
