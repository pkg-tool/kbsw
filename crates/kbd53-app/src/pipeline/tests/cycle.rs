use super::*;

#[test]
fn configured_shortcut_cycles_only_the_last_word_and_undo_reverses_one_step() {
    for (hotkey, keys) in [
        (Hotkey::DoubleShift, &[42, 42][..]),
        (Hotkey::Pause, &[PAUSE][..]),
        (Hotkey::F12, &[F12][..]),
    ] {
        let mut h = typing();
        h.state.cfg.general.cycle_word = true;
        h.state.cfg.general.hotkey = hotkey;
        h.state.cfg.general.auto = false;
        h.type_keys(&[35, 18, 38, 38, 24, 57]);
        h.type_keys(&GHBDTN);
        h.type_keys(&[52, 57, 57]);
        for _ in 0..3 {
            h.type_keys(keys);
        }
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert_eq!(undo(&mut h.state).unwrap(), "nothing to undo");
        assert_eq!(
            *h.calls.lock().unwrap(),
            [
                Backspace(9),
                Text("привет.  ".into()),
                Backspace(9),
                Text("ghbdtn.  ".into()),
                Backspace(9),
                Text("привет.  ".into()),
                Backspace(9),
                Text("ghbdtn.  ".into()),
            ],
            "{hotkey:?}"
        );
        assert_eq!(*h.switches.lock().unwrap(), [RU, US, RU, US]);
    }
}

#[test]
fn cycle_waits_for_a_gap_and_undo_keeps_the_intermediate_word() {
    for (hotkey, keys) in [
        (Hotkey::DoubleShift, &[42, 42, 42, 42][..]),
        (Hotkey::Pause, &[PAUSE, PAUSE][..]),
        (Hotkey::F12, &[F12, F12][..]),
    ] {
        let mut h = typing();
        h.state.cfg.general.cycle_word = true;
        h.state.cfg.general.hotkey = hotkey;
        h.type_keys(&GHBDTN);
        let mut now = Instant::now();
        for (i, &code) in keys.iter().enumerate() {
            for kind in [EventKind::Press, EventKind::Release] {
                let shifted = code == 42 && kind == EventKind::Press;
                h.state
                    .on_key(RawKeyEvent {
                        raw_code: code,
                        kind,
                        modifiers: if shifted {
                            ModState::SHIFT
                        } else {
                            ModState::NONE
                        },
                        timestamp: now,
                    })
                    .unwrap();
                let deadline = h.state.pending.as_ref().and_then(|p| p.ready);
                if kind == EventKind::Press || i == 0 && code == 42 {
                    assert_eq!(deadline, None);
                } else {
                    assert_eq!(deadline, Some(now + Duration::from_millis(40)));
                }
                assert!(h.switches.lock().unwrap().is_empty());
                assert!(h.calls.lock().unwrap().is_empty());
                now += Duration::from_millis(20);
            }
        }
        h.state.finish_pending().unwrap();
        assert_eq!(h.state.current_layout, US, "{hotkey:?}");
        assert!(h.switches.lock().unwrap().is_empty());
        assert!(h.calls.lock().unwrap().is_empty());
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert_eq!(
            *h.calls.lock().unwrap(),
            [Backspace(6), Text("привет".into())]
        );
    }
}

#[test]
fn cycle_never_replays_a_shortcut_after_new_text_or_navigation() {
    for code in [30, 105, RawKeyEvent::POINTER, 0] {
        let mut h = typing();
        h.state.cfg.general.cycle_word = true;
        h.type_keys(&GHBDTN);
        h.key(PAUSE, EventKind::Press, ModState::NONE);
        h.key(PAUSE, EventKind::Release, ModState::NONE);
        assert!(h.state.pending.as_ref().unwrap().ready.is_some());
        h.type_keys(&[code]);
        h.state.finish_pending().unwrap();
        assert!(h.switches.lock().unwrap().is_empty());
        assert!(h.calls.lock().unwrap().is_empty());
    }
}

fn interrupted_cycle() -> TestHarness {
    let mut h = typing();
    h.state.cfg.general.cycle_word = true;
    h.type_keys(&GHBDTN);
    queue_input_on_switch(&mut h);
    h.type_keys(&[PAUSE]);
    assert_eq!(h.state.current_layout, RU);
    assert!(h.calls.lock().unwrap().is_empty());
    let pending = h.state.pending.as_ref().unwrap();
    assert_eq!(pending.original_keyboard, Some(US));
    assert_eq!(pending.ready, None);
    h.state.processed = 1;
    h
}

#[test]
fn repeat_during_switch_finishes_the_cycle_without_erasing_the_word() {
    let mut h = interrupted_cycle();
    h.type_keys(&[PAUSE]);
    assert!(h.calls.lock().unwrap().is_empty());
    assert_eq!(h.state.current_layout, US);
    assert_eq!(undo(&mut h.state).unwrap(), "undone");
    assert_eq!(h.state.current_layout, RU);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(6), Text("привет".into())]
    );
}

#[test]
fn undo_during_switch_restores_the_original_keyboard_without_text_events() {
    let mut h = interrupted_cycle();
    h.key(42, EventKind::Press, ModState::SHIFT);
    h.key(PAUSE, EventKind::Press, ModState::SHIFT);
    h.key(PAUSE, EventKind::Release, ModState::SHIFT);
    h.key(42, EventKind::Release, ModState::NONE);
    assert!(h.calls.lock().unwrap().is_empty());
    assert_eq!(h.state.current_layout, US);
    assert!(h.state.pending.is_none() && !h.state.has_history());
}

#[test]
fn focus_movement_and_typing_veto_a_retry_after_switching() {
    for next in [30, 105, RawKeyEvent::POINTER, 0, PAUSE] {
        let mut h = interrupted_cycle();
        if next == PAUSE {
            h.state.window = Box::new(TestWindow(Focus {
                token: 7,
                ..Focus::default()
            }));
        }
        h.type_keys(&[next]);
        h.state.finish_pending().unwrap();
        assert!(h.calls.lock().unwrap().is_empty());
        assert_eq!(*h.switches.lock().unwrap(), [RU]);
        assert!(h.state.pending.is_none());
    }
}

#[test]
fn turning_auto_off_before_the_timer_leaves_the_word_alone() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    h.key(57, EventKind::Press, ModState::NONE);
    h.key(57, EventKind::Release, ModState::NONE);
    assert!(h.state.pending.as_ref().unwrap().ready.is_some());
    h.state.cfg.general.auto = false;
    h.state.finish_pending().unwrap();
    assert!(h.switches.lock().unwrap().is_empty());
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn queued_shortcuts_count_each_gesture_and_undo_the_last_step() {
    for (hotkey, keys) in [
        (Hotkey::DoubleShift, &[42, 42, 42, 42][..]),
        (Hotkey::Pause, &[PAUSE, PAUSE][..]),
        (Hotkey::F12, &[F12, F12][..]),
    ] {
        let mut h = typing();
        h.state.cfg.general.cycle_word = true;
        h.state.cfg.general.hotkey = hotkey;
        h.type_keys(&GHBDTN);
        // Simulate the input thread seeing both gestures before the first
        // release reaches the main loop. A full turn needs no editor input.
        h.state.latest.store(keys.len() as u64, Ordering::Release);
        for &code in keys {
            h.state.processed += 1;
            h.type_keys(&[code]);
        }
        assert_eq!(h.state.current_layout, US, "{hotkey:?}");
        assert!(h.calls.lock().unwrap().is_empty());
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert_eq!(h.state.current_layout, RU);
        assert_eq!(
            *h.calls.lock().unwrap(),
            [Backspace(6), Text("привет".into())]
        );
    }
}

#[test]
fn queued_undo_consumes_only_the_final_step_without_reverting_an_earlier_edit() {
    for (words, target, text) in [
        (1, RU, "привет "),
        (2, US, "ghbdtn "),
        (3, LayoutId(8), "ghbdtn "),
    ] {
        let mut h = typing_with_german();
        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        assert_eq!(h.state.current_layout, RU);
        h.state.latest.store(1, Ordering::Release);
        for _ in 0..words {
            h.type_keys(&[PAUSE]);
        }
        h.state.processed = 1;
        h.key(42, EventKind::Press, ModState::SHIFT);
        h.key(PAUSE, EventKind::Press, ModState::SHIFT);
        h.key(PAUSE, EventKind::Release, ModState::SHIFT);
        h.key(42, EventKind::Release, ModState::NONE);
        assert_eq!(h.state.current_layout, target);
        assert_eq!(h.calls.lock().unwrap().last(), Some(&Text(text.into())));
        assert_eq!(undo(&mut h.state).unwrap(), "nothing to undo");
        assert_eq!(apply_word(&mut h.state, 1).unwrap(), "nothing to convert");
    }
}

#[test]
fn a_new_gesture_does_not_replay_an_expired_shortcut() {
    let mut h = typing_with_german();
    h.type_keys(&GHBDTN);
    h.state.latest.store(1, Ordering::Release);
    h.type_keys(&[PAUSE]);
    h.state.pending.as_mut().unwrap().when =
        Instant::now() - EDIT_DEADLINE - Duration::from_millis(1);
    h.state.processed = 1;
    h.type_keys(&[PAUSE]);
    assert_eq!(h.state.current_layout, LayoutId(8));
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn cycle_ignores_key_repeat_and_a_disabled_or_unselected_shortcut() {
    let mut h = typing();
    h.state.cfg.general.cycle_word = true;
    h.state.cfg.general.hotkey = Hotkey::Off;
    h.type_keys(&GHBDTN);
    h.type_keys(&[F12]);
    assert!(
        !h.state.has_history(),
        "F12 can navigate even with shortcuts off"
    );
    h.state.cfg.general.hotkey = Hotkey::Pause;
    h.type_keys(&GHBDTN);
    h.type_keys(&[F12]);
    assert!(
        !h.state.has_history(),
        "an editor can use F12 to open a file"
    );
    assert!(h.switches.lock().unwrap().is_empty());
    h.type_keys(&GHBDTN);
    h.key(PAUSE, EventKind::Press, ModState::NONE);
    h.key(PAUSE, EventKind::Repeat, ModState::NONE);
    h.key(PAUSE, EventKind::Release, ModState::NONE);
    assert!(h.state.pending.as_ref().unwrap().ready.is_some());
    h.state.finish_pending().unwrap();
    assert_eq!(*h.switches.lock().unwrap(), [RU]);
}

#[test]
fn queued_double_shift_does_not_consume_the_start_of_the_next_gesture() {
    let mut h = typing();
    h.state.cfg.general.cycle_word = true;
    h.state.cfg.general.hotkey = Hotkey::DoubleShift;
    h.type_keys(&GHBDTN);
    h.state.latest.store(1, Ordering::Release);
    h.type_keys(&[42, 42]);
    h.state.processed = 1;
    h.type_keys(&[42]);
    assert_eq!(h.state.current_layout, RU);
    h.type_keys(&[42]);
    assert_eq!(h.state.current_layout, US);
}

#[test]
fn queued_typing_or_caret_movement_cancels_the_cycle_before_any_edit() {
    for code in [30, 105, RawKeyEvent::POINTER, 0] {
        let mut h = typing();
        h.state.cfg.general.cycle_word = true;
        h.type_keys(&GHBDTN);
        h.state.latest.store(1, Ordering::Release);
        h.type_keys(&[PAUSE]);
        h.state.processed = 1;
        h.type_keys(&[code]);
        assert!(h.state.pending.is_none());
        assert!(h.switches.lock().unwrap().is_empty());
        assert!(h.calls.lock().unwrap().is_empty());
    }
}

#[test]
fn cycle_skips_unsupported_layouts_and_keeps_undo_when_none_are_usable() {
    struct Reject(LayoutId, MockInjector);

    impl InputInjector for Reject {
        fn validate_text(&self, layout: &Layout, _: &str) -> Result<(), PlatformError> {
            if layout.id == self.0 {
                Err(PlatformError::Unsupported("missing key".into()))
            } else {
                Ok(())
            }
        }

        fn replace(
            &mut self,
            count: u32,
            text: &str,
            check_input: &dyn Fn() -> Result<(), PlatformError>,
            check_field: &mut dyn FnMut() -> Result<(), PlatformError>,
        ) -> Result<(), PlatformError> {
            self.1.replace(count, text, check_input, check_field)
        }
    }

    let mut h = typing();
    h.state.cfg.general.cycle_word = true;
    let mut extra = de_layout();
    extra.id = LayoutId(8);
    h.state.layouts.insert(1, extra.clone());
    let input = MockInjector::new();
    h.state.injector = Box::new(Reject(extra.id, input.clone()));
    h.type_keys(&GHBDTN);
    h.type_keys(&[PAUSE]);
    assert_eq!(*h.switches.lock().unwrap(), [RU]);
    let when = h.state.undo.as_ref().unwrap().when;
    h.state.layouts.remove(1);
    h.state.injector = Box::new(Reject(US, input.clone()));
    assert_eq!(apply_word(&mut h.state, 1).unwrap(), "no compatible layout");
    let saved = h.state.undo.as_ref().unwrap();
    assert!(h.state.last_word.is_some());
    assert_eq!(saved.when, when);
    assert_eq!(input.calls(), [Backspace(6), Text("привет".into())]);
    assert_eq!(*h.switches.lock().unwrap(), [RU]);
    h.state.injector = Box::new(input.clone());
    assert_eq!(undo(&mut h.state).unwrap(), "undone");
    assert_eq!(input.calls().last(), Some(&Text("ghbdtn".into())));
}

#[test]
fn identical_dictionary_hit_keeps_the_german_keyboard_for_the_next_key() {
    for cycle in [false, true] {
        let mut h = typing_with_german();
        let german = LayoutId(8);
        *h.active.lock().unwrap() = german;
        h.state.cfg.general.cycle_word = cycle;
        h.state.set_dictionary(US, ["also".into()].into());
        h.type_keys(&[30, 38, 31, 24, 57]); // also and Space
        assert_eq!(h.state.current_layout, german);
        assert!(!h.state.manual_actions().1);
        h.type_keys(&[21]); // German Z, US Y
        assert_eq!(h.state.sentence_units.last().unwrap().original, 'z');
        assert!(h.switches.lock().unwrap().is_empty());
        assert!(h.calls.lock().unwrap().is_empty());
    }
}

#[test]
fn explicit_same_text_rule_allows_undo_with_or_without_cycling() {
    use kbd53_core::detector::{RuleAction, WordRules};

    let mut h = typing_with_german();
    let german = LayoutId(8);
    let haus = [35, 30, 22, 31, 57];
    let mut rules = WordRules::default();
    rules.insert("haus", false, RuleAction::Use(german));
    h.state.detector.set_rules(rules);
    h.state.cfg.detection.return_layout_after_retype = true;
    for cycle in [false, true] {
        h.state.cfg.general.cycle_word = cycle;
        h.type_keys(&haus);
        assert_eq!(h.state.current_layout, german);
        assert!(h.state.manual_actions().1);
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert_eq!(h.state.current_layout, US);
        assert_eq!(undo(&mut h.state).unwrap(), "nothing to undo");
    }
    h.type_keys(&haus);
    assert!(h.calls.lock().unwrap().is_empty());
    h.type_keys(&[PAUSE]);
    assert_eq!(h.state.current_layout, RU);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(5), Text("рфгы ".into())]
    );
}

#[test]
fn cycle_uses_system_order_despite_a_dictionary_hit_and_identical_glyphs() {
    let mut h = typing_with_german();
    let german = LayoutId(8);
    h.type_keys(&GHBDTN);
    h.type_keys(&[PAUSE]);
    assert_eq!(h.state.current_layout, german);
    assert!(h.calls.lock().unwrap().is_empty());
    h.type_keys(&[PAUSE, PAUSE, PAUSE]);
    assert_eq!(undo(&mut h.state).unwrap(), "undone");
    assert_eq!(*h.switches.lock().unwrap(), [german, RU, US, german, US]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [
            Backspace(6),
            Text("привет".into()),
            Backspace(6),
            Text("ghbdtn".into()),
        ]
    );
}

#[test]
fn cycle_can_recover_a_word_that_turned_into_punctuation() {
    let mut h = typing();
    *h.active.lock().unwrap() = RU;
    h.state.cfg.general.cycle_word = true;
    h.type_keys(&[52, PAUSE, PAUSE]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [
            Backspace(1),
            Text(".".into()),
            Backspace(1),
            Text("ю".into()),
        ]
    );
}

#[test]
fn cycle_stops_on_new_input_navigation_click_or_lost_events() {
    for key in [
        105,
        28,
        15,
        14,
        RawKeyEvent::POINTER,
        RawKeyEvent::TOUCHPAD,
        0,
    ] {
        let mut h = typing();
        h.state.cfg.general.cycle_word = true;
        h.type_keys(&GHBDTN);
        h.type_keys(&[PAUSE, key, PAUSE]);
        assert_eq!(*h.switches.lock().unwrap(), [RU], "key {key}");
        assert_eq!(h.calls.lock().unwrap().len(), 2);
    }
    let mut h = typing();
    h.state.cfg.general.cycle_word = true;
    h.type_keys(&GHBDTN);
    h.type_keys(&[PAUSE, 57, 35, 18, 38, 38, 24, PAUSE]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [
            Backspace(6),
            Text("привет".into()),
            Backspace(5),
            Text("hello".into()),
        ]
    );
    h.state.undo.as_mut().unwrap().when = Instant::now() - SENTENCE_IDLE - Duration::from_secs(1);
    h.state.expire(Instant::now());
    assert!(h.state.undo.is_some());
    h.type_keys(&[PAUSE]);
    assert_eq!(*h.switches.lock().unwrap(), [RU, US, RU]);
    assert_eq!(h.calls.lock().unwrap().last(), Some(&Text("руддщ".into())));
}

#[test]
fn cycle_undo_uses_the_visible_words_layout_then_restores_the_keyboard() {
    let mut h = typing();
    h.state.cfg.general.cycle_word = true;
    h.state.cfg.detection.return_layout_after_retype = true;
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    assert_eq!(h.state.current_layout, US);
    h.type_keys(&[PAUSE]);
    assert_eq!(undo(&mut h.state).unwrap(), "undone");
    assert_eq!(*h.switches.lock().unwrap(), [RU, US, RU, US]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [
            Backspace(7),
            Text("привет ".into()),
            Backspace(7),
            Text("ghbdtn ".into()),
            Backspace(7),
            Text("привет ".into()),
        ]
    );
}

#[test]
fn cycling_after_an_automatic_phrase_leaves_the_prefix_in_place() {
    for restore in [false, true] {
        let mut h = typing();
        h.state.cfg.general.cycle_word = true;
        h.state.cfg.detection.return_layout_after_retype = restore;
        h.type_keys(&[44, 57]);
        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        assert_eq!(h.state.current_layout, if restore { US } else { RU });
        h.type_keys(&[PAUSE, PAUSE]);
        assert_eq!(
            *h.calls.lock().unwrap(),
            [
                Backspace(9),
                Text("я привет ".into()),
                Backspace(7),
                Text("ghbdtn ".into()),
                Backspace(7),
                Text("привет ".into()),
            ]
        );
    }
}

#[test]
fn cycle_after_an_automatic_punctuation_boundary_keeps_the_separator() {
    let mut h = typing();
    h.state.cfg.general.cycle_word = true;
    h.type_keys(&GHBDTN);
    h.key(2, EventKind::Press, ModState::SHIFT);
    h.key(2, EventKind::Release, ModState::NONE);
    h.state.finish_pending().unwrap();
    h.type_keys(&[PAUSE]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [
            Backspace(7),
            Text("привет!".into()),
            Backspace(7),
            Text("ghbdtn!".into()),
        ]
    );
}
