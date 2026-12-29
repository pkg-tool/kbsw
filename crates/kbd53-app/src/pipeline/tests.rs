mod apps;
mod backlog;
mod commands;
mod cycle;
mod delivery;
mod history;
mod layouts;
mod literals;
#[path = "tests/memory.rs"]
mod memory_tests;
mod rules;
mod selection;
mod short_words;
mod shortcuts;
mod timing;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::edit::{apply_convert, apply_word};
use crate::ipc::{IpcListener, IpcRequest, IpcResponse};
use crossbeam_channel::bounded;
use kbd53_core::layout::LayoutMap;
use kbd53_core::rules::Dictionaries;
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
    // These physical keys intentionally have the same glyphs in US and DE.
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

impl OrchState {
    fn set_dictionary(&mut self, layout: LayoutId, words: HashSet<String>) {
        let mut dicts = self.detector.dictionaries().clone();
        dicts.insert(layout, words);
        self.detector = Detector::new(dicts, self.cfg.detection.min_word_len)
            .with_rules(self.detector.rules().clone());
        self.examples.clear();
    }
}

fn take_calls(h: &TestHarness) -> Vec<kbd53_platform::mock::InjectorCall> {
    std::mem::take(&mut *h.calls.lock().unwrap())
}

fn test_harness(
    layouts: Vec<Layout>,
    current_layout: LayoutId,
    dicts: Dictionaries,
) -> TestHarness {
    let injector = MockInjector::new();
    let calls = Arc::clone(&injector.log);
    let contexts = Arc::clone(&injector.layout_contexts);
    let controller = MockLayoutController::new(layouts, current_layout);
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
    let deps = Dependencies {
        dictionary_dirs: Vec::new(),
        input: Box::new(kbd53_platform::mock::MockInputSource::default()),
        injector: Box::new(injector),
        layout: layout_ctl,
        window: Box::new(MockActiveAppObserver { next: None }),
        config_path: None,
        socket_path: PathBuf::new(),
        version: "test",
        layout_toggle_keys: Vec::new(),
    };
    let mut state = runtime::prepare(deps, cfg, |cfg, _, _| {
        Detector::new(dicts, cfg.detection.min_word_len)
    })
    .unwrap()
    .state;
    // A new test editor starts at the beginning of an empty field.
    state.run_start = RunStart::Cleared;
    TestHarness {
        state,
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
    assert_eq!(undo(&mut harness.state).unwrap(), "undone");
    assert_eq!(harness.state.current_layout, US);
    assert!(harness.calls.lock().unwrap().is_empty());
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
fn automatic_switch_without_retyping_undoes_only_the_keyboard_once() {
    for cycle in [false, true] {
        let mut h = typing();
        h.state.cfg.general.cycle_word = cycle;
        h.state.cfg.detection.allow_retype = false;
        h.state.cfg.general.hotkey = Hotkey::DoubleShift;
        h.type_keys(&[34, 35, 48, 32, 20, 49, 57]); // ghbdtn and Space
        assert_eq!(h.state.current_layout, RU);
        assert!(h.state.manual_actions().1);
        h.type_keys(&[54, 54]);
        assert_eq!(h.state.current_layout, US);
        assert!(!h.state.manual_actions().1);
        assert_eq!(undo(&mut h.state).unwrap(), "nothing to undo");
        assert_eq!(*h.switches.lock().unwrap(), [RU, US]);
        assert!(h.calls.lock().unwrap().is_empty());
    }
}

#[test]
fn fresh_input_invalidates_a_layout_only_undo() {
    let mut h = typing();
    h.state.cfg.detection.allow_retype = false;
    h.type_keys(&[34, 35, 48, 32, 20, 49, 57]);
    assert!(h.state.manual_actions().1);
    h.type_keys(&[47]); // м
    assert_eq!(undo(&mut h.state).unwrap(), "nothing to undo");
    assert_eq!(h.state.current_layout, RU);
    assert_eq!(*h.switches.lock().unwrap(), [RU]);
    assert!(h.calls.lock().unwrap().is_empty());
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

const RU: LayoutId = LayoutId(1);
const GHBDTN: [u32; 6] = [34, 35, 48, 32, 20, 49];
const CAPS: u32 = 58;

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
        let timestamp = Instant::now();
        self.state
            .receive_key(
                RawKeyEvent {
                    raw_code,
                    kind,
                    modifiers,
                    timestamp,
                },
                timestamp,
            )
            .unwrap();
    }

    fn type_keys(&mut self, codes: &[u32]) {
        for &code in codes {
            let modifiers = match code {
                42 | 54 => ModState::SHIFT,
                56 | RIGHT_OPTION => ModState::ALT,
                CAPS => ModState::CAPS_LOCK,
                _ => ModState::NONE,
            };
            self.key(code, EventKind::Press, modifiers);
            self.key(code, EventKind::Release, ModState::NONE);
            // These are separate, deliberate shortcut gestures. Tests
            // of key rollover use key() and advance the timer explicitly.
            if self
                .state
                .pending
                .as_ref()
                .is_some_and(|p| p.ready.is_some() && matches!(p.action, Action::Word(_)))
            {
                self.state.finish_pending().unwrap();
            }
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

// Model a new press while the desktop returns from its first switch.
// No replacement event has been written at that point.
fn queue_input_on_switch(h: &mut TestHarness) {
    struct Arriving {
        latest: Arc<AtomicU64>,
        injector: MockInjector,
    }

    impl InputInjector for Arriving {
        fn set_layout_context(&mut self, _: &[Layout], _: LayoutId) {
            self.latest.store(1, Ordering::Release);
        }

        fn replace(
            &mut self,
            count: u32,
            text: &str,
            check: &dyn Fn() -> Result<(), PlatformError>,
            check_field: &mut dyn FnMut() -> Result<(), PlatformError>,
        ) -> Result<(), PlatformError> {
            self.injector.replace(count, text, check, check_field)
        }
    }

    h.state.injector = Box::new(Arriving {
        latest: h.state.latest.clone(),
        injector: MockInjector {
            log: h.calls.clone(),
            ..MockInjector::default()
        },
    });
}

fn typing_with_german() -> TestHarness {
    let mut h = typing();
    let german = LayoutId(8);
    h.state.layouts.insert(
        1,
        Layout {
            id: german,
            code: "de".into(),
            language: "de".into(),
            display_name: "de".into(),
            map: kbd53_linux::keymap::build_for_code("de").unwrap(),
        },
    );
    h.state.cfg.general.cycle_word = true;
    h.state
        .set_dictionary(german, ["haus".into(), "zur".into()].into());
    h
}

struct TestWindow(Focus);

impl ActiveAppObserver for TestWindow {
    fn focus(&mut self) -> Result<Focus, PlatformError> {
        Ok(self.0.clone())
    }
}
