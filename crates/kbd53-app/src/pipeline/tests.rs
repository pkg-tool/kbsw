mod apps;
mod backlog;
mod layouts;
#[path = "tests/memory.rs"]
mod memory_tests;
mod rules;
mod selection;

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
    let buffer = build_buffer(&cfg, &layouts, current_layout);
    TestHarness {
        state: OrchState {
            dictionary_dirs: Vec::new(),
            memory: memory::AppLayouts::default(),
            cfg,
            layouts,
            current_layout,
            focus: Focus::default(),
            window: Box::new(MockActiveAppObserver { next: None }),
            latest: Arc::new(AtomicU64::new(0)),
            focus_events: Arc::new(AtomicU64::new(0)),
            processed: 0,
            held: HashSet::new(),
            input_since: Instant::now(),
            wait_release: false,
            modifier_tap: None,
            pending: None,
            overlap: None,
            undo: None,
            paused: false,
            editing: None,
            statistics: Statistics::default(),
            buffer,
            detector,
            injector: Box::new(injector),
            layout_ctl,
            config_path: None,
            version: "test",
            last_toggle: None,
            toggle_count: 0,
            layout_known: true,
            layouts_changed: false,
            layout_toggle_keys: Vec::new(),
            last_word: None,
            pointer_down: None,
            selection_gesture: None,
            hint: None,
            suggestions: suggestions::Suggestions::default(),
            caps_interrupted: false,
            sentence_units: Vec::new(),
            sentence_last_event: None,
            last_release: None,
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
    h.state.dicts.insert(RU, ["буфер".into()].into());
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
        ) -> Result<(), PlatformError> {
            self.injector.replace(count, text, check)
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
        ) -> Result<(), PlatformError> {
            self.1.replace(count, text, check_input)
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
    h.state.dicts.insert(german, ["haus".into()].into());
    h.state.detector = Detector::new(h.state.dicts.clone(), 3);
    h
}

#[test]
fn auto_switch_with_no_visible_change_allows_cycle_and_undo() {
    let mut h = typing_with_german();
    let haus = [35, 30, 22, 31, 57];
    h.type_keys(&haus);
    assert_eq!(h.state.current_layout, LayoutId(8));
    assert_eq!(undo(&mut h.state).unwrap(), "undone");
    assert_eq!(h.state.current_layout, US);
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

#[test]
fn automatic_edits_allow_for_the_desktop_switch_and_actual_key_gap() {
    let ms = Duration::from_millis;
    let direct = ms(0);
    let indirect = ms(17);
    for (gap, confirmation, expected) in [
        (8, direct, 130),
        (39, direct, 130),
        (40, direct, 0),
        (8, indirect, 180),
        (60, indirect, 180),
        (150, indirect, 180),
        (179, indirect, 180),
        (180, indirect, 100),
    ] {
        assert_eq!(auto_delay(ms(gap), confirmation), ms(expected));
    }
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
