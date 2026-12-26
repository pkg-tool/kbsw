use super::*;

const GERMAN: LayoutId = LayoutId(8);

fn option_selection() -> TestHarness {
    let mut h = typing();
    h.state.cfg.general.hotkey = Hotkey::DoubleShift;
    h.state.cfg.general.case_hotkey = Hotkey::DoubleRightOption;
    h.state.window = Box::new(Selected::new("Hello"));
    highlight(&mut h);
    h
}

#[test]
fn right_option_waits_for_a_complete_pair_and_preserves_undo() {
    let mut h = option_selection();
    h.type_keys(&[100]);
    h.key(100, EventKind::Press, ModState::ALT);
    assert!(h.calls.lock().unwrap().is_empty());
    h.key(100, EventKind::Release, ModState::NONE);
    assert_eq!(*h.calls.lock().unwrap(), [Text("HELLO".into())]);
    h.type_keys(&[100, 100, 54, 54]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Text("HELLO".into()), Backspace(5), Text("Hello".into())]
    );
    assert!(h.switches.lock().unwrap().is_empty());
}

#[test]
fn option_does_not_replace_a_recalled_word_or_merge_with_shift() {
    let mut h = typing();
    h.state.cfg.general.hotkey = Hotkey::DoubleShift;
    h.state.cfg.general.case_hotkey = Hotkey::DoubleRightOption;
    h.type_keys(&GHBDTN);
    h.type_keys(&[100, 100, 42, 100, 42]);
    assert!(h.calls.lock().unwrap().is_empty());
    h.type_keys(&[42]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(6), Text("привет".into())]
    );
}

#[test]
fn chords_repeats_a_different_side_and_stale_taps_cannot_change_case() {
    for pair in [[56, 56], [56, 100], [100, 56]] {
        let mut h = option_selection();
        h.type_keys(&pair);
        assert!(h.calls.lock().unwrap().is_empty());
    }

    for (down, up) in [
        (ModState::NONE, ModState::NONE),
        (ModState::ALT | ModState::SHIFT, ModState::NONE),
        (ModState::ALT, ModState::ALT),
    ] {
        let mut h = option_selection();
        h.type_keys(&[100]);
        h.key(100, EventKind::Press, down);
        h.key(100, EventKind::Release, up);
        assert!(h.calls.lock().unwrap().is_empty());
        assert!(h.state.pending.is_none());
        assert!(h.state.modifier_tap.is_none());
    }

    let mut h = option_selection();
    h.type_keys(&[100]);
    h.key(100, EventKind::Press, ModState::ALT);
    h.key(100, EventKind::Repeat, ModState::ALT);
    h.key(100, EventKind::Release, ModState::NONE);
    assert!(h.calls.lock().unwrap().is_empty());

    for delays in [[0, 331, 340, 350], [0, 10, 341, 351], [0, 10, 20, 351]] {
        let mut h = option_selection();
        let start = Instant::now();
        for (i, ms) in delays.into_iter().enumerate() {
            let down = i % 2 == 0;
            h.state
                .on_key(RawKeyEvent {
                    raw_code: 100,
                    kind: if down {
                        EventKind::Press
                    } else {
                        EventKind::Release
                    },
                    modifiers: if down { ModState::ALT } else { ModState::NONE },
                    timestamp: start + Duration::from_millis(ms),
                })
                .unwrap();
        }
        assert!(h.calls.lock().unwrap().is_empty());
    }
}

#[test]
fn option_is_opt_in_and_never_resurrects_a_selection() {
    let mut h = option_selection();
    h.state.cfg.general.case_hotkey = Hotkey::Off;
    h.type_keys(&[100, 100]);
    assert!(h.calls.lock().unwrap().is_empty());

    let mut h = option_selection();
    h.type_keys(&[100]);
    h.key(100, EventKind::Press, ModState::ALT);
    h.key(14, EventKind::Press, ModState::ALT);
    h.key(14, EventKind::Release, ModState::ALT);
    h.key(100, EventKind::Release, ModState::NONE);
    h.type_keys(&[100, 100]);
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.state.selection_gesture.is_none());

    let mut h = option_selection();
    h.type_keys(&[100]);
    h.state.observe_focus(Focus {
        token: 5,
        ..Focus::default()
    });
    h.type_keys(&[100, 100]);
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn case_follows_the_highlight_and_undo_counts_result_scalars() {
    for (initial, changed, layout) in [
        ("hello!", "HELLO!", US),
        ("HELLO!", "hello!", US),
        ("Привет", "ПРИВЕТ", RU),
        ("ёлКа", "ЁЛКА", RU),
        ("straße", "STRASSE", GERMAN),
        ("ß", "SS", GERMAN),
    ] {
        let mut h = typing_with_german();
        h.state.cfg.general.case_hotkey = Hotkey::F12;
        *h.active.lock().unwrap() = layout;
        h.state.window = Box::new(Selected::new(initial));
        highlight(&mut h);
        h.state.hint = Some((Instant::now(), "case-layout"));
        h.type_keys(&[F12, F12]);
        assert!(h.state.hint.is_none());
        assert_eq!(h.state.statistics.corrections, 1);
        assert_eq!(
            *h.calls.lock().unwrap(),
            [Text(changed.into())],
            "{initial}"
        );
        assert!(h.state.selection_gesture.is_none());
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert_eq!(
            *h.calls.lock().unwrap(),
            [
                Text(changed.into()),
                Backspace(changed.chars().count() as u32),
                Text(initial.into()),
            ]
        );
        assert_eq!(h.state.current_layout, layout);
        assert!(h.switches.lock().unwrap().is_empty());
    }
}

#[test]
fn case_rejects_an_unsafe_range_or_an_edit_it_cannot_undo() {
    for (text, layout) in [
        ("", US),
        ("1234", US),
        ("private\nline", US),
        ("Привет", US),
        ("Hello🦀", US),
        (&"a".repeat(257), US),
        (&"ß".repeat(129), GERMAN),
    ] {
        let mut h = typing_with_german();
        h.state.window = Box::new(Selected::new(text));
        h.state.cfg.general.case_hotkey = Hotkey::F12;
        h.type_keys(&GHBDTN);
        *h.active.lock().unwrap() = layout;
        highlight(&mut h);
        h.type_keys(&[F12]);
        assert!(h.calls.lock().unwrap().is_empty(), "{text}");
        assert!(h.switches.lock().unwrap().is_empty());
        assert!(h.state.undo.is_none());
        assert!(h.state.selection_gesture.is_none());
    }
    let mut h = typing();
    let mut changed = Selected::new("one");
    changed.reads[1] = Some(range("two", 5));
    h.state.window = Box::new(changed);
    highlight(&mut h);
    assert!(edit::change_case(&mut h.state).is_err());
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn a_failed_reservation_cannot_read_the_highlight_or_change_the_word() {
    struct Occupied(Shortcuts);
    impl ActiveAppObserver for Occupied {
        fn active_shortcuts(&self, _: Shortcuts) -> Shortcuts {
            self.0
        }
        fn focus(&mut self) -> Result<Focus, PlatformError> {
            Ok(Focus::default())
        }
        fn selection(
            &mut self,
            _: &Focus,
            _: SelectionGesture,
        ) -> Result<Option<Selection>, PlatformError> {
            panic!("must not read the field");
        }
    }
    let mut h = typing();
    h.state.cfg.general.case_hotkey = Hotkey::F12;
    let word_only = Shortcuts {
        word: Some(PAUSE),
        case: None,
    };
    let case_only = Shortcuts {
        word: None,
        case: Some(F12),
    };
    h.state.window = Box::new(Occupied(word_only));
    let missing = h.state.unavailable_shortcuts();
    assert_eq!(missing, case_only);
    assert_eq!(h.state.status_hint(missing), "case-unavailable");
    h.state.hint = Some((Instant::now(), "ambiguous"));
    assert_eq!(h.state.status_hint(missing), "ambiguous");
    h.state.expire(Instant::now() + Duration::from_secs(8));
    assert_eq!(h.state.status_hint(missing), "case-unavailable");
    highlight(&mut h);
    h.type_keys(&[F12]);
    assert!(h.calls.lock().unwrap().is_empty());
    // The same F12 is still reported in its previous role during a swap.
    h.state.window = Box::new(Occupied(case_only));
    h.state.cfg.general.hotkey = Hotkey::F12;
    h.state.cfg.general.case_hotkey = Hotkey::Off;
    let missing = h.state.unavailable_shortcuts();
    assert_eq!(
        missing,
        Shortcuts {
            word: Some(F12),
            case: None
        }
    );
    assert_eq!(h.state.status_hint(missing), "word-unavailable");
    highlight(&mut h);
    h.type_keys(&[F12]);
    assert!(h.state.selection_gesture.is_none());
    h.type_keys(&GHBDTN);
    h.type_keys(&[F12]);
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(!h.state.has_history());
    h.state.cfg.general.hotkey = Hotkey::DoubleShift;
    assert_eq!(h.state.status_hint(h.state.unavailable_shortcuts()), "none");
    h.type_keys(&GHBDTN);
    h.type_keys(&[42, 42]);
    assert_eq!(h.state.statistics.corrections, 1);
    h.state.cfg.general.hotkey = Hotkey::F12;
    h.key(F12, EventKind::Press, ModState::SHIFT);
    assert!(h.state.pending.is_none());
    assert!(!h.state.has_history());
    assert!(h.state.undo.is_none());
}
