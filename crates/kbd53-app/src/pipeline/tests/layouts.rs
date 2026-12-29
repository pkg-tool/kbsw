use super::*;

// typing() uses RU for the Mac variant. Keep a separate ID for standard Russian.
const STANDARD: LayoutId = LayoutId(4);
const GERMAN: LayoutId = LayoutId(8);

fn auto_pair(h: &mut TestHarness, target: &str) {
    let state = &mut h.state;
    state.cfg.layouts.pairs = vec![["us".into(), target.into()]];
    state.buffer = build_buffer(&state.cfg, &state.layouts, state.current_layout);
}

#[test]
fn input_examples_match_actual_edits_and_leave_a_partial_word_alone() {
    for (from, to, id) in [
        (US, RU, "ru"),
        (RU, US, "en"),
        (RU, GERMAN, "de"),
        (US, GERMAN, "de_y"),
        (GERMAN, US, "en_z"),
    ] {
        for auto in [true, false] {
            let mut h = typing_with_german();
            *h.active.lock().unwrap() = from;
            let s = &mut h.state;
            s.cfg.general.auto = auto;
            let pair =
                [from, to].map(|id| find_layout(&s.layouts, id).unwrap().display_name.clone());
            s.cfg.layouts.manual = pair.to_vec();
            s.cfg.layouts.pairs = vec![pair];
            s.detector = build_detector(&s.cfg, &s.layouts, &[]);
            s.buffer = build_buffer(&s.cfg, &s.layouts, from);
            let (input, output) = crate::sources::preview::example(id).unwrap();
            let source = find_layout(&s.layouts, from).unwrap();
            let mut keys: Vec<_> = input
                .chars()
                .map(|ch| source.map.encode(ch).unwrap().0)
                .collect();
            keys.push(if auto { 57 } else { PAUSE });
            h.type_keys(&keys[..2]);
            assert_eq!(h.state.input_example(Some(from), true), id);
            h.type_keys(&keys[2..]);
            let expected = if auto {
                format!("{output} ")
            } else {
                output.to_owned()
            };
            let erased = u32::try_from(input.chars().count()).unwrap() + u32::from(auto);
            assert_eq!(
                *h.calls.lock().unwrap(),
                [Backspace(erased), Text(expected)]
            );
            assert_eq!(h.state.current_layout, to);
        }
    }
}

#[test]
fn input_examples_follow_the_active_layout_pairs_and_manual_order() {
    let mut h = typing_with_german();
    auto_pair(&mut h, "de");
    let s = &mut h.state;
    s.detector = build_detector(&s.cfg, &s.layouts, &[]);
    assert_eq!(s.input_example(Some(US), false), "de_y");
    assert_eq!(s.input_example(Some(GERMAN), true), "en_z");
    assert_eq!(s.input_example(Some(RU), true), "none");

    // Order is US, DE, RU. Cycling goes to DE even with a Russian dictionary hit.
    s.cfg.general.auto = false;
    assert_eq!(s.input_example(Some(US), true), "de_y");
    assert_eq!(s.input_example(Some(RU), true), "en");
    s.cfg.general.cycle_word = false;
    assert_eq!(s.input_example(Some(US), true), "ru");
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
}

#[test]
fn input_examples_do_not_guess_on_ambiguous_pairs_or_unavailable_shortcuts() {
    let mut h = typing_with_german();
    let s = &mut h.state;
    s.set_dictionary(GERMAN, ["ghbdtn".into()].into());
    s.cfg.layouts.manual = vec!["de".into(), "ru+mac".into()];
    assert_eq!(s.input_example(Some(US), true), "none");
    assert_eq!(s.input_example(Some(RU), true), "en");
    s.cfg.apps.manual_only.push("editor".into());
    assert_eq!(s.input_example(Some(US), true), "none");
    assert_eq!(s.input_example(Some(RU), true), "de");
    assert_eq!(s.input_example(Some(RU), false), "none");
    s.cfg.general.hotkey = Hotkey::Off;
    assert_eq!(s.input_example(Some(RU), true), "none");
}

#[test]
fn input_examples_require_a_known_active_layout_and_enabled_corrections() {
    let mut s = typing().state;
    assert_eq!(s.input_example(None, true), "none");
    assert_eq!(s.input_example(Some(LayoutId(99)), true), "none");
    s.cfg.detection.allow_retype = false;
    assert_eq!(s.input_example(Some(US), true), "none");
    s.cfg.general.auto = false;
    assert_eq!(s.input_example(Some(US), true), "ru");
    s.focus.restricted = true;
    assert_eq!(s.input_example(Some(US), true), "none");
    s.focus.restricted = false;
    s.paused = true;
    assert_eq!(s.input_example(Some(US), true), "none");
    s.paused = false;
    s.layouts_changed = true;
    assert_eq!(s.input_example(Some(US), true), "none");
}

fn russian_variants() -> TestHarness {
    let mut h = typing();
    h.state.layouts.insert(
        1,
        Layout {
            id: STANDARD,
            code: "ru".into(),
            language: "ru".into(),
            display_name: "ru".into(),
            map: kbd53_linux::keymap::build_for_code("ru").unwrap(),
        },
    );
    h.state.set_dictionary(STANDARD, ["привет".into()].into());
    h.state.buffer = build_buffer(&h.state.cfg, &h.state.layouts, US);
    h
}

#[test]
fn automatic_pair_resolves_the_shift_seven_separator_only_for_an_exact_variant() {
    for (pair, target, text) in [
        (None, US, None),
        (Some("ru"), US, None),
        (Some("=ru"), STANDARD, Some("привет?")),
        (Some("ru+mac"), RU, Some("привет.")),
    ] {
        let mut h = russian_variants();
        if let Some(pair) = pair {
            auto_pair(&mut h, pair);
        }
        h.type_keys(&GHBDTN);
        h.key(8, EventKind::Press, ModState::SHIFT);
        h.key(8, EventKind::Release, ModState::NONE);
        h.state.finish_pending().unwrap();
        assert_eq!(h.state.current_layout, target, "{pair:?}");
        let calls = h.calls.lock().unwrap();
        if let Some(text) = text {
            assert_eq!(*calls, [Backspace(7), Text(text.into())]);
        } else {
            assert!(calls.is_empty() && h.switches.lock().unwrap().is_empty());
        }
    }
}

#[test]
fn automatic_pair_applies_in_reverse_without_enabling_the_other_variant() {
    for (source, pair, enabled) in [
        (STANDARD, "=ru", true),
        (RU, "=ru", false),
        (STANDARD, "ru+mac", false),
        (RU, "ru+mac", true),
        (RU, "ru", true),
        (STANDARD, "missing", false),
    ] {
        let mut h = russian_variants();
        auto_pair(&mut h, pair);
        *h.active.lock().unwrap() = source;
        h.type_keys(&[35, 18, 38, 38, 24, 57]); // руддщ and a space
        if enabled {
            assert_eq!(h.state.current_layout, US);
            assert_eq!(
                *h.calls.lock().unwrap(),
                [Backspace(6), Text("hello ".into())]
            );
        } else {
            assert_eq!(h.state.current_layout, source);
            assert!(h.calls.lock().unwrap().is_empty());
        }
    }
}

#[test]
fn switching_from_an_excluded_layout_refreshes_boundaries_only_once() {
    let mut h = typing_with_german();
    h.state.current_layout = RU;
    auto_pair(&mut h, "de");
    // On the Russian keyboard the comma key is a letter. With US active
    // the allowed destinations are all Latin and the comma ends a word.
    h.type_keys(&[21, 22]); // yu
    assert_eq!(h.state.current_layout, US);
    sync_layout_context(&mut h.state, US);
    h.type_keys(&[19, 51]); // yur, → zur,
    assert_eq!(*h.switches.lock().unwrap(), [GERMAN]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(4), Text("zur,".into())]
    );
}

#[test]
fn excluded_russian_letter_does_not_hide_the_comma_boundary_in_a_us_german_pair() {
    let mut h = typing_with_german();
    auto_pair(&mut h, "de");
    h.state.cfg.layouts.manual = vec!["us".into(), "ru+mac".into()];
    h.type_keys(&[21, 22, 19, 51]); // yur, → zur, (the same comma key types б in Russian)
    assert_eq!(*h.switches.lock().unwrap(), [GERMAN]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(4), Text("zur,".into())]
    );
}

#[test]
fn word_shortcut_skips_an_unchecked_layout_but_explicit_switch_and_undo_can_restore_it() {
    for cycle in [false, true] {
        let mut h = typing_with_german();
        h.state.cfg.general.cycle_word = cycle;
        h.state.cfg.layouts.manual = vec!["us".into(), "ru+mac".into()];
        auto_pair(&mut h, "de");
        h.type_keys(&GHBDTN);
        h.state.keep_last_word();
        edit::switch(&mut h.state, GERMAN).unwrap();
        h.type_keys(&[PAUSE]);
        assert_eq!(
            *h.calls.lock().unwrap(),
            [Backspace(6), Text("привет".into())]
        );
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert_eq!(*h.switches.lock().unwrap(), [GERMAN, RU, US, GERMAN]);
        assert_eq!(h.calls.lock().unwrap().last(), Some(&Text("ghbdtn".into())));
    }
}

#[test]
fn manual_ids_keep_desktop_order_when_a_source_is_missing() {
    let mut h = typing_with_german();
    h.state.cfg.layouts.manual = ["ru+mac", "missing", "de", "us"].map(String::from).into();
    h.type_keys(&[21, PAUSE, PAUSE, PAUSE]); // y → z → н → y
    assert_eq!(*h.switches.lock().unwrap(), [GERMAN, RU, US]);
}

#[test]
fn one_shot_word_shortcut_ignores_a_dictionary_hit_in_an_unchecked_layout() {
    let mut h = typing_with_german();
    h.state.cfg.general.cycle_word = false;
    h.state.cfg.layouts.manual = vec!["us".into(), "de".into()];
    h.type_keys(&GHBDTN);
    h.type_keys(&[PAUSE]);
    assert_eq!(*h.switches.lock().unwrap(), [GERMAN]);
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn missing_target_or_unchecked_source_disables_the_word_shortcut() {
    // Only ru+mac is installed. Manual IDs do not match by base name.
    for pair in [["us", "ru"], ["de", "ru+mac"]] {
        let mut h = typing_with_german();
        h.state.cfg.layouts.manual = pair.map(String::from).into();
        h.type_keys(&GHBDTN);
        assert!(!h.state.manual_actions().0);
        h.type_keys(&[PAUSE]);
        assert_eq!(h.state.hint.unwrap().1, "excluded");
        assert!(h.calls.lock().unwrap().is_empty());
        assert!(h.switches.lock().unwrap().is_empty());
    }
}

#[test]
fn excluding_a_word_target_does_not_exclude_it_from_phrase_conversion() {
    let mut h = typing_with_german();
    h.state.cfg.general.auto = false;
    h.state.cfg.general.cycle_word = false;
    h.state.cfg.layouts.manual = vec!["us".into(), "de".into()];
    h.type_keys(&GHBDTN);
    h.type_keys(&[57, 47, 48, 35]); // vbh
    apply_convert(&mut h.state).unwrap();
    assert_eq!(h.state.current_layout, RU);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(10), Text("привет мир".into())]
    );
}
