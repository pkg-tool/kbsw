use super::*;

fn feed(h: &mut TestHarness, code: u32, kind: EventKind, when: Instant, read: Instant) {
    let raw = RawKeyEvent {
        kind,
        ..RawKeyEvent::press(code, when)
    };
    h.state.receive_key(raw, read).unwrap();
}

fn buffered(h: &mut TestHarness, keys: &[u32], when: Instant, read: Instant) {
    for &code in keys {
        feed(h, code, EventKind::Press, when, read);
        feed(h, code, EventKind::Release, when, read);
    }
}

#[test]
fn a_prior_login_cannot_queue_keys_or_leave_a_modifier_stuck() {
    let mut h = typing();
    h.state.cfg.general.hotkey = Hotkey::F12;
    h.state.reset_session();
    let now = h.state.last_session_change.unwrap();
    // Both sides of the boundary are fresh enough for the normal queue.
    let previous = now - Duration::from_nanos(1);
    buffered(&mut h, &GHBDTN, previous, now);
    feed(&mut h, 42, EventKind::Press, previous, now);
    h.type_keys(&[F12]);
    assert!(take_calls(&h).is_empty());
    buffered(&mut h, &GHBDTN, now, now);
    h.type_keys(&[F12]);
    assert_eq!(take_calls(&h), [Backspace(6), Text("привет".into())]);
}

#[test]
fn ipc_waiting_across_a_session_change_cannot_act_on_fresh_input() {
    use super::commands::queue;

    let mut h = typing();
    let (wake, transitions) = bounded(1);
    h.state.session_changes = transitions;
    let status = queue("STATUS");
    let commands = [
        "WORD",
        "CONVERT",
        "UNDO",
        "CASE",
        "SWITCH 1",
        "SAMPLE EMPTY",
        "REVIEW 1",
        "ACCEPT 1",
        "DISMISS 1",
    ]
    .map(queue);
    h.type_keys(&GHBDTN);
    wake.send(()).unwrap();
    // The status request wins the select. It must already see a reset,
    // even if the foreground window, keyboard and session look identical.
    assert!(status.run(&mut h).contains("can_word=false"));
    h.type_keys(&GHBDTN);
    for request in commands {
        assert_eq!(
            request.run(&mut h),
            format!("ERR {}", text::input_context_changed())
        );
    }
    assert!(take_calls(&h).is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
    assert!(h.command("WORD").starts_with("OK"));
    assert_eq!(take_calls(&h), [Backspace(6), Text("привет".into())]);
}

#[test]
fn resuming_does_not_process_keys_typed_while_paused() {
    let mut h = typing();
    // The socket and the physical keyboard are independent queues. Resume
    // can reach the service before keys typed while it was paused.
    assert!(h.command("PAUSE").starts_with("OK"));
    let paused = Instant::now();
    assert!(h.command("RESUME").starts_with("OK"));
    buffered(&mut h, &GHBDTN, paused, Instant::now());
    assert!(!h.state.has_history());
    assert!(take_calls(&h).is_empty());
}

#[test]
fn input_before_startup_or_reload_cannot_turn_a_suffix_into_a_word() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "[detection]\nswitch_settle_ms = 0").unwrap();
    for reload in [false, true] {
        let mut h = typing();
        let mut before = h.state.input_since - Duration::from_millis(1);
        if reload {
            h.type_keys(&GHBDTN);
            before = Instant::now();
            h.state.config_path = Some(path.clone());
            h.state.reload().unwrap();
            assert!(!h.state.has_history());
        }
        let ready = h.state.input_since;
        assert!(ready > before);
        buffered(&mut h, &[45], before, ready);
        assert!(h.state.buffer.is_discarding());
        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        assert!(h.calls.lock().unwrap().is_empty());
        assert!(h.switches.lock().unwrap().is_empty());
        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        assert_eq!(*h.switches.lock().unwrap(), [RU]);
    }
}

#[test]
fn a_fresh_shortcut_cannot_replay_text_from_a_stalled_queue() {
    for next in [F12, 57] {
        for wait_release in [false, true] {
            let mut h = typing();
            h.state.wait_release = wait_release;
            h.state.cfg.general.hotkey = Hotkey::F12;
            let time = h.state.input_since;
            let read = time + EDIT_DEADLINE + Duration::from_nanos(1);
            buffered(&mut h, &GHBDTN, time, read);
            assert!(!h.state.has_history());
            assert!(h.state.held.is_empty());
            h.type_keys(&[next]);
            assert!(h.calls.lock().unwrap().is_empty());
            assert!(h.switches.lock().unwrap().is_empty());
        }
    }
}

#[test]
fn input_on_both_time_boundaries_is_still_usable() {
    let mut h = typing();
    let time = h.state.input_since;
    buffered(&mut h, &GHBDTN, time, time + EDIT_DEADLINE);
    assert!(h.state.has_history());
    h.type_keys(&[57]);
    assert_eq!(*h.switches.lock().unwrap(), [RU]);
}

#[test]
fn old_keys_update_physical_state_without_counting_as_gestures() {
    for code in [
        42,
        54,
        RIGHT_OPTION,
        CAPS,
        F12,
        PAUSE,
        RawKeyEvent::TOUCHPAD,
    ] {
        let mut h = typing();
        h.state.cfg.general.hotkey = Hotkey::DoubleShift;
        h.state.cfg.general.case_hotkey = Hotkey::DoubleRightOption;
        let start = h.state.input_since;
        let before = start - Duration::from_millis(1);
        feed(&mut h, code, EventKind::Press, before, start);
        assert!(h.state.held.contains(&code));
        assert!(h.state.last_toggle.is_none());
        assert!(h.state.modifier_tap.is_none());
        h.key(code, EventKind::Release, ModState::NONE);
        assert!(h.state.held.is_empty());
        assert!(h.state.selection_gesture.is_none());
        assert!(h.state.pending.is_none());
        assert!(h.state.modifier_tap.is_none());
        assert!(h.calls.lock().unwrap().is_empty());
        // A modifier alone does not cut a word in half. The first complete
        // word typed after setup should be available immediately.
        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        assert_eq!(*h.switches.lock().unwrap(), [RU], "old key {code}");
    }
}

#[test]
fn stale_releases_cannot_finish_an_edit_and_mouse_scroll_cannot_wedge_the_keyboard() {
    let mut h = typing();
    h.state.cfg.general.hotkey = Hotkey::F12;
    h.type_keys(&GHBDTN);
    h.key(F12, EventKind::Press, ModState::NONE);
    assert!(h.state.pending.is_some());
    let press = Instant::now();
    let late = press + Duration::from_secs(2);
    feed(&mut h, F12, EventKind::Release, press, late);
    assert!(h.state.held.is_empty());
    assert!(h.state.pending.is_none() && !h.state.has_history());
    assert!(h.calls.lock().unwrap().is_empty());
    feed(&mut h, RawKeyEvent::POINTER, EventKind::Press, press, late);
    assert!(h.state.held.is_empty() && h.state.pointer_down.is_none());
    h.type_keys(&GHBDTN);
    h.type_keys(&[F12]);
    assert_eq!(*h.switches.lock().unwrap(), [RU]);
    h.key(42, EventKind::Press, ModState::SHIFT);
    h.state
        .receive_key(RawKeyEvent::reset(press), late)
        .unwrap();
    assert!(h.state.held.is_empty() && !h.state.has_history());
}

#[test]
fn a_repeated_letter_or_modified_deletion_discards_the_suffix_until_space() {
    for (code, kind, modifiers) in [
        (30, EventKind::Repeat, ModState::NONE),
        (BACKSPACE, EventKind::Press, ModState::SHIFT),
    ] {
        let mut h = typing();
        h.type_keys(&[30]);
        h.key(code, kind, modifiers);
        h.key(code, EventKind::Release, ModState::NONE);
        assert!(h.state.buffer.is_discarding());
        assert!(!h.state.has_history());

        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        h.state.finish_pending().unwrap();
        assert!(take_calls(&h).is_empty());

        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        h.state.finish_pending().unwrap();
        assert_eq!(take_calls(&h), [Backspace(7), Text("привет ".into())]);
    }
}
