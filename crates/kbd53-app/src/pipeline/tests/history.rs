use super::*;

#[test]
fn configured_maximum_word_can_end_exactly_at_the_history_boundary() {
    let mut h = typing();
    h.state.cfg.detection.max_word_len = MAX_SENTENCE;
    h.state.buffer = build_buffer(&h.state.cfg, &h.state.layouts, US);
    let rule = kbd53_config::Rule {
        target: Some("ru+mac".into()),
        ..kbd53_config::Rule::keep("a".repeat(MAX_SENTENCE))
    };
    h.state.cfg.rules.entries.push(rule);
    h.state.detector.set_rules(crate::sources::word_rules(
        &h.state.cfg.rules,
        &h.state.layouts,
    ));
    h.type_keys(&[30; MAX_SENTENCE]);
    h.type_keys(&[57]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(257), Text("ф".repeat(MAX_SENTENCE) + " ")]
    );
}

#[test]
fn deleting_an_unknown_separator_and_toggling_twice_does_not_make_a_suffix_editable() {
    let mut h = typing();
    h.state.cfg.layouts.pairs = vec![["us".into(), "ru".into()]];
    h.state.layout_toggle_keys = vec![CAPS];
    h.type_keys(&[30, 30, 57, 14, CAPS, CAPS, 44, 57]);
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(7), Text("привет ".into())]
    );
}

#[test]
fn manual_correction_never_replaces_just_a_history_fragment() {
    let mut h = typing();
    h.state.cfg.general.auto = false;
    h.type_keys(&vec![57; MAX_SENTENCE - 2]);
    h.type_keys(&GHBDTN);
    assert_eq!(h.state.sentence_units.len(), MAX_SENTENCE);
    h.type_keys(&[PAUSE]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(6), Text("привет".into())]
    );

    let mut h = typing();
    h.type_keys(&vec![30; MAX_SENTENCE]);
    h.type_keys(&GHBDTN);
    h.type_keys(&[PAUSE, 57]);
    assert!(h.calls.lock().unwrap().is_empty());
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(7), Text("привет ".into())]
    );
}

#[test]
fn the_pending_command_expires_independently_of_the_word() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    let when = Instant::now();
    h.state.queue_shortcut(false, when);
    h.state.expire(when + EDIT_DEADLINE);
    assert!(h.state.pending.is_some());
    h.state
        .expire(when + EDIT_DEADLINE + Duration::from_nanos(1));
    assert!(h.state.pending.is_none());
    let boundary = h.state.sentence_last_event.unwrap() + SENTENCE_IDLE;
    h.state.expire(boundary);
    assert!(!h.state.sentence_units.is_empty());
    h.state.expire(boundary + Duration::from_nanos(1));
    assert!(h.state.sentence_units.is_empty());
    assert_eq!(h.state.manual_actions(), (true, false));
}

#[test]
fn idle_expires_a_multiword_undo_but_keeps_a_single_edit() {
    for (keys, available) in [
        (&GHBDTN[..], true),
        (&[34, 35, 48, 32, 20, 49, 57, 47, 48, 35][..], false),
    ] {
        let mut h = typing();
        h.state.cfg.general.auto = false;
        h.type_keys(keys);
        execute_convert(&mut h.state, RU).unwrap();
        let boundary = h.state.undo.as_ref().unwrap().when + SENTENCE_IDLE;
        h.state.expire(boundary);
        assert!(h.state.undo.is_some());
        h.state.expire(boundary + Duration::from_nanos(1));
        assert_eq!(h.state.undo.is_some(), available);
    }
}

#[test]
fn a_new_word_after_caps_can_begin_with_a_punctuation_key() {
    let mut h = typing();
    h.state.set_dictionary(RU, ["буфер".into()].into());
    h.state.cfg.general.auto = false;
    h.state.layout_toggle_keys = vec![CAPS];
    h.type_keys(&[35, 18, 38, 38, 24, 57, CAPS, CAPS]);
    h.type_keys(&[51, 18, 30, 20, 35, PAUSE]); // ",eath"
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(5), Text("буфер".into())]
    );
}

#[test]
fn a_typo_inside_a_retained_word_can_still_be_fixed() {
    let mut h = typing();
    h.state.layout_toggle_keys = vec![CAPS];
    h.type_keys(&GHBDTN[..3]);
    h.type_keys(&[22, CAPS, CAPS, 14]);
    h.type_keys(&GHBDTN[3..]);
    h.type_keys(&[PAUSE]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(6), Text("привет".into())]
    );
}

#[test]
fn backspace_stops_at_the_start_of_the_word_or_a_trailing_separator() {
    let mut h = typing();
    h.state.cfg.general.auto = false;
    h.type_keys(&GHBDTN[..2]);
    h.state.keep_last_word();
    h.type_keys(&[14]);
    assert_eq!(h.state.manual_actions(), (true, false));
    h.type_keys(&[14]);
    assert!(!h.state.has_history());
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    h.state.keep_last_word();
    h.type_keys(&[14, PAUSE]);
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn new_letters_never_extend_an_edited_word_or_a_word_in_another_layout() {
    for cycle in [false, true] {
        let mut h = typing();
        h.state.cfg.general.cycle_word = cycle;
        h.type_keys(&GHBDTN);
        if cycle {
            h.type_keys(&[PAUSE]);
        } else {
            h.state.keep_last_word();
        }
        *h.active.lock().unwrap() = if cycle { US } else { RU };
        h.type_keys(&[35]);
        assert_eq!(h.state.sentence_units.len(), 1);
        assert!(h.state.last_word.is_none());
    }
}

#[test]
fn retained_word_and_its_spaces_stay_within_the_history_limit() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    h.state.keep_last_word();
    h.type_keys(&vec![57; MAX_SENTENCE - GHBDTN.len()]);
    assert!(h.state.last_word.is_some());
    h.type_keys(&[57, PAUSE]);
    assert!(h.state.last_word.is_none());
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn an_idle_word_is_still_available_but_the_whole_phrase_expires() {
    let mut h = typing();
    h.state.cfg.general.auto = false;
    h.type_keys(&[35, 18, 38, 38, 24, 57]);
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    h.state.sentence_last_event = Some(Instant::now() - SENTENCE_IDLE - Duration::from_secs(60));
    h.state.expire(Instant::now());
    assert_eq!(apply_convert(&mut h.state).unwrap(), "nothing to convert");
    h.type_keys(&[PAUSE]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(7), Text("привет ".into())]
    );
}

#[test]
fn idle_cleanup_cannot_break_a_gesture_or_split_a_partly_typed_word() {
    let mut h = typing();
    h.state.cfg.general.hotkey = Hotkey::DoubleShift;
    h.type_keys(&GHBDTN[..3]);
    h.state.sentence_last_event = Some(Instant::now() - SENTENCE_IDLE);
    h.state.expire(Instant::now());
    h.type_keys(&GHBDTN[3..]);
    h.type_keys(&[42]);
    h.state.sentence_last_event = Some(Instant::now() - SENTENCE_IDLE);
    h.state.expire(Instant::now());
    h.type_keys(&[42]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(6), Text("привет".into())]
    );
}

#[test]
fn spaces_after_idle_or_cycling_preserve_the_visible_tail_only() {
    let mut h = typing();
    h.state.cfg.general.cycle_word = true;
    h.type_keys(&GHBDTN);
    h.state.sentence_last_event = Some(Instant::now() - SENTENCE_IDLE);
    h.state.expire(Instant::now());
    h.type_keys(&[52, 57, PAUSE, 57, PAUSE]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [
            Backspace(8),
            Text("привет. ".into()),
            Backspace(9),
            Text("ghbdtn.  ".into()),
        ]
    );
}

#[test]
fn caps_cancels_pending_auto_without_discarding_a_manual_correction() {
    let mut h = typing();
    h.state.layout_toggle_keys = vec![CAPS];
    h.type_keys(&GHBDTN);
    h.key(57, EventKind::Press, ModState::NONE);
    assert!(h.state.pending.is_some());
    h.key(CAPS, EventKind::Press, ModState::CAPS_LOCK);
    h.key(57, EventKind::Release, ModState::CAPS_LOCK);
    h.key(CAPS, EventKind::Release, ModState::NONE);
    h.type_keys(&[CAPS]);
    assert!(h.state.pending.is_none());
    assert!(h.calls.lock().unwrap().is_empty());
    h.type_keys(&[PAUSE]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(7), Text("привет ".into())]
    );
}

#[test]
fn moving_the_caret_or_changing_documents_invalidates_every_retained_edit() {
    // Include key-only navigation, selection, file and tab commands, and lost input.
    for (code, mods) in [
        (1, ModState::NONE),
        (14, ModState::NONE),
        (15, ModState::NONE),
        (28, ModState::NONE),
        (F12, ModState::NONE),
        (102, ModState::NONE),
        (103, ModState::NONE),
        (104, ModState::NONE),
        (105, ModState::SHIFT),
        (106, ModState::NONE),
        (107, ModState::NONE),
        (108, ModState::NONE),
        (109, ModState::NONE),
        (111, ModState::NONE),
        (15, ModState::CTRL),
        (24, ModState::CTRL),
        (47, ModState::CTRL),
        (109, ModState::CTRL),
        (105, ModState::ALT),
        (RawKeyEvent::POINTER, ModState::NONE),
        (RawKeyEvent::TOUCHPAD, ModState::NONE),
        (0, ModState::NONE),
    ] {
        let mut h = typing();
        h.state.cfg.general.cycle_word = true;
        h.state.layout_toggle_keys = vec![CAPS];
        h.type_keys(&GHBDTN);
        h.type_keys(&[PAUSE, CAPS, CAPS]);
        assert!(h.state.last_word.is_some() && h.state.undo.is_some());
        h.key(code, EventKind::Press, mods);
        h.key(code, EventKind::Release, ModState::NONE);
        h.type_keys(&[CAPS, CAPS, PAUSE]);
        assert_eq!(undo(&mut h.state).unwrap(), "nothing to undo");
        assert_eq!(
            *h.calls.lock().unwrap(),
            [Backspace(6), Text("привет".into())],
            "{code}"
        );
    }
}

#[test]
fn leaving_the_field_and_returning_without_typing_forgets_the_word() {
    for next in [
        Focus {
            token: 4,
            ..Focus::default()
        },
        Focus {
            restricted: true,
            ..Focus::default()
        },
    ] {
        let mut h = typing();
        h.state.layout_toggle_keys = vec![CAPS];
        h.type_keys(&GHBDTN);
        h.type_keys(&[CAPS, CAPS]);
        h.state.window = Box::new(TestWindow(next));
        h.state.check_idle_focus();
        assert!(!h.state.has_history());
        h.state.window = Box::new(TestWindow(Focus::default()));
        h.type_keys(&[PAUSE]);
        assert!(h.calls.lock().unwrap().is_empty());
    }
}

#[test]
fn idle_check_skips_active_gestures_and_the_switchers_own_menu() {
    struct Panel(Arc<Mutex<Vec<bool>>>);
    impl ActiveAppObserver for Panel {
        fn focus(&mut self) -> Result<Focus, PlatformError> {
            panic!("idle checks should allow time for the menu to open")
        }

        fn idle_focus(&mut self) -> Result<Focus, PlatformError> {
            Ok(Focus {
                restricted: true,
                ..Focus::default()
            })
        }

        fn on_panel(&self, event: Option<Instant>) -> bool {
            self.0.lock().unwrap().push(event.is_some());
            true
        }
    }

    let mut h = typing();
    h.state.window = Box::new(TestWindow(Focus {
        token: 4,
        ..Focus::default()
    }));
    h.state.check_idle_focus();
    assert_eq!(
        h.state.focus,
        Focus::default(),
        "no polling without history"
    );
    h.state.window = Box::new(TestWindow(Focus::default()));
    h.type_keys(&GHBDTN);
    h.key(42, EventKind::Press, ModState::SHIFT);
    h.state.window = Box::new(TestWindow(Focus {
        token: 4,
        ..Focus::default()
    }));
    h.state.check_idle_focus();
    assert!(h.state.has_history());
    h.key(42, EventKind::Release, ModState::NONE);
    h.state.queue_shortcut(false, Instant::now());
    h.state.check_idle_focus();
    assert!(h.state.has_history());
    let panel_probes = Arc::new(Mutex::new(Vec::new()));
    h.state.window = Box::new(Panel(panel_probes.clone()));
    h.type_keys(&[RawKeyEvent::POINTER]);
    h.type_keys(&[RawKeyEvent::TOUCHPAD]);
    h.state.check_idle_focus();
    assert_eq!(*panel_probes.lock().unwrap(), [true, true, false]);
    assert!(h.state.pending.is_none());
    assert!(h.state.has_history());
    h.state.window = Box::new(TestWindow(Focus::default()));
    h.type_keys(&[PAUSE]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(6), Text("привет".into())]
    );
}

#[test]
fn the_manual_command_checks_focus_and_pause_even_without_a_new_key() {
    for paused in [true, false] {
        let mut h = typing();
        h.type_keys(&GHBDTN);
        h.state.keep_last_word();
        h.state.paused = paused;
        if !paused {
            h.state.window = Box::new(TestWindow(Focus {
                token: 1,
                ..Focus::default()
            }));
        }
        assert!(apply_word(&mut h.state, 1).is_err());
        assert!(h.calls.lock().unwrap().is_empty());
        assert!(h.switches.lock().unwrap().is_empty());
    }
}

#[test]
fn changing_windows_in_the_same_app_invalidates_manual_conversion() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    h.state.window = Box::new(TestWindow(Focus {
        token: 2,
        ..Focus::default()
    }));
    h.type_keys(&[PAUSE]);
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.state.sentence_units.is_empty());
}

#[test]
fn private_or_blocklisted_text_never_enters_history() {
    for focus in [
        Focus {
            restricted: true,
            ..Focus::default()
        },
        Focus {
            app: Some(kbd53_platform::AppId("KeepOut".into())),
            ..Focus::default()
        },
        Focus::default(),
    ] {
        let mut h = typing();
        h.state.cfg.apps.blocklist = vec!["keepout".into()];
        h.state.window = Box::new(TestWindow(focus));
        h.type_keys(&GHBDTN);
        assert!(h.state.sentence_units.is_empty());
        h.type_keys(&[57, PAUSE]);
        assert!(h.calls.lock().unwrap().is_empty());
    }
}
