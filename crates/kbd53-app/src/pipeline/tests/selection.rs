mod layouts;
mod letter_case;

use super::*;
use kbd53_platform::window::{Selection, MAX_SELECTION_CHARS};

struct Selected {
    reads: std::collections::VecDeque<Option<Selection>>,
    select_all: ModState,
    focus: Focus,
    interrupt: Option<Arc<AtomicU64>>,
    move_on_read: Option<usize>,
}

fn range(text: &str, token: u64) -> Selection {
    Selection {
        text: text.into(),
        token,
    }
}

impl Selected {
    fn new(text: &str) -> Self {
        Self {
            reads: [Some(range(text, 5)), Some(range(text, 5))].into(),
            select_all: ModState::CTRL,
            focus: Focus::default(),
            interrupt: None,
            move_on_read: None,
        }
    }
}

impl ActiveAppObserver for Selected {
    fn select_all_modifier(&self) -> ModState {
        self.select_all
    }

    fn focus(&mut self) -> Result<Focus, PlatformError> {
        Ok(self.focus.clone())
    }

    fn selection(
        &mut self,
        _: &Focus,
        _: SelectionGesture,
    ) -> Result<Option<Selection>, PlatformError> {
        let value = self.reads.pop_front().expect("unexpected selection read");
        if self.move_on_read == Some(self.reads.len()) {
            self.focus.token += 1;
        }
        if self.reads.is_empty() {
            if let Some(serial) = &self.interrupt {
                serial.fetch_add(1, Ordering::Release);
            }
        }
        Ok(value)
    }
}

fn highlight(h: &mut TestHarness) {
    h.key(105, EventKind::Press, ModState::SHIFT | ModState::CTRL);
    h.key(105, EventKind::Release, ModState::NONE);
}

#[test]
fn a_repeated_selection_shortcut_uses_the_layout_from_before_the_interruption() {
    let mut h = typing_with_german();
    h.state.window = Box::new(Selected::new("Y"));
    highlight(&mut h);
    queue_input_on_switch(&mut h);
    h.type_keys(&[PAUSE]);
    assert_eq!(h.state.current_layout, LayoutId(8));
    assert!(h.calls.lock().unwrap().is_empty());
    h.state.processed = 1;
    // Y on US is Z on German. Reinterpreting it using the intermediate
    // keyboard would convert the wrong physical key to Cyrillic.
    h.state.window = Box::new(Selected::new("Y"));
    h.type_keys(&[PAUSE]);
    assert_eq!(*h.calls.lock().unwrap(), [Text("Н".into())]);
    assert_eq!(h.state.current_layout, RU);
    assert_eq!(undo(&mut h.state).unwrap(), "undone");
    assert_eq!(h.state.current_layout, LayoutId(8));
    assert_eq!(h.calls.lock().unwrap().last(), Some(&Text("Z".into())));
}

#[test]
fn configured_shortcut_replaces_the_selection_even_without_typing_history() {
    for (hotkey, keys) in [
        (Hotkey::DoubleShift, &[42, 42][..]),
        (Hotkey::F12, &[F12]),
        (Hotkey::Pause, &[PAUSE]),
    ] {
        let mut h = typing();
        h.state.cfg.general.auto = false;
        h.state.cfg.general.hotkey = hotkey;
        h.state.cfg.general.cycle_word = false;
        h.state.window = Box::new(Selected::new("Ghbdtn  "));
        highlight(&mut h);
        h.state.expire(Instant::now() + SENTENCE_IDLE * 2);
        h.type_keys(keys);
        assert_eq!(*h.calls.lock().unwrap(), [Text("Привет  ".into())]);
        assert_eq!(h.state.statistics.corrections, 1);
        assert_eq!(h.state.current_layout, RU);
        assert!(h.state.last_word.is_none() && h.state.selection_gesture.is_none());
        h.type_keys(keys);
        assert_eq!(h.calls.lock().unwrap().len(), 1);
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert_eq!(h.state.current_layout, US);
        assert_eq!(
            *h.calls.lock().unwrap(),
            [
                Text("Привет  ".into()),
                Backspace(8),
                Text("Ghbdtn  ".into())
            ]
        );
    }
}

#[test]
fn selection_uses_its_own_alphabet_and_undo_restores_the_original_keyboard() {
    let mut h = typing();
    h.state.window = Box::new(Selected::new("руддщ"));
    h.type_keys(&GHBDTN);
    h.type_keys(&[RawKeyEvent::POINTER, PAUSE]);
    assert_eq!(*h.calls.lock().unwrap(), [Text("hello".into())]);
    assert!(h.switches.lock().unwrap().is_empty());
    assert_eq!(undo(&mut h.state).unwrap(), "undone");
    assert_eq!(*h.switches.lock().unwrap(), [RU, US]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Text("hello".into()), Backspace(5), Text("руддщ".into())]
    );
}

#[test]
fn selected_text_preserves_spaces_case_and_word_boundaries() {
    let mut h = typing();
    h.state.window = Box::new(Selected::new(" Ghbdtn  vbh! "));
    h.key(30, EventKind::Press, ModState::CTRL);
    h.key(30, EventKind::Release, ModState::NONE);
    h.type_keys(&[PAUSE]);
    assert_eq!(*h.calls.lock().unwrap(), [Text(" Привет  мир! ".into())]);
}

#[test]
fn cycle_keeps_original_keys_when_an_intermediate_layout_looks_identical() {
    let mut h = typing_with_german();
    h.state.window = Box::new(Selected::new("ghbdtn"));
    highlight(&mut h);
    h.type_keys(&[PAUSE]);
    assert_eq!(h.state.current_layout, LayoutId(8));
    assert_eq!(h.state.statistics.corrections, 0);
    h.type_keys(&[PAUSE]);
    assert_eq!(h.state.current_layout, RU);
    h.type_keys(&[PAUSE]);
    assert_eq!(h.state.current_layout, US);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [
            Text("ghbdtn".into()),
            Backspace(6),
            Text("привет".into()),
            Backspace(6),
            Text("ghbdtn".into())
        ]
    );
}

#[test]
fn identical_next_layout_without_cycling_does_not_overwrite_the_selection() {
    let mut h = typing_with_german();
    h.state.cfg.general.cycle_word = false;
    h.state.window = Box::new(Selected::new("ghbdtn"));
    highlight(&mut h);
    h.type_keys(&[PAUSE]);
    assert!(h.calls.lock().unwrap().is_empty());
    assert_eq!(h.state.current_layout, LayoutId(8));
    assert!(h.state.last_word.is_none());
    assert_eq!(undo(&mut h.state).unwrap(), "undone");
    assert_eq!(h.state.current_layout, US);
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn a_multi_cursor_command_disarms_the_single_range() {
    let mut h = typing();
    h.state.window = Box::new(Selected::new("ghbdtn"));
    highlight(&mut h);
    h.key(32, EventKind::Press, ModState::CTRL);
    h.key(32, EventKind::Release, ModState::NONE);
    h.type_keys(&[PAUSE]);
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
}

#[test]
fn typing_or_losing_focus_stops_the_next_batch_and_leaves_no_undo() {
    struct Interrupted(Arc<AtomicU64>);
    impl InputInjector for Interrupted {
        fn replace(
            &mut self,
            count: u32,
            _: &str,
            check_input: &dyn Fn() -> Result<(), PlatformError>,
            _check_field: &mut dyn FnMut() -> Result<(), PlatformError>,
        ) -> Result<(), PlatformError> {
            assert_eq!(count, 0);
            check_input()?;
            self.0.fetch_add(1, Ordering::Release);
            check_input()
        }
    }

    for focus_changed in [false, true] {
        let mut h = typing();
        let count = if focus_changed {
            &h.state.focus_events
        } else {
            &h.state.latest
        };
        count.store(7, Ordering::Release);
        h.state.processed = h.state.latest.load(Ordering::Acquire);
        h.state.injector = Box::new(Interrupted(count.clone()));
        h.state.window = Box::new(Selected::new(&"ghbdtn ".repeat(10)));
        highlight(&mut h);
        assert!(apply_word(&mut h.state, 1).is_err());
        assert_eq!(
            h.state.latest.load(Ordering::Acquire),
            if focus_changed { 0 } else { 8 }
        );
        assert_eq!(
            h.state.focus_events.load(Ordering::Acquire),
            if focus_changed { 8 } else { 0 }
        );
        assert!(!h.state.has_history());
        assert_eq!(h.state.statistics.corrections, 0);
    }
}

#[test]
fn invalid_selections_never_fall_back_to_the_previous_word() {
    for text in [
        "",
        " ",
        "123",
        "ghб",
        "a\tb",
        "a\nb",
        "🔎",
        &"x".repeat(MAX_SELECTION_CHARS + 1),
    ] {
        let mut h = typing();
        h.type_keys(&GHBDTN);
        h.state.window = Box::new(Selected::new(text));
        highlight(&mut h);
        h.type_keys(&[PAUSE]);
        assert!(h.calls.lock().unwrap().is_empty());
        assert!(h.switches.lock().unwrap().is_empty());
        assert!(!h.state.has_history());
    }
}

#[test]
fn largest_supported_selection_is_measured_in_characters() {
    let mut h = typing();
    h.state.window = Box::new(Selected::new(&"ф".repeat(MAX_SELECTION_CHARS)));
    highlight(&mut h);
    h.type_keys(&[PAUSE]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Text("a".repeat(MAX_SELECTION_CHARS))]
    );
}

#[test]
fn a_drag_binds_to_the_new_field_on_release_and_uses_its_full_interval() {
    for code in [RawKeyEvent::POINTER, RawKeyEvent::TOUCHPAD] {
        let mut h = typing();
        h.type_keys(&GHBDTN);
        let start = Instant::now() - Duration::from_secs(2);
        h.state.on_key(RawKeyEvent::press(code, start)).unwrap();
        assert_eq!(h.state.held.contains(&code), code == RawKeyEvent::TOUCHPAD);
        assert_eq!(h.state.has_history(), code == RawKeyEvent::TOUCHPAD);
        let mut window = Selected::new("ghbdtn");
        window.focus.token = 7;
        h.state.window = Box::new(window);
        h.key(code, EventKind::Release, ModState::NONE);
        let gesture = h.state.selection_gesture.unwrap();
        assert_eq!(gesture.start, start);
        assert!(gesture.end > start);
        assert_eq!(h.state.focus.token, 7);
        assert!(!h.state.has_history());
        h.type_keys(&[PAUSE]);
        assert_eq!(*h.calls.lock().unwrap(), [Text("привет".into())]);
    }
}

#[test]
fn a_focus_notification_during_a_click_keeps_only_the_physical_press() {
    for code in [RawKeyEvent::POINTER, RawKeyEvent::TOUCHPAD] {
        let mut h = typing();
        h.type_keys(&GHBDTN);
        let start = Instant::now() - Duration::from_millis(50);
        h.state.on_key(RawKeyEvent::press(code, start)).unwrap();
        let mut field = Selected::new("hello");
        field.focus.token = 7;
        h.state.window = Box::new(field);
        h.state.on_activation(Instant::now(), 0);
        assert_eq!(h.state.focus.token, 7);
        assert!(!h.state.has_history());
        assert!(h.state.selection_gesture.is_none());
        h.key(code, EventKind::Release, ModState::NONE);
        assert_eq!(h.state.selection_gesture.unwrap().start, start);
        h.type_keys(&[PAUSE]);
        assert_eq!(*h.calls.lock().unwrap(), [Text("руддщ".into())]);
    }
}

#[test]
fn a_click_crossing_a_restricted_field_cannot_authorize_a_selection_read() {
    for starts_blocked in [false, true] {
        let mut h = typing();
        h.state.focus.restricted = starts_blocked;
        h.key(RawKeyEvent::POINTER, EventKind::Press, ModState::NONE);
        h.state.observe_focus(Focus {
            token: 7,
            restricted: !starts_blocked,
            ..Focus::default()
        });
        h.state.observe_focus(Focus::default());
        h.key(RawKeyEvent::POINTER, EventKind::Release, ModState::NONE);
        assert!(h.state.selection_gesture.is_none());
    }
}

#[test]
fn interrupted_touch_cannot_replay_text_at_a_different_caret() {
    let mut h = typing();
    h.key(RawKeyEvent::TOUCHPAD, EventKind::Press, ModState::NONE);
    h.type_keys(&GHBDTN);
    assert!(h.state.has_history());
    h.key(RawKeyEvent::TOUCHPAD, EventKind::Release, ModState::NONE);
    h.type_keys(&[PAUSE]);
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.state.selection_gesture.is_none());
}

#[test]
fn shift_during_a_tap_cannot_reuse_the_previous_highlight() {
    let mut h = typing();
    h.state.window = Box::new(Selected::new("ghbdtn"));
    highlight(&mut h);
    h.key(RawKeyEvent::TOUCHPAD, EventKind::Press, ModState::NONE);
    h.type_keys(&[42]);
    h.key(RawKeyEvent::TOUCHPAD, EventKind::Release, ModState::NONE);
    h.type_keys(&[PAUSE]);
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn a_touchpad_button_release_can_precede_lifting_the_finger() {
    let mut h = typing();
    h.state.window = Box::new(Selected::new("ghbdtn"));
    h.key(RawKeyEvent::TOUCHPAD, EventKind::Press, ModState::NONE);
    h.type_keys(&[RawKeyEvent::POINTER]);
    h.key(RawKeyEvent::TOUCHPAD, EventKind::Release, ModState::NONE);
    h.type_keys(&[PAUSE]);
    assert_eq!(*h.calls.lock().unwrap(), [Text("привет".into())]);
}

#[test]
fn a_focus_change_on_caps_discards_a_selection_even_if_the_user_comes_back() {
    let mut h = typing();
    h.state.window = Box::new(Selected::new("ghbdtn"));
    highlight(&mut h);
    h.state.window = Box::new(TestWindow(Focus {
        token: 4,
        ..Focus::default()
    }));
    h.type_keys(&[CAPS]);
    assert!(h.state.selection_gesture.is_none());
    h.state.window = Box::new(Selected::new("ghbdtn"));
    h.type_keys(&[CAPS, PAUSE]);
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn navigation_in_another_field_starts_a_new_selection_even_in_the_same_direction() {
    let mut h = typing();
    highlight(&mut h);
    let mut window = Selected::new("ghbdtn");
    window.focus.token = 9;
    h.state.window = Box::new(window);
    let before = Instant::now();
    highlight(&mut h);
    assert!(h.state.selection_gesture.unwrap().start >= before);
}

#[test]
fn select_all_can_extend_the_same_primary_owner_but_other_commands_cancel_it() {
    for (code, modifier) in [(29, ModState::CTRL), (125, ModState::META)] {
        let mut h = typing();
        h.state.window = Box::new(Selected {
            select_all: modifier,
            ..Selected::new("ghbdtn")
        });
        highlight(&mut h);
        let start = h.state.selection_gesture.unwrap().start;
        h.key(code, EventKind::Press, modifier);
        h.key(30, EventKind::Press, modifier);
        h.key(30, EventKind::Release, modifier);
        h.key(code, EventKind::Release, ModState::NONE);
        assert_eq!(h.state.selection_gesture.unwrap().start, start);
        h.key(code, EventKind::Press, modifier);
        h.key(47, EventKind::Press, modifier);
        assert!(h.state.selection_gesture.is_none());
    }
}

#[test]
fn erasing_select_all_starts_a_fresh_word_with_no_old_undo() {
    for (code, modifier) in [(29, ModState::CTRL), (125, ModState::META)] {
        let mut h = typing();
        h.state.window = Box::new(Selected {
            select_all: modifier,
            ..Selected::new("ghbdtn")
        });
        h.type_keys(&[35, 18, 38, 38, 24]);
        h.key(code, EventKind::Press, modifier);
        h.key(KEY_A, EventKind::Press, modifier);
        h.key(KEY_A, EventKind::Release, modifier);
        h.key(code, EventKind::Release, ModState::NONE);
        h.type_keys(&[14]);
        assert_eq!(h.state.manual_actions(), (false, false));
        assert!(h.state.selection_gesture.is_none());
        assert!(h.calls.lock().unwrap().is_empty());
        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        h.state.finish_pending().unwrap();
        assert_eq!(
            *h.calls.lock().unwrap(),
            [Backspace(7), Text("привет ".into())]
        );
    }
}

#[test]
fn super_a_is_not_select_all_on_linux() {
    let mut h = typing();
    highlight(&mut h);
    h.key(125, EventKind::Press, ModState::META);
    h.key(KEY_A, EventKind::Press, ModState::META);
    h.key(KEY_A, EventKind::Release, ModState::META);
    h.key(125, EventKind::Release, ModState::NONE);
    assert!(h.state.selection_gesture.is_none());
    h.type_keys(&[14]);
    assert!(h.state.buffer.is_discarding());
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    h.state.finish_pending().unwrap();
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn terminal_output_is_not_an_editable_selection_and_ctrl_a_can_move_the_caret() {
    for app in [
        "org.gnome.Terminal",
        "kitty",
        "com.apple.Terminal",
        "com.googlecode.iterm2",
    ] {
        let mut h = typing();
        let mut window = Selected::new("ghbdtn");
        window.focus.app = Some(kbd53_platform::AppId(app.into()));
        window.reads.clear(); // A selection request would panic.
        h.state.window = Box::new(window);
        highlight(&mut h);
        h.type_keys(&[PAUSE]);
        h.key(KEY_A, EventKind::Press, ModState::CTRL);
        h.key(KEY_A, EventKind::Release, ModState::NONE);
        assert!(h.state.selection_gesture.is_none());
        h.type_keys(&[14]);
        assert!(h.state.buffer.is_discarding());
        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        h.state.finish_pending().unwrap();
        assert!(h.calls.lock().unwrap().is_empty());
        // The guard covers the possible fragment, not the next complete word.
        h.type_keys(&GHBDTN);
        h.type_keys(&[PAUSE]);
        assert_eq!(
            *h.calls.lock().unwrap(),
            [Backspace(6), Text("привет".into())]
        );
    }
}

#[test]
fn changing_fields_between_select_all_and_backspace_invalidates_the_gesture() {
    let mut h = typing();
    h.key(KEY_A, EventKind::Press, ModState::CTRL);
    h.key(KEY_A, EventKind::Release, ModState::NONE);
    assert!(h.state.selection_gesture.is_some());
    h.state.window = Box::new(MockActiveAppObserver {
        next: Some(kbd53_platform::AppId("another.editor".into())),
    });
    h.type_keys(&[14]);
    assert!(h.state.selection_gesture.is_none());
    assert!(h.state.buffer.is_discarding());
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    h.state.finish_pending().unwrap();
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn deleting_part_of_a_word_cannot_turn_its_suffix_into_an_automatic_edit() {
    for gesture in [Some(105), None] {
        let mut h = typing();
        if let Some(code) = gesture {
            h.key(code, EventKind::Press, ModState::SHIFT);
            h.key(code, EventKind::Release, ModState::NONE);
        }
        h.type_keys(&[14]);
        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        h.state.finish_pending().unwrap();
        assert!(h.calls.lock().unwrap().is_empty());
    }
}

#[test]
fn keyboard_range_extends_in_one_direction_and_restarts_after_reversal() {
    let mut h = typing();
    let first = Instant::now() - Duration::from_secs(2);
    h.state
        .on_key(RawKeyEvent {
            raw_code: 105,
            kind: EventKind::Press,
            timestamp: first,
            modifiers: ModState::SHIFT,
        })
        .unwrap();
    h.key(105, EventKind::Repeat, ModState::SHIFT);
    let gesture = h.state.selection_gesture.unwrap();
    assert_eq!(gesture.start, first);
    assert!(gesture.end > first);
    h.key(105, EventKind::Release, ModState::SHIFT);
    h.key(106, EventKind::Press, ModState::SHIFT);
    assert!(h.state.selection_gesture.unwrap().start > first);
}

#[test]
fn focus_change_during_either_selection_read_vetoes_input() {
    for remaining in [1, 0] {
        let mut h = typing();
        let mut window = Selected::new("ghbdtn");
        window.move_on_read = Some(remaining);
        h.state.window = Box::new(window);
        highlight(&mut h);
        assert!(apply_word(&mut h.state, 1).is_err());
        assert!(h.calls.lock().unwrap().is_empty());
        assert!(!h.state.has_history());
        assert!(h.state.selection_gesture.is_none());
    }
}

#[test]
fn zero_backspaces_are_reserved_for_a_verified_selection() {
    let mut h = typing();
    for (count, text) in [(0, "привет"), (1, "")] {
        let previous = edit::EditRange::Previous(count);
        assert!(edit::guarded_edit(&mut h.state, RU, previous, text, "").is_err());
    }
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
}

#[test]
fn changing_the_range_text_or_input_before_replay_aborts_the_whole_edit() {
    for (after, interrupted) in [
        (None, false),
        (Some(range("ghbdtn", 6)), false),
        (Some(range("hello", 5)), false),
        (Some(range("ghbdtn", 5)), true),
    ] {
        let mut h = typing();
        let mut window = Selected::new("ghbdtn");
        window.reads[1] = after;
        if interrupted {
            window.interrupt = Some(h.state.latest.clone());
        }
        h.state.window = Box::new(window);
        highlight(&mut h);
        assert!(apply_word(&mut h.state, 1).is_err());
        if !interrupted {
            assert_eq!(h.state.current_layout, US);
        }
        assert!(h.calls.lock().unwrap().is_empty());
        assert!(!h.state.has_history());
        assert_eq!(h.state.statistics.corrections, 0);
    }
}

#[test]
fn moving_the_caret_or_changing_focus_discards_the_selection_gesture() {
    for code in [106, 1, 15, 28, 14, 111, 0] {
        let mut h = typing();
        h.state.window = Box::new(Selected::new("ghbdtn"));
        highlight(&mut h);
        h.type_keys(&[code, PAUSE]);
        assert!(h.calls.lock().unwrap().is_empty());
        assert!(h.state.selection_gesture.is_none());
    }
    let mut h = typing();
    highlight(&mut h);
    let mut window = Selected::new("ghbdtn");
    window.focus.token = 8;
    h.state.window = Box::new(window);
    h.state.check_idle_focus();
    h.type_keys(&[PAUSE]);
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn blocked_focus_pause_and_disabled_hotkeys_never_request_selected_text() {
    for mode in 0..4 {
        let mut h = typing();
        let mut window = Selected::new("ghbdtn");
        window.reads.clear();
        h.state.paused = mode == 0;
        window.focus.restricted = mode == 1;
        if mode == 2 {
            h.state.cfg.general.hotkey = Hotkey::Off;
        }
        if mode == 3 {
            window.focus.app = Some(kbd53_platform::AppId("KeepOut".into()));
            h.state.cfg.apps.blocklist.push("keepout".into());
        }
        h.state.window = Box::new(window);
        highlight(&mut h);
        h.type_keys(&[PAUSE, F12, 42, 42]);
        assert!(h.calls.lock().unwrap().is_empty());
    }
}
