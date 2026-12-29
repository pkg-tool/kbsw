use super::*;

#[test]
fn physical_toggle_precedes_desktop_update_but_expires() {
    let mut h = test_harness(vec![us_layout(), de_layout()], US, Dictionaries::new());
    h.state.observe_toggle(Instant::now());
    h.state.refresh_context().unwrap();
    assert_eq!(h.state.current_layout, DE);
    let boundary = h.state.last_toggle.unwrap() + TOGGLE_GRACE;
    h.state
        .observe_layout(US, boundary - Duration::from_nanos(1));
    assert_eq!(h.state.current_layout, DE);
    h.state.observe_layout(US, boundary);
    assert_eq!(h.state.current_layout, US);
}

#[test]
fn correction_and_undo_wait_for_the_last_physical_release() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    h.key(57, EventKind::Press, ModState::NONE);
    assert!(h.calls.lock().unwrap().is_empty());
    h.key(57, EventKind::Release, ModState::NONE);
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.state.pending.as_ref().unwrap().ready.is_some());
    h.state.finish_pending().unwrap();
    assert_eq!(h.state.current_layout, RU);
    h.key(42, EventKind::Press, ModState::SHIFT);
    h.key(PAUSE, EventKind::Press, ModState::SHIFT);
    h.key(PAUSE, EventKind::Release, ModState::SHIFT);
    assert_eq!(h.calls.lock().unwrap().len(), 2);
    h.key(42, EventKind::Release, ModState::NONE);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [
            Backspace(7),
            Text("привет ".into()),
            Backspace(7),
            Text("ghbdtn ".into()),
        ]
    );
    assert_eq!(*h.switches.lock().unwrap(), [RU, US]);
    assert!(h.state.undo.is_none());
}

#[test]
fn double_shift_preserves_the_previous_word_and_undo_is_one_shot() {
    let mut h = typing();
    h.state.cfg.general.hotkey = Hotkey::DoubleShift;
    h.state.cfg.general.auto = false;
    h.type_keys(&[35, 18, 38, 38, 24, 57]);
    h.type_keys(&GHBDTN);
    h.type_keys(&[57, 42, 42, 54, 54, 54, 54]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [
            Backspace(7),
            Text("привет ".into()),
            Backspace(7),
            Text("ghbdtn ".into())
        ]
    );
}

#[test]
fn caps_pair_preserves_the_word_cycle_and_undo_for_every_shortcut() {
    for (hotkey, keys) in [
        (Hotkey::DoubleShift, &[42, 42][..]),
        (Hotkey::F12, &[F12][..]),
        (Hotkey::Pause, &[PAUSE][..]),
    ] {
        for toggles in [vec![CAPS], vec![]] {
            let mut h = typing();
            h.state.layout_toggle_keys = toggles;
            h.state.cfg.general.hotkey = hotkey;
            h.state.cfg.general.auto = false;
            h.state.cfg.general.cycle_word = true;
            h.type_keys(&[35, 18, 38, 38, 24, 57]);
            h.type_keys(&GHBDTN);
            h.type_keys(&[52, 57, 57]);
            for _ in 0..2 {
                h.type_keys(&[CAPS, CAPS]);
                h.type_keys(keys);
            }
            h.type_keys(&[CAPS, CAPS]);
            assert_eq!(undo(&mut h.state).unwrap(), "undone");
            assert_eq!(
                *h.calls.lock().unwrap(),
                [
                    Backspace(9),
                    Text("привет.  ".into()),
                    Backspace(9),
                    Text("ghbdtn.  ".into()),
                    Backspace(9),
                    Text("привет.  ".into()),
                ],
                "{hotkey:?}"
            );
        }
    }
}

#[test]
fn caps_switch_before_correction_uses_the_layout_that_typed_the_word() {
    for cycle in [false, true] {
        let mut h = typing();
        h.state.cfg.general.hotkey = Hotkey::DoubleShift;
        h.state.cfg.general.cycle_word = cycle;
        h.state.layout_toggle_keys = vec![CAPS];
        h.type_keys(&GHBDTN);
        h.type_keys(&[CAPS]);
        *h.active.lock().unwrap() = RU;
        h.type_keys(&[42, 42]);
        assert_eq!(
            *h.calls.lock().unwrap(),
            [Backspace(6), Text("привет".into())]
        );
        assert!(h.switches.lock().unwrap().is_empty());
        h.type_keys(&[54, 54]);
        assert_eq!(h.calls.lock().unwrap().last(), Some(&Text("ghbdtn".into())));
        assert_eq!(h.state.current_layout, RU, "restore the user's keyboard");
    }
}

#[test]
fn caps_cycle_uses_the_typed_layout_even_after_two_toggles_across_three_layouts() {
    let mut h = typing_with_german();
    h.state.layout_toggle_keys = vec![CAPS];
    h.type_keys(&[21, CAPS, CAPS]); // Y in US, Z in DE. The keyboard is now Russian.
    for delayed in [US, LayoutId(8)] {
        assert!(!h.state.observe_layout(delayed, Instant::now()));
        assert_eq!(h.state.current_layout, US, "wait for the actual group");
    }
    *h.active.lock().unwrap() = RU;
    h.type_keys(&[PAUSE]);
    assert_eq!(*h.calls.lock().unwrap(), [Backspace(1), Text("z".into())]);
    assert_eq!(h.state.current_layout, LayoutId(8));
}

#[test]
fn a_hardware_switch_can_skip_a_layout_without_corrupting_the_next_word() {
    let mut h = typing_with_german();
    h.state.layout_toggle_keys = vec![CAPS];
    h.type_keys(&[CAPS]);
    assert_eq!(h.state.current_layout, US);
    *h.active.lock().unwrap() = RU;
    h.type_keys(&GHBDTN);
    assert_eq!(h.state.current_layout, RU);
    assert_eq!(
        h.state
            .sentence_units
            .iter()
            .map(|u| u.original)
            .collect::<String>(),
        "привет"
    );
    assert!(!h.contexts.lock().unwrap().contains(&LayoutId(8)));
}

#[test]
fn a_full_group_cycle_can_return_to_the_same_source_immediately() {
    let mut h = typing_with_german();
    h.state.layout_toggle_keys = vec![CAPS];
    h.type_keys(&[21, CAPS, CAPS, CAPS]);
    *h.active.lock().unwrap() = US;
    h.type_keys(&[PAUSE]);
    assert_eq!(*h.calls.lock().unwrap(), [Backspace(1), Text("z".into())]);
    assert_eq!(h.state.current_layout, LayoutId(8));
}

#[test]
fn independent_hardware_toggles_do_not_accumulate_stale_replies() {
    let mut h = typing_with_german();
    let now = Instant::now();
    h.state.observe_toggle(now - TOGGLE_GRACE);
    h.state.observe_toggle(now);
    assert_eq!(h.state.toggle_count, 1);
    assert!(h.state.observe_layout(LayoutId(8), Instant::now()));
    assert!(h.state.last_toggle.is_none());
}

#[test]
fn double_shift_gap_starts_at_the_release_of_the_first_tap() {
    let mut h = typing();
    h.state.cfg.general.hotkey = Hotkey::DoubleShift;
    h.type_keys(&GHBDTN);
    let start = Instant::now();
    for (ms, kind) in [
        (0, EventKind::Press),
        (190, EventKind::Release),
        (500, EventKind::Press),
        (580, EventKind::Release),
    ] {
        h.state
            .on_key(RawKeyEvent {
                raw_code: 42,
                kind,
                modifiers: if kind == EventKind::Press {
                    ModState::SHIFT
                } else {
                    ModState::NONE
                },
                timestamp: start + Duration::from_millis(ms),
            })
            .unwrap();
    }
    assert_eq!(h.state.current_layout, RU);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(6), Text("привет".into())]
    );
}

#[test]
fn an_unconfirmed_hardware_toggle_blocks_both_word_and_undo_before_switching() {
    for undoing in [false, true] {
        let mut h = typing();
        h.state.layout_toggle_keys = vec![CAPS];
        h.type_keys(&GHBDTN);
        if undoing {
            h.type_keys(&[PAUSE]);
        }
        h.type_keys(&[CAPS, CAPS]);
        assert_eq!(h.state.last_word.is_some(), !undoing);
        assert_eq!(h.state.undo.is_some(), undoing);
        // The desktop still reports the intermediate group. A new
        // activation would mask the missing second acknowledgement.
        *h.active.lock().unwrap() = if undoing { US } else { RU };
        h.calls.lock().unwrap().clear();
        h.switches.lock().unwrap().clear();
        let result = if undoing {
            undo(&mut h.state)
        } else {
            apply_word(&mut h.state, 1)
        };
        assert!(result.is_err());
        assert!(h.switches.lock().unwrap().is_empty());
        assert!(h.calls.lock().unwrap().is_empty());
    }
}

#[test]
fn a_transient_match_cannot_authorize_deletion_before_the_group_settles() {
    // The first reply matches by chance. The second sample reveals a
    // different group. Force a new observation period for the final match.
    struct Lagging {
        reads: Arc<AtomicU64>,
        settles: bool,
    }

    impl LayoutController for Lagging {
        fn list(&self) -> Result<Vec<Layout>, PlatformError> {
            unreachable!()
        }

        fn current(&self) -> Result<LayoutId, PlatformError> {
            let read = self.reads.fetch_add(1, Ordering::Relaxed);
            Ok(if read == 0 || (read >= 2 && self.settles) {
                US
            } else {
                RU
            })
        }

        fn confirmation_window(&self) -> Duration {
            Duration::from_millis(1)
        }

        fn switch_to(
            &mut self,
            _: LayoutId,
            _: u64,
            _: &mut dyn InputInjector,
        ) -> Result<(), PlatformError> {
            panic!("must not send a synthetic toggle in response to a transient match")
        }
    }

    let mut h = typing();
    h.state.layout_toggle_keys = vec![CAPS];
    h.type_keys(&GHBDTN);
    h.type_keys(&[CAPS, CAPS]);
    assert!(!h.state.confirm_toggle_burst(Duration::ZERO));
    let reads = Arc::new(AtomicU64::new(0));
    h.state.layout_ctl = Box::new(Lagging {
        reads: reads.clone(),
        settles: false,
    });
    assert!(h.state.confirm_toggle_burst(Duration::ZERO));
    assert!(!h.state.confirm_toggle_burst(TOGGLE_GRACE));
    h.state.layout_known = false;
    assert!(!h.state.confirm_toggle_burst(Duration::ZERO));
    h.state.layout_known = true;
    h.state.toggle_count = 1;
    assert!(!h.state.confirm_toggle_burst(Duration::ZERO));
    h.state.toggle_count = 2;
    h.state.cfg.detection.switch_settle_ms = 20;
    assert!(apply_word(&mut h.state, 1).is_err());
    assert!(reads.load(Ordering::Relaxed) >= 2);
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.state.undo.is_none());

    reads.store(0, Ordering::Relaxed);
    h.state.layout_ctl = Box::new(Lagging {
        reads: reads.clone(),
        settles: true,
    });
    h.state.cfg.detection.switch_settle_ms = 250;
    edit::confirm_layout(&mut h.state, US).unwrap();
    assert!(reads.load(Ordering::Relaxed) >= 4);
    assert!(h.state.last_toggle.is_none());

    // The mandatory observation interval still applies with a zero
    // optional wait. A third physical toggle predicts the other group.
    h.state.cfg.detection.switch_settle_ms = 0;
    edit::confirm_layout(&mut h.state, US).unwrap();
    let now = Instant::now();
    for _ in 0..3 {
        h.state.observe_toggle(now);
    }
    assert_eq!(h.state.current_layout, RU);
    assert!(h.state.confirm_toggle_burst(Duration::ZERO));
    let mut three = typing_with_german();
    three.state.layout_ctl = h.state.layout_ctl;
    three.state.toggle_count = 3;
    assert!(!three.state.confirm_toggle_burst(Duration::ZERO));
}

#[test]
fn fresh_input_cancels_the_wait_for_a_stale_three_layout_read() {
    let mut h = typing_with_german();
    h.state.cfg.detection.switch_settle_ms = 400;
    h.state.observe_toggle(Instant::now());
    h.state
        .latest
        .store(h.state.processed + 1, Ordering::Release);
    assert!(h.state.refresh_context().is_err());
    assert!(h.state.last_toggle.is_some());
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn an_unconfirmed_physical_toggle_cannot_trigger_a_second_switch_or_erase() {
    let mut h = typing_with_german();
    h.state.layout_toggle_keys = vec![CAPS];
    h.type_keys(&[21, CAPS, CAPS]);
    *h.active.lock().unwrap() = LayoutId(8); // Only the first toggle has reached the desktop.
    assert!(apply_word(&mut h.state, 1).is_err());
    assert!(h.switches.lock().unwrap().is_empty());
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn caps_after_an_external_switch_uses_the_desktop_group() {
    for (code, mods) in [(57, ModState::META), (RawKeyEvent::POINTER, ModState::NONE)] {
        let mut h = typing();
        h.state.layout_toggle_keys = vec![CAPS];
        h.type_keys(&GHBDTN);
        h.key(code, EventKind::Press, mods);
        h.key(code, EventKind::Release, ModState::NONE);
        // The user selected RU outside the service, then switched back to US.
        *h.active.lock().unwrap() = RU;
        h.type_keys(&[CAPS]);
        *h.active.lock().unwrap() = US;
        h.type_keys(&GHBDTN);
        h.type_keys(&[PAUSE]);
        assert_eq!(
            *h.calls.lock().unwrap(),
            [Backspace(6), Text("привет".into())]
        );
    }
}

#[test]
fn caps_cannot_offer_a_manual_edit_while_the_lock_is_active_or_held() {
    let mut h = typing();
    h.state.cfg.general.cycle_word = true;
    h.type_keys(&[57]);
    assert_eq!(h.state.manual_actions(), (false, false));
    h.type_keys(&GHBDTN);
    assert_eq!(h.state.manual_actions(), (true, false));
    h.type_keys(&[PAUSE, CAPS]);
    assert_eq!(h.state.manual_actions(), (false, false));
    assert!(apply_word(&mut h.state, 1).is_err());
    h.key(CAPS, EventKind::Press, ModState::CAPS_LOCK);
    assert_eq!(h.state.manual_actions(), (false, false));
    h.key(CAPS, EventKind::Release, ModState::NONE);
    assert_eq!(h.state.manual_actions(), (true, true));
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(6), Text("привет".into())]
    );
    h.key(CAPS, EventKind::Press, ModState::CTRL | ModState::CAPS_LOCK);
    h.key(CAPS, EventKind::Release, ModState::NONE);
    assert!(
        !h.state.has_history(),
        "a modified Caps tap may be a command"
    );
}

#[test]
fn mismatched_shift_sides_and_pressed_chords_never_queue_correction_or_undo() {
    let mut h = typing();
    h.state.cfg.general.hotkey = Hotkey::DoubleShift;
    h.type_keys(&GHBDTN);
    h.type_keys(&[54, 42]);
    assert!(h.calls.lock().unwrap().is_empty());
    h.type_keys(&[42]);
    assert_eq!(h.state.current_layout, RU);
    h.type_keys(&[42, 54]);
    assert_eq!(h.state.current_layout, RU);
    assert!(h.state.undo.is_some());

    // The tap can start while Ctrl was already down on a different
    // keyboard. The flags on Shift are the only evidence of the chord.
    h.state.track_modifier_tap(&RawKeyEvent {
        raw_code: 54,
        kind: EventKind::Press,
        modifiers: ModState::SHIFT | ModState::CTRL,
        timestamp: Instant::now(),
    });
    assert!(h.state.modifier_tap.is_none());
    h.key(30, EventKind::Press, ModState::NONE);
    h.key(42, EventKind::Press, ModState::SHIFT);
    assert!(h.state.modifier_tap.is_none());
    h.key(42, EventKind::Release, ModState::NONE);
    h.key(30, EventKind::Release, ModState::NONE);
    h.type_keys(&[42]);
    assert_eq!(h.state.current_layout, RU);
}

#[test]
fn a_shift_chord_is_not_a_double_tap() {
    let mut h = typing();
    h.state.cfg.general.hotkey = Hotkey::DoubleShift;
    h.type_keys(&GHBDTN);
    h.key(42, EventKind::Press, ModState::SHIFT);
    h.key(2, EventKind::Press, ModState::SHIFT);
    h.key(2, EventKind::Release, ModState::SHIFT);
    h.key(42, EventKind::Release, ModState::NONE);
    h.type_keys(&[42]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(7), Text("привет!".into())]
    );
    assert!(h.state.undo.is_some());
}

#[test]
fn click_navigation_and_lost_events_invalidate_a_manual_edit() {
    for key in [RawKeyEvent::POINTER, RawKeyEvent::TOUCHPAD, 105, 28, 15, 0] {
        let mut h = typing();
        h.type_keys(&GHBDTN);
        h.type_keys(&[key, PAUSE]);
        assert!(h.calls.lock().unwrap().is_empty(), "key {key}");
        assert!(h.switches.lock().unwrap().is_empty());
    }
}
