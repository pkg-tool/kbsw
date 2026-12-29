use super::*;

#[test]
fn automatic_edits_allow_for_the_desktop_switch_and_actual_key_gap() {
    let ms = Duration::from_millis;
    for (gap, deferred, expected) in [
        (8, false, 130),
        (45, false, 130),
        (60, false, 130),
        (100, false, 130),
        (120, false, 150),
        (129, false, 159),
        (130, false, 80),
        (131, false, 80),
        (150, false, 80),
        (180, false, 80),
        (8, true, 180),
        (60, true, 180),
        (150, true, 180),
        (179, true, 209),
        (180, true, 100),
        (181, true, 100),
    ] {
        assert_eq!(auto_delay(ms(gap), Duration::ZERO, deferred), ms(expected));
    }
    assert_eq!(auto_delay(ms(140), ms(10), false), ms(80));
    assert_eq!(auto_delay(ms(140), ms(12), false), ms(170));
    assert_eq!(auto_delay(ms(190), ms(12), true), ms(220));
}

#[test]
fn a_short_space_after_a_long_key_still_joins_the_next_word() {
    let mut h = typing();
    h.type_keys(&GHBDTN[..5]);
    let start = Instant::now();
    for (raw_code, kind, elapsed) in [
        (GHBDTN[5], EventKind::Press, 0),
        (GHBDTN[5], EventKind::Release, 110),
        (57, EventKind::Press, 120),
        (57, EventKind::Release, 130),
    ] {
        h.state
            .on_key(RawKeyEvent {
                raw_code,
                kind,
                timestamp: start + Duration::from_millis(elapsed),
                modifiers: ModState::NONE,
            })
            .unwrap();
    }
    let ready = h.state.pending.as_ref().unwrap().ready.unwrap();
    assert!(ready >= start + Duration::from_millis(130));
    h.type_keys(&[47, 48, 35, 57]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(11), Text("привет мир ".into())]
    );
}

#[test]
fn a_late_space_release_leaves_less_time_to_switch_before_the_next_key() {
    let ms = Duration::from_millis;
    let mut h = typing();
    h.type_keys(&GHBDTN);
    h.key(57, EventKind::Press, ModState::NONE);
    h.key(57, EventKind::Release, ModState::NONE);
    let pending = h.state.pending.as_mut().unwrap();
    let Action::Auto(_, cadence) = &mut pending.action else {
        panic!("expected an automatic edit")
    };
    // Even a 140 ms gap can become too short. The compositor query
    // has spent 12 ms of it, leaving only 128 ms to switch.
    *cadence = ms(172);
    let release = Instant::now() - ms(12);
    pending.when = release - ms(32);
    pending.schedule_after_release(release, Some(release - ms(172)), false);
    assert_eq!(pending.ready, Some(release + ms(170)));
    assert!(h.switches.lock().unwrap().is_empty());
    h.type_keys(&[47, 48, 35, 57]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(11), Text("привет мир ".into())]
    );
}

#[test]
fn a_new_press_during_an_automatic_switch_cancels_before_the_first_backspace() {
    let mut h = typing();
    h.state.cfg.general.cycle_word = true;
    h.type_keys(&GHBDTN);
    h.key(57, EventKind::Press, ModState::NONE);
    h.key(57, EventKind::Release, ModState::NONE);
    queue_input_on_switch(&mut h);
    let error = h.state.finish_pending().unwrap_err();
    assert!(matches!(error, PlatformError::InputQueued));
    h.state.cancel_edit(error);
    assert_eq!(h.state.current_layout, RU);
    assert!(h.state.pending.is_none() && h.state.overlap.is_none());
    assert!(h.state.undo.is_none() && h.state.last_word.is_none());
    assert_eq!(h.state.statistics.corrections, 0);
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn queued_typing_cancels_the_edit_before_switching() {
    let mut h = typing();
    h.state.cfg.general.cycle_word = true;
    h.type_keys(&GHBDTN);
    h.key(57, EventKind::Press, ModState::NONE);
    h.state.latest.store(1, Ordering::Release);
    h.key(57, EventKind::Release, ModState::NONE);
    h.state.finish_pending().unwrap();
    assert!(h.state.pending.is_none());
    assert!(h.state.overlap.is_some());
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
}

#[test]
fn overlapping_space_and_next_letter_can_be_fixed_at_the_next_boundary() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    h.key(57, EventKind::Press, ModState::NONE);
    h.key(47, EventKind::Press, ModState::NONE);
    h.key(57, EventKind::Release, ModState::NONE);
    h.key(47, EventKind::Release, ModState::NONE);
    assert!(h.calls.lock().unwrap().is_empty());
    h.type_keys(&[48, 35, 57]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(11), Text("привет мир ".into())]
    );
    undo(&mut h.state).unwrap();
    assert_eq!(
        h.calls.lock().unwrap().last(),
        Some(&Text("ghbdtn vbh ".into()))
    );
}

#[test]
fn spaces_after_punctuation_do_not_cancel_a_waiting_correction() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    h.key(2, EventKind::Press, ModState::SHIFT);
    h.key(2, EventKind::Release, ModState::NONE);
    h.type_keys(&[57, 57]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(9), Text("привет!  ".into())]
    );
    undo(&mut h.state).unwrap();
    assert_eq!(
        h.calls.lock().unwrap().last(),
        Some(&Text("ghbdtn!  ".into()))
    );
}

#[test]
fn an_adjacent_short_pronoun_can_finish_a_fast_phrase() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    h.type_keys(&[57, 44, 57]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(9), Text("привет я ".into())]
    );
}

#[test]
fn an_unknown_short_suffix_breaks_a_pending_phrase() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    h.type_keys(&[57, 16, 57, 47, 48, 35, 57]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(4), Text("мир ".into())]
    );
}

#[test]
fn a_deferred_correction_must_not_erase_a_partial_word_a_kept_word_or_a_new_line() {
    for ending in [
        &[47][..],                 // v
        &[35, 18, 38, 38, 24, 57], // hello
        &[28],                     // Enter
    ] {
        let mut h = typing();
        h.type_keys(&GHBDTN);
        h.key(57, EventKind::Press, ModState::NONE);
        h.key(57, EventKind::Release, ModState::NONE);
        assert!(h.state.pending.as_ref().unwrap().ready.is_some());
        h.type_keys(ending);
        h.state.finish_pending().unwrap();
        assert!(h.calls.lock().unwrap().is_empty(), "{ending:?}");
        assert!(h.switches.lock().unwrap().is_empty());
        assert!(h.state.undo.is_none());
    }
}

#[test]
fn a_three_word_burst_is_one_reversible_edit() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    h.type_keys(&[57, 47, 48, 35, 57, 47, 48, 35, 57]);
    undo(&mut h.state).unwrap();
    assert_eq!(
        *h.calls.lock().unwrap(),
        [
            Backspace(15),
            Text("привет мир мир ".into()),
            Backspace(15),
            Text("ghbdtn vbh vbh ".into())
        ]
    );
    assert_eq!(*h.switches.lock().unwrap(), [RU, US]);
}

#[test]
fn overlapping_space_after_a_real_english_word_preserves_it() {
    let mut h = typing();
    h.type_keys(&[35, 18, 38, 38, 24]);
    h.key(57, EventKind::Press, ModState::NONE);
    h.key(47, EventKind::Press, ModState::NONE);
    h.key(57, EventKind::Release, ModState::NONE);
    h.key(47, EventKind::Release, ModState::NONE);
    h.type_keys(&[48, 35, 57]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(4), Text("мир ".into())]
    );
}
