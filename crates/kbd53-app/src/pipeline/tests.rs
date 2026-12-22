use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use kbd53_core::layout::LayoutMap;
use kbd53_platform::mock::InjectorCall::{Backspace, Text};
use kbd53_platform::mock::MockActiveAppObserver;
use kbd53_platform::mock::{MockInjector, MockLayoutController};

use super::edit::execute_convert;
use super::*;
use kbd53_core::buffer::Terminator;

const US: LayoutId = LayoutId(0);
const DE: LayoutId = LayoutId(1);

fn us_layout() -> Layout {
    let mut map = LayoutMap::new();
    map.insert(35, 'h', 'H');
    map.insert(30, 'a', 'A');
    map.insert(22, 'u', 'U');
    map.insert(31, 's', 'S');
    map.insert(57, ' ', ' ');
    Layout {
        id: US,
        code: "us".into(),
        language: "en".into(),
        display_name: "US".into(),
        map,
    }
}

fn de_layout() -> Layout {
    let mut map = LayoutMap::new();
    // These physical keys intentionally have the same glyphs in US and
    // DE. The required effect is target activation, not text rewriting.
    map.insert(35, 'h', 'H');
    map.insert(30, 'a', 'A');
    map.insert(22, 'u', 'U');
    map.insert(31, 's', 'S');
    map.insert(57, ' ', ' ');
    Layout {
        id: DE,
        code: "de".into(),
        language: "de".into(),
        display_name: "German".into(),
        map,
    }
}

struct TestHarness {
    state: OrchState,
    calls: Arc<Mutex<Vec<kbd53_platform::mock::InjectorCall>>>,
    contexts: Arc<Mutex<Vec<LayoutId>>>,
    switches: Arc<Mutex<Vec<LayoutId>>>,
    active: Arc<Mutex<LayoutId>>,
}

fn test_harness(
    layouts: Vec<Layout>,
    current_layout: LayoutId,
    dicts: Dictionaries,
) -> TestHarness {
    let injector = MockInjector::new();
    let calls = Arc::clone(&injector.log);
    let contexts = Arc::clone(&injector.layout_contexts);
    let controller = MockLayoutController::new(layouts.clone(), current_layout);
    let switches = Arc::clone(&controller.switch_log);
    let active = Arc::clone(&controller.current);
    let layout_ctl = Box::new(controller);
    let cfg = kbd53_config::Config {
        detection: kbd53_config::DetectionConfig {
            switch_settle_ms: 0,
            ..Default::default()
        },
        ..Default::default()
    };
    let detector = Detector::new(dicts.clone(), cfg.detection.min_word_len);
    let buffer = build_buffer(&cfg, &layouts);
    TestHarness {
        state: OrchState {
            cfg,
            layouts,
            current_layout,
            focus: Focus::default(),
            window: Box::new(MockActiveAppObserver { next: None }),
            latest: Arc::new(AtomicU64::new(0)),
            processed: 0,
            held: HashSet::new(),
            wait_release: false,
            shift: None,
            pending: None,
            overlap: None,
            undo: None,
            paused: false,
            statistics: Statistics::default(),
            buffer,
            detector,
            injector: Box::new(injector),
            layout_ctl,
            config_path: None,
            version: "test",
            last_toggle: None,
            layout_toggle_keys: Vec::new(),
            sentence_units: Vec::new(),
            sentence_last_event: None,
            dicts,
        },
        calls,
        contexts,
        switches,
        active,
    }
}

#[test]
fn raw_decode_uses_modifier_snapshot_and_selected_layout() {
    let event = RawKeyEvent {
        raw_code: 35,
        modifiers: ModState::SHIFT,
        kind: EventKind::Press,
        timestamp: Instant::now(),
    };
    let decoded = decode_raw_event(&[us_layout(), de_layout()], DE, event);
    assert_eq!(decoded.layout, DE);
    assert_eq!(decoded.text, Some('H'));
    assert!(decoded.modifiers.contains(ModState::SHIFT));
}

#[test]
fn manual_same_text_switches_target_without_injecting() {
    let layouts = vec![us_layout(), de_layout()];
    let mut de_words = HashSet::new();
    de_words.insert("haus".to_string());
    let mut dicts = Dictionaries::new();
    dicts.insert(DE, de_words);
    let mut harness = test_harness(layouts, US, dicts);
    harness.state.sentence_units = vec![
        ReplacementUnit::new(35, false, 'h'),
        ReplacementUnit::new(30, false, 'a'),
        ReplacementUnit::new(22, false, 'u'),
        ReplacementUnit::new(31, false, 's'),
    ];

    assert_eq!(
        execute_convert(&mut harness.state, DE).unwrap(),
        "already correct"
    );
    assert_eq!(harness.state.current_layout, DE);
    assert_eq!(*harness.switches.lock().unwrap(), vec![DE]);
    assert!(harness.calls.lock().unwrap().is_empty());
    assert_eq!(harness.contexts.lock().unwrap().last().copied(), Some(DE));
}

#[test]
fn reading_a_changed_layout_updates_injector_without_echo() {
    let mut harness = test_harness(vec![us_layout(), de_layout()], US, Dictionaries::new());
    *harness.active.lock().unwrap() = DE;
    harness.state.refresh_context().unwrap();

    assert_eq!(harness.state.current_layout, DE);
    assert!(harness.switches.lock().unwrap().is_empty());
    assert_eq!(harness.contexts.lock().unwrap().last().copied(), Some(DE));
}

#[test]
fn unsafe_terminator_touches_neither_layout_nor_text() {
    // Enter, Tab, Backspace and the arrows all arrive as `NonText`: the
    // caret may have moved or the text was already submitted. Switching
    // the layout here used to flip the user's input language behind
    // their back on every Enter and on every Backspace-to-fix-a-typo.
    let mut harness = test_harness(vec![us_layout(), de_layout()], US, Dictionaries::new());
    let word = kbd53_core::Word {
        text: "haus".into(),
        layout: US,
        keystrokes: vec![(35, false), (30, false), (22, false), (31, false)],
        terminator: Terminator::NonText,
        terminator_stroke: None,
    };

    if let Some(edit) = edit::plan_switch(&harness.state, US, DE, &word, "haus", 4).unwrap() {
        apply_switch(&mut harness.state, edit).unwrap();
    }
    assert_eq!(harness.state.current_layout, US, "layout must not move");
    assert!(harness.switches.lock().unwrap().is_empty());
    assert!(harness.calls.lock().unwrap().is_empty());
    assert_eq!(harness.state.statistics.switches_done, 0);
}

#[test]
fn command_modifier_terminator_touches_neither_layout_nor_text() {
    let mut harness = test_harness(vec![us_layout(), de_layout()], US, Dictionaries::new());
    let word = kbd53_core::Word {
        text: "haus".into(),
        layout: US,
        keystrokes: vec![(35, false), (30, false), (22, false), (31, false)],
        terminator: Terminator::CommandModifier,
        terminator_stroke: None,
    };

    if let Some(edit) = edit::plan_switch(&harness.state, US, DE, &word, "haus", 4).unwrap() {
        apply_switch(&mut harness.state, edit).unwrap();
    }
    assert_eq!(harness.state.current_layout, US);
    assert!(harness.switches.lock().unwrap().is_empty());
    assert!(harness.calls.lock().unwrap().is_empty());
}

#[test]
fn same_text_on_a_safe_terminator_still_activates_the_target() {
    // The US/DE case: identical glyphs, so nothing needs rewriting, but
    // leaving the old layout active would make the next y/z key wrong.
    let mut harness = test_harness(vec![us_layout(), de_layout()], US, Dictionaries::new());
    let word = kbd53_core::Word {
        text: "haus".into(),
        layout: US,
        keystrokes: vec![(35, false), (30, false), (22, false), (31, false)],
        terminator: Terminator::Whitespace(' '),
        terminator_stroke: None,
    };

    if let Some(edit) = edit::plan_switch(&harness.state, US, DE, &word, "haus", 4).unwrap() {
        apply_switch(&mut harness.state, edit).unwrap();
    }
    assert_eq!(harness.state.current_layout, DE);
    assert_eq!(*harness.switches.lock().unwrap(), vec![DE]);
    assert!(
        harness.calls.lock().unwrap().is_empty(),
        "identical text must not be erased and retyped"
    );
}

#[test]
fn partial_replacement_erases_only_the_converted_tail() {
    // `backspaces` is the plan's, not the whole word: a leading edge the
    // user meant as punctuation is already correct on screen.
    let mut harness = test_harness(vec![us_layout(), de_layout()], US, Dictionaries::new());
    let word = kbd53_core::Word {
        text: "xhaus".into(),
        layout: US,
        keystrokes: vec![
            (45, false),
            (35, false),
            (30, false),
            (22, false),
            (31, false),
        ],
        terminator: Terminator::Whitespace(' '),
        terminator_stroke: None,
    };

    let edit = edit::plan_switch(&harness.state, US, DE, &word, "HAUS", 4)
        .unwrap()
        .unwrap();
    apply_switch(&mut harness.state, edit).unwrap();
    let calls = harness.calls.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![
            // 4 core characters plus the space terminator — the leading
            // `x` is untouched.
            kbd53_platform::mock::InjectorCall::Backspace(5),
            kbd53_platform::mock::InjectorCall::Text("HAUS ".into()),
        ]
    );
}

#[test]
fn physical_toggle_precedes_desktop_update_but_expires() {
    let mut h = test_harness(vec![us_layout(), de_layout()], US, Dictionaries::new());
    h.state.observe_toggle();
    h.state.refresh_context().unwrap();
    assert_eq!(h.state.current_layout, DE);
    h.state.last_toggle = Some((US, Instant::now() - TOGGLE_GRACE));
    h.state.refresh_context().unwrap();
    assert_eq!(h.state.current_layout, US);
}

const RU: LayoutId = LayoutId(1);
const GHBDTN: [u32; 6] = [34, 35, 48, 32, 20, 49];

fn typing() -> TestHarness {
    let layouts = [(US, "us", "en"), (RU, "ru+mac", "ru")].map(|(id, name, language)| Layout {
        id,
        code: name.split('+').next().unwrap().into(),
        language: language.into(),
        display_name: name.into(),
        map: kbd53_linux::keymap::build_for_code(name).unwrap(),
    });
    let mut dicts = Dictionaries::new();
    dicts.insert(US, HashSet::from(["hello".into()]));
    dicts.insert(
        RU,
        HashSet::from(["привет".into(), "мир".into(), "я".into()]),
    );
    let mut h = test_harness(layouts.into(), US, dicts);
    h.state.wait_release = true;
    h
}

impl TestHarness {
    fn key(&mut self, raw_code: u32, kind: EventKind, modifiers: ModState) {
        self.state
            .on_key(RawKeyEvent {
                raw_code,
                kind,
                modifiers,
                timestamp: Instant::now(),
            })
            .unwrap();
    }

    fn type_keys(&mut self, codes: &[u32]) {
        for &code in codes {
            let modifiers = if matches!(code, 42 | 54) {
                ModState::SHIFT
            } else {
                ModState::NONE
            };
            self.key(code, EventKind::Press, modifiers);
            self.key(code, EventKind::Release, ModState::NONE);
        }
        // Simulate the timer firing once the sequence has settled.
        if self
            .state
            .pending
            .as_ref()
            .is_some_and(|p| p.ready.is_some())
        {
            self.state.finish_pending().unwrap();
        }
    }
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

#[test]
fn queued_typing_cancels_the_edit_before_switching() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    h.key(57, EventKind::Press, ModState::NONE);
    h.state.latest.store(1, Ordering::Release);
    h.key(57, EventKind::Release, ModState::NONE);
    h.state.finish_pending().unwrap();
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

struct TestWindow(Focus);

impl ActiveAppObserver for TestWindow {
    fn focus(&mut self) -> Result<Focus, PlatformError> {
        Ok(self.0.clone())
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
