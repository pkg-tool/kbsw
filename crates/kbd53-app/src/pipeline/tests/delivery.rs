use super::*;
use crate::pipeline::edit::{guarded_edit, EditRange};
use kbd53_platform::window::Selection;

struct AsyncWindow {
    connected: bool,
}

impl ActiveAppObserver for AsyncWindow {
    fn focus(&mut self) -> Result<Focus, PlatformError> {
        Ok(Focus::default())
    }

    fn commit_delay(&self) -> Result<Duration, PlatformError> {
        if self.connected {
            Ok(Duration::from_millis(50))
        } else {
            Err(PlatformError::Unavailable("window lost".into()))
        }
    }

    fn selection(
        &mut self,
        _: &Focus,
        _: SelectionGesture,
    ) -> Result<Option<Selection>, PlatformError> {
        Ok(Some(phrase_selection()))
    }
}

fn phrase_selection() -> Selection {
    Selection {
        text: "ghbdtn vbh".into(),
        token: 1,
    }
}

type Writes = Arc<Mutex<Vec<(Instant, u32, String)>>>;

struct Recorder {
    writes: Writes,
    interrupt: Option<Arc<AtomicU64>>,
}

impl InputInjector for Recorder {
    fn erase_delay(&self, count: u32) -> Duration {
        if count >= 77 {
            Duration::from_millis(57)
        } else {
            Duration::ZERO
        }
    }

    fn replace(
        &mut self,
        count: u32,
        text: &str,
        check: &dyn Fn() -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        check()?;
        self.writes
            .lock()
            .unwrap()
            .push((Instant::now(), count, text.into()));
        if let Some(serial) = self.interrupt.take() {
            serial.fetch_add(1, Ordering::Release);
        }
        Ok(())
    }
}

fn setup() -> (TestHarness, Writes) {
    let mut h = typing();
    h.state.window = Box::new(AsyncWindow { connected: true });
    let writes = Writes::default();
    h.state.injector = Box::new(Recorder {
        writes: writes.clone(),
        interrupt: None,
    });
    (h, writes)
}

#[test]
fn async_auto_waits_for_a_quiet_gap_before_erasing() {
    let (mut h, writes) = setup();
    h.type_keys(&GHBDTN);
    let before = Instant::now();
    h.key(57, EventKind::Press, ModState::NONE);
    h.key(57, EventKind::Release, ModState::NONE);
    let ready = h.state.pending.as_ref().unwrap().ready.unwrap();
    assert!(ready.duration_since(before) >= Duration::from_millis(180));
    h.key(105, EventKind::Press, ModState::NONE);
    h.key(105, EventKind::Release, ModState::NONE);
    assert!(h.state.pending.is_none());
    assert!(writes.lock().unwrap().is_empty());
}

#[test]
fn direct_delivery_keeps_the_shorter_wait_for_fast_typing() {
    for ascii in [false, true] {
        let (mut h, _) = setup();
        if ascii {
            crate::pipeline::edit::switch(&mut h.state, RU).unwrap();
            h.type_keys(&[35, 18, 38, 38, 24]);
        } else {
            h.state.window = Box::new(MockActiveAppObserver { next: None });
            h.type_keys(&GHBDTN);
        }
        h.key(57, EventKind::Press, ModState::NONE);
        h.key(57, EventKind::Release, ModState::NONE);
        let ready = h.state.pending.as_ref().unwrap().ready.unwrap();
        assert!(ready <= Instant::now() + Duration::from_millis(130));
    }
}

#[test]
fn pending_text_waits_for_both_a_release_and_clear_modifiers() {
    let (mut h, writes) = setup();
    h.type_keys(&GHBDTN);
    h.key(57, EventKind::Press, ModState::NONE);
    h.key(42, EventKind::Press, ModState::SHIFT);
    h.key(57, EventKind::Release, ModState::NONE);
    assert!(h.state.pending.as_ref().unwrap().ready.is_none());
    h.key(42, EventKind::Release, ModState::SHIFT);
    assert!(h.state.pending.as_ref().unwrap().ready.is_none());
    assert!(writes.lock().unwrap().is_empty());
}

#[test]
fn async_commits_wait_for_backspaces_and_leave_direct_keys_together() {
    let (mut h, writes) = setup();
    guarded_edit(&mut h.state, RU, EditRange::Previous(6), "привет", "").unwrap();
    guarded_edit(&mut h.state, US, EditRange::Previous(6), "ghbdtn", "").unwrap();
    let writes = writes.lock().unwrap();
    assert_eq!(writes.len(), 3);
    assert_eq!((writes[0].1, writes[0].2.as_str()), (6, ""));
    assert_eq!((writes[1].1, writes[1].2.as_str()), (0, "привет"));
    assert!(writes[1].0.duration_since(writes[0].0) >= Duration::from_millis(50));
    assert_eq!((writes[2].1, writes[2].2.as_str()), (6, "ghbdtn"));
}

#[test]
fn losing_the_client_before_correction_neither_switches_nor_erases() {
    let (mut h, writes) = setup();
    h.state.window = Box::new(AsyncWindow { connected: false });
    assert!(guarded_edit(&mut h.state, RU, EditRange::Previous(3), "мир", "").is_err());
    assert_eq!(h.state.current_layout, US);
    assert!(writes.lock().unwrap().is_empty());
}

#[test]
fn async_commits_keep_the_space_between_two_words() {
    let (mut h, writes) = setup();
    guarded_edit(&mut h.state, RU, EditRange::Previous(11), "привет мир ", "").unwrap();
    let writes = writes.lock().unwrap();
    assert_eq!(writes.len(), 3);
    assert_eq!((writes[0].1, writes[0].2.as_str()), (11, ""));
    assert_eq!((writes[1].1, writes[1].2.as_str()), (0, "привет "));
    assert_eq!((writes[2].1, writes[2].2.as_str()), (0, "мир "));
    assert!(writes[2].0.duration_since(writes[1].0) >= Duration::from_millis(50));
}

#[test]
fn async_phrase_rechecks_both_the_field_and_layout_between_words() {
    struct Move {
        writes: Writes,
        field: bool,
        layout: &'static str,
    }

    impl ActiveAppObserver for Move {
        fn focus(&mut self) -> Result<Focus, PlatformError> {
            Ok(Focus::default())
        }

        fn context(&mut self) -> Result<(Focus, Option<String>), PlatformError> {
            let mut field = Focus::default();
            if self.writes.lock().unwrap().is_empty() {
                return Ok((field, None));
            }
            field.token = u64::from(self.field);
            Ok((field, Some(self.layout.into())))
        }

        fn commit_delay(&self) -> Result<Duration, PlatformError> {
            Ok(Duration::from_millis(2))
        }
    }

    for (field, layout, allowed) in [
        (false, "ru+mac", true),
        (true, "ru+mac", false),
        (false, "us", false),
    ] {
        let (mut h, writes) = setup();
        h.state.window = Box::new(Move {
            writes: writes.clone(),
            field,
            layout,
        });
        let result = guarded_edit(&mut h.state, RU, EditRange::Previous(10), "привет мир", "");
        assert_eq!(result.is_ok(), allowed);
        let writes = writes.lock().unwrap();
        assert_eq!(writes.len(), if allowed { 3 } else { 2 });
        assert_eq!(writes[1].2, "привет ");
    }
}

#[test]
fn async_selection_starts_with_text_and_skips_an_empty_write() {
    let (mut h, writes) = setup();
    h.state.selection_gesture = Some(SelectionGesture {
        start: Instant::now(),
        end: Instant::now(),
        key: Some(30),
    });
    let expected = phrase_selection();
    guarded_edit(
        &mut h.state,
        RU,
        EditRange::Selected(&expected),
        "привет мир",
        &expected.text,
    )
    .unwrap();
    let writes = writes.lock().unwrap();
    assert_eq!(writes.len(), 2);
    assert_eq!((writes[0].1, writes[0].2.as_str()), (0, "привет "));
    assert_eq!((writes[1].1, writes[1].2.as_str()), (0, "мир"));
}

#[test]
fn asynchronous_commit_cannot_follow_focus_or_input_into_another_field() {
    for focus in [false, true] {
        let (mut h, writes) = setup();
        let serial = if focus {
            &h.state.focus_events
        } else {
            &h.state.latest
        };
        h.state.injector = Box::new(Recorder {
            writes: writes.clone(),
            interrupt: Some(serial.clone()),
        });
        h.type_keys(&GHBDTN);
        let result = guarded_edit(&mut h.state, RU, EditRange::Previous(6), "привет", "");
        assert!(matches!(result, Err(PlatformError::Unavailable(_))));
        let writes = writes.lock().unwrap();
        assert_eq!(writes.len(), 1);
        assert_eq!((writes[0].1, writes[0].2.as_str()), (6, ""));
        assert!(h.state.undo.is_none() && h.state.last_word.is_none());
    }
}

#[test]
fn asynchronous_delivery_checks_the_forward_change_and_its_undo_before_switching() {
    for (text, undo_text) in [
        ("м ".repeat(16), "v ".repeat(16)),
        ("v ".repeat(16), "м ".repeat(16)),
        ("М.".repeat(16), "м.".repeat(16)),
        ("привет мир ".repeat(7), "ghbdtn vbh ".repeat(7)),
        ("ghbdtn vbh ".repeat(7), "привет мир ".repeat(7)),
    ] {
        let (mut h, writes) = setup();
        let selection = Selection {
            text: undo_text.clone(),
            token: 2,
        };
        let result = guarded_edit(
            &mut h.state,
            RU,
            EditRange::Selected(&selection),
            &text,
            &undo_text,
        );
        assert!(matches!(result, Err(PlatformError::Unsupported(_))));
        assert_eq!(h.state.hint.unwrap().1, "shorter-selection");
        assert_eq!(h.state.current_layout, US);
        assert!(h.switches.lock().unwrap().is_empty());
        assert!(writes.lock().unwrap().is_empty());
        assert!(h.state.undo.is_none());
    }
}

#[test]
fn native_and_single_word_edits_keep_the_full_selection_limit() {
    for asynchronous in [false, true] {
        let (mut h, writes) = setup();
        let phrase = if asynchronous {
            "м".repeat(256)
        } else {
            h.state.window = Box::new(MockActiveAppObserver { next: None });
            "м ".repeat(128)
        };
        guarded_edit(
            &mut h.state,
            RU,
            EditRange::Previous(256),
            &phrase,
            &"v".repeat(256),
        )
        .unwrap();
        let output = writes.lock().unwrap();
        assert_eq!(output.last().unwrap().2, phrase);
        assert_eq!(output.len(), if asynchronous { 2 } else { 1 });
        assert!(h.state.hint.is_none());
    }
}
