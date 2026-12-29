use super::*;
use kbd53_core::detector::{RuleAction, WordRules};

// Send physical strokes in one burst so a following word can still pull
// an earlier, deferred correction into the same edit.
fn type_us(h: &mut TestHarness, text: &str) {
    for ch in text.chars() {
        let (code, shift) = h.state.layouts[0].map.encode(ch).unwrap();
        let mods = if shift {
            ModState::SHIFT
        } else {
            ModState::NONE
        };
        h.key(code, EventKind::Press, mods);
        h.key(code, EventKind::Release, ModState::NONE);
    }
    h.state.finish_pending().unwrap();
}

#[test]
fn structured_values_do_not_change_the_text_or_keyboard() {
    let mut changed = Vec::new();
    for text in [
        "x = ghbdtn ",
        "name=  ghbdtn ",
        "name = \"ghbdtn\" ",
        "foo_bar = ghbdtn! ",
        "select * from ghbdtn ",
        "SELECT   *  FROM  ghbdtn ",
        "git add ghbdtn ",
        "try git add ghbdtn ",
        "{\"id\": \"ghbdtn\"} ",
        "{ \"id\": \"ghbdtn\", ",
        "x=ghbdtn ",
        "name=\"ghbdtn\" ",
        "{\"id\":\"ghbdtn\"} ",
        "`ghbdtn` ",
    ] {
        let mut h = typing();
        type_us(&mut h, text);
        if !take_calls(&h).is_empty()
            || !h.switches.lock().unwrap().is_empty()
            || h.state.undo.is_some()
        {
            changed.push(text);
        }
    }
    assert!(changed.is_empty(), "{changed:?}");
}

#[test]
fn a_backtick_pair_can_enclose_code_even_when_the_key_produces_a_letter() {
    let preview = |h: &TestHarness, sample| {
        crate::sources::preview::describe(
            &h.state.cfg,
            &h.state.layouts,
            h.state.detector.dictionaries(),
            US,
            sample,
        )
    };
    let standard_ru = || {
        let mut layouts = typing().state.layouts;
        layouts[1].display_name = "ru".into();
        layouts[1].map = kbd53_linux::keymap::build_for_code("ru").unwrap();
        let mut dicts = Dictionaries::new();
        dicts.insert(RU, HashSet::from(["привет".into(), "ёжик".into()]));
        let mut h = test_harness(layouts, US, dicts);
        h.state.wait_release = true;
        h
    };
    for text in ["`ghbdtn` ", "`ghbdtn`. ", "`ghbdtn`! "] {
        let mut h = standard_ru();
        let label = preview(&h, text);
        assert!(
            label.contains(kbd53_i18n::text::preview_unchanged()),
            "{text}: {label}"
        );
        type_us(&mut h, text);
        assert_eq!(take_calls(&h), [], "{text}");
    }
    let mut h = standard_ru();
    assert!(preview(&h, "`;br ").contains("ёжик"));
    type_us(&mut h, "`;br ");
    assert_eq!(take_calls(&h), [Backspace(5), Text("ёжик ".into())]);
}

#[test]
fn ambiguous_words_quotes_and_punctuation_still_allow_correction() {
    for (text, result) in [
        ("ghbdtn ", "привет "),
        ("ghbdtn! ", "привет! "),
        ("please select ghbdtn ", "привет "),
        ("from ghbdtn ", "привет "),
        ("* from ghbdtn ", "привет "),
        ("add ghbdtn ", "привет "),
        ("git ghbdtn ", "привет "),
        ("I said \"ghbdtn\"! ", "привет\"! "),
        ("I wrote \"my friends\": ghbdtn ", "привет "),
        ("note: ghbdtn ", "привет "),
        ("= ghbdtn ", "привет "),
        ("like == ghbdtn ", "привет "),
        ("target ghbdtn ", "привет "),
    ] {
        let mut h = typing();
        type_us(&mut h, text);
        assert_eq!(
            take_calls(&h),
            [
                Backspace(result.chars().count() as u32),
                Text(result.into())
            ],
            "{text}"
        );
    }
}

#[test]
fn an_argument_cannot_join_a_later_reversible_correction() {
    for text in [
        "x = ghbdtn vbh ",
        "select * from ghbdtn vbh ",
        "git add ghbdtn vbh ",
        "git add z vbh ",
        "select * from z vbh ",
        "ghbdtn git add ghbdtn vbh ",
    ] {
        let mut h = typing();
        h.state.cfg.general.short_words = true;
        type_us(&mut h, text);
        assert_eq!(
            take_calls(&h),
            [Backspace(4), Text("мир ".into())],
            "{text}"
        );
        undo(&mut h.state).unwrap();
        assert_eq!(
            take_calls(&h),
            [Backspace(4), Text("vbh ".into())],
            "{text}"
        );
    }
}

#[test]
fn an_explicit_rule_or_manual_shortcut_keeps_its_priority() {
    let mut h = typing();
    h.state.cfg.general.hotkey = Hotkey::F12;
    type_us(&mut h, "x = ghbdtn ");
    assert!(take_calls(&h).is_empty());
    h.type_keys(&[F12]);
    assert_eq!(take_calls(&h), [Backspace(7), Text("привет ".into())]);

    for (pattern, prefix) in [("ghbdtn", false), ("ghb", true)] {
        let mut h = typing();
        let mut rules = WordRules::default();
        rules.insert(pattern, prefix, RuleAction::Use(RU));
        h.state.detector.set_rules(rules);
        type_us(&mut h, "x = ghbdtn ");
        assert_eq!(take_calls(&h), [Backspace(7), Text("привет ".into())]);
    }
}
