use super::*;

const GERMAN: LayoutId = LayoutId(8);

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
