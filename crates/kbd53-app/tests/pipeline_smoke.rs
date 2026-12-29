//! Exercise the real pipeline and IPC with queued physical keys and a mock desktop.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use kbd53_app::ipc;
use kbd53_app::pipeline::{run, Dependencies};
use kbd53_config::Config;
use kbd53_core::{Layout, LayoutId, LayoutMap};
use kbd53_platform::mock::{
    InjectorCall, MockActiveAppObserver, MockInjector, MockInputSource, MockLayoutController,
};
use kbd53_platform::window::{Focus, Shortcuts};
use kbd53_platform::{ActiveAppObserver, InputSource, PlatformError};

const EN: LayoutId = LayoutId(0);
const RU: LayoutId = LayoutId(1);
const DE: LayoutId = LayoutId(2);
const CAPS: u32 = 58;
const SPACE: u32 = 57;
const ENTER: u32 = 28;

fn layout(id: LayoutId, code: &str, language: &str, letters: &[(u32, char)]) -> Layout {
    let mut map = LayoutMap::new();
    for &(key, ch) in letters {
        map.insert(key, ch, ch.to_uppercase().next().unwrap());
    }
    map.insert(SPACE, ' ', ' ');
    if id == EN {
        map.insert(51, ',', '<');
        map.insert(52, '.', '>');
    }
    if id != DE {
        map.insert(53, '/', '?');
    }
    Layout {
        id,
        code: code.into(),
        language: language.into(),
        display_name: code.into(),
        map,
    }
}

fn english() -> Layout {
    layout(
        EN,
        "us",
        "en",
        &[
            (18, 'e'),
            (20, 't'),
            (22, 'u'),
            (24, 'o'),
            (30, 'a'),
            (31, 's'),
            (32, 'd'),
            (34, 'g'),
            (35, 'h'),
            (38, 'l'),
            (48, 'b'),
            (49, 'n'),
        ],
    )
}

fn russian() -> Layout {
    layout(
        RU,
        "ru",
        "ru",
        &[
            (18, 'у'),
            (20, 'е'),
            (24, 'щ'),
            (30, 'ф'),
            (31, 'ы'),
            (32, 'в'),
            (34, 'п'),
            (35, 'р'),
            (38, 'д'),
            (48, 'и'),
            (49, 'т'),
            (51, 'б'),
            (52, 'ю'),
        ],
    )
}

struct Output {
    calls: Vec<InjectorCall>,
    switches: Vec<LayoutId>,
    contexts: Vec<LayoutId>,
    current: LayoutId,
}

impl Output {
    #[track_caller]
    fn replaced(&self, target: LayoutId, count: u32, text: &str) {
        assert_eq!(self.switches, [target]);
        assert_eq!(self.current, target);
        assert_eq!(self.contexts.last(), Some(&target));
        assert_eq!(
            self.calls,
            [
                InjectorCall::Backspace(count),
                InjectorCall::Text(text.into())
            ]
        );
    }

    #[track_caller]
    fn unchanged(&self, initial: LayoutId) {
        assert!(self.calls.is_empty(), "unexpected edit: {:?}", self.calls);
        assert!(
            self.switches.is_empty(),
            "unexpected switches: {:?}",
            self.switches
        );
        assert_eq!(self.current, initial);
        assert_eq!(self.contexts, [initial]);
    }
}

// STATUS and key processing run on the same thread. Wait for the last
// press to finish before sending a manual command or shutting down.
fn wait_for_input(socket: &Path, expected: &str) -> Result<String, ipc::IpcError> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let reply = ipc::send(socket, "STATUS");
        let complete = reply
            .as_ref()
            .is_ok_and(|s| s.split_whitespace().any(|field| field == expected));
        if complete || Instant::now() >= deadline {
            return reply;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn input_failure_releases_shortcuts_and_the_socket_before_returning() {
    use std::sync::{Arc, Mutex};

    struct Disconnected;
    impl InputSource for Disconnected {
        fn poll(&mut self, _: Duration) -> Result<Option<kbd53_core::RawKeyEvent>, PlatformError> {
            Err(PlatformError::Unavailable("disconnected".into()))
        }
    }

    struct Panel(Arc<Mutex<Vec<Shortcuts>>>);
    impl ActiveAppObserver for Panel {
        fn focus(&mut self) -> Result<Focus, PlatformError> {
            Ok(Focus::default())
        }

        fn controls_changed(&mut self, keys: Shortcuts) {
            self.0.lock().unwrap().push(keys);
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("kbd53.sock");
    let changes = Arc::new(Mutex::new(Vec::new()));
    let deps = Dependencies {
        dictionary_dirs: Vec::new(),
        input: Box::new(Disconnected),
        injector: Box::new(MockInjector::new()),
        layout: Box::new(MockLayoutController::new(vec![english(), russian()], EN)),
        window: Box::new(Panel(changes.clone())),
        config_path: None,
        socket_path: socket.clone(),
        version: "test",
        layout_toggle_keys: Vec::new(),
    };
    let mut cfg = Config::default();
    cfg.general.hotkey = kbd53_config::Hotkey::F12;
    cfg.general.case_hotkey = kbd53_config::Hotkey::Off;
    assert!(matches!(
        run(deps, cfg),
        Err(kbd53_app::RunError::Platform(PlatformError::Unavailable(reason))) if reason == "disconnected"
    ));
    assert!(!socket.exists());
    let changes = changes.lock().unwrap();
    assert!(changes.iter().any(|keys| keys.word == Some(88)));
    assert_eq!(changes.last(), Some(&Shortcuts::default()));
}

fn replay(
    initial: LayoutId,
    keys: &[u32],
    second: Layout,
    mut cfg: Config,
    commands: &[(&str, &str)],
) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("kbd53.sock");
    cfg.ipc.socket = socket.clone();
    cfg.validate().unwrap();
    let controller = MockLayoutController::new(vec![english(), second], initial);
    let injector = MockInjector::new();
    let deps = Dependencies {
        dictionary_dirs: Vec::new(),
        input: Box::new(MockInputSource::new(keys)),
        injector: Box::new(injector.clone()),
        layout: Box::new(controller.clone()),
        window: Box::new(MockActiveAppObserver { next: None }),
        config_path: Some(dir.path().join("config.toml")),
        socket_path: socket.clone(),
        version: "test",
        layout_toggle_keys: vec![CAPS],
    };

    let worker = thread::spawn(move || run(deps, cfg));
    let event_count = format!("events={}", keys.len());
    let status = wait_for_input(&socket, &event_count);
    let replies: Vec<_> = commands
        .iter()
        .map(|(command, _)| ipc::send(&socket, command))
        .collect();
    let quit = ipc::send(&socket, "QUIT").unwrap();
    assert_eq!(quit, "OK bye");
    worker.join().unwrap().unwrap();
    assert!(!socket.exists(), "IPC socket left behind after QUIT");
    for (&(command, expected), reply) in commands.iter().zip(replies) {
        let reply = reply.unwrap();
        if command == "STATUS" {
            assert!(
                reply.split_whitespace().any(|s| s == expected),
                "expected {expected}, got {reply}"
            );
        } else {
            assert_eq!(reply, expected, "{command}");
        }
    }

    let status = status.unwrap();
    assert!(status.starts_with("OK "), "{status}");
    let switches = controller.switch_log.lock().unwrap().clone();
    let before_convert = if commands.is_empty() {
        switches.len()
    } else {
        0
    };
    let words = keys.iter().filter(|&&k| matches!(k, SPACE | ENTER)).count();
    for expected in [
        event_count,
        format!("words={words}"),
        format!("switches={before_convert}"),
    ] {
        assert!(
            status.split_whitespace().any(|s| s == expected),
            "expected {expected}, got {status}"
        );
    }

    let current = *controller.current.lock().unwrap();
    let contexts = injector.layout_contexts.lock().unwrap().clone();
    Output {
        calls: injector.calls(),
        switches,
        contexts,
        current,
    }
}

fn automatic(initial: LayoutId, keys: &[u32]) -> Output {
    replay(initial, keys, russian(), Config::default(), &[])
}

fn manual(initial: LayoutId, keys: &[u32], expected: &str) -> Output {
    let mut cfg = Config::default();
    cfg.detection.min_word_len = cfg.detection.max_word_len;
    replay(initial, keys, russian(), cfg, &[("CONVERT", expected)])
}

#[test]
fn ipc_cycles_the_same_word_and_exposes_only_actions_that_remain_available() {
    let mut cfg = Config::default();
    cfg.general.cycle_word = true;
    let output = replay(
        EN,
        &[34, 35, 48, 32, 20, 49],
        russian(),
        cfg,
        &[
            ("STATUS", "can_word=true"),
            ("WORD", "OK converted word"),
            ("STATUS", "can_word=true"),
            ("CYCLE ON", "OK cycle_word=true"),
            ("WORD", "OK converted word"),
            ("STATUS", "corrections=2"),
            ("UNDO", "OK undone"),
            ("STATUS", "can_word=false"),
            ("STATUS", "can_undo=false"),
            ("CYCLE OFF", "OK cycle_word=false"),
            ("STATUS", "cycle_word=false"),
        ],
    );
    assert_eq!(output.switches, [RU, EN, RU]);

    let output = replay(
        EN,
        &[34, 35, 48, 32, 20, 49],
        russian(),
        Config::default(),
        &[
            ("WORD", "OK converted word"),
            ("STATUS", "can_word=false"),
            ("STATUS", "can_undo=true"),
            ("WORD", "OK nothing to convert"),
            ("CYCLE ON", "OK cycle_word=true"),
            ("STATUS", "can_undo=false"),
            ("WORD", "OK nothing to convert"),
        ],
    );
    output.replaced(RU, 6, "привет");
}

#[test]
fn caps_toggle_uses_tracked_en_layout_when_controller_stays_ru() {
    let out = automatic(RU, &[CAPS, 34, 35, 48, 32, 20, 49, SPACE]);
    assert_eq!(out.contexts, [RU, EN, RU]);
    out.replaced(RU, 7, "привет ");
}

#[test]
fn caps_toggle_uses_tracked_ru_layout_when_controller_stays_en() {
    let out = automatic(EN, &[CAPS, 35, 18, 38, 38, 24, SPACE]);
    assert_eq!(out.contexts, [EN, RU, EN]);
    out.replaced(EN, 6, "hello ");
}

#[test]
fn orchestrator_keeps_valid_ru_word_privet() {
    automatic(RU, &[34, 35, 48, 32, 20, 49, SPACE]).unchanged(RU);
}

#[test]
fn switches_layout_and_retypes_when_dict_match_found() {
    automatic(RU, &[20, 18, 31, 20, SPACE]).replaced(EN, 5, "test ");
}

#[test]
fn manual_convert_preserves_unmapped_sentence_separators() {
    let keys = [20, 18, 31, 20, SPACE, 20, 18, 31, 20];
    manual(RU, &keys, "OK converted 9 chars").replaced(EN, 9, "test test");
}

#[test]
fn manual_convert_skips_already_correct_ru_sentence() {
    let keys = [34, 35, 48, 32, 20, 49, SPACE];
    manual(RU, &keys, "OK already correct").unchanged(RU);
}

#[test]
fn manual_convert_uses_tracked_layout_when_controller_is_stale() {
    let keys = [CAPS, 35, 18, 38, 38, 24, SPACE];
    let out = manual(EN, &keys, "OK converted 6 chars");
    assert_eq!(out.contexts, [EN, RU, EN]);
    out.replaced(EN, 6, "hello ");
}

#[test]
fn dictionary_only_haus_keeps_us_even_without_an_english_dictionary() {
    // The physical keys spell "haus" in both layouts. Only German has a
    // dictionary here, so its unique hit says nothing about the next key.
    let german = layout(
        DE,
        "de",
        "de",
        &[(35, 'h'), (30, 'a'), (22, 'u'), (31, 's')],
    );
    let mut cfg = Config::default();
    cfg.rules.dictionaries = vec!["de".into()];
    cfg.detection.return_layout_after_retype = true;
    cfg.detection.switch_settle_ms = 0;
    for retype in [false, true] {
        cfg.detection.allow_retype = retype;
        replay(
            EN,
            &[35, 30, 22, 31, SPACE],
            german.clone(),
            cfg.clone(),
            &[],
        )
        .unchanged(EN);
    }
}

#[test]
fn toggle_key_rotates_tracked_layout_without_system_api() {
    let out = automatic(EN, &[CAPS]);
    assert_eq!(out.contexts, [EN, RU]);
    assert_eq!(out.current, EN);
    assert!(out.switches.is_empty());
    assert!(out.calls.is_empty());
}

#[test]
fn russian_word_containing_a_punctuation_key_is_corrected_whole() {
    // The first key in ",eath" is a comma in English and a letter in Russian.
    automatic(EN, &[51, 18, 30, 20, 35, SPACE]).replaced(RU, 6, "буфер ");
}

#[test]
fn enter_neither_switches_the_layout_nor_rewrites_the_text() {
    automatic(EN, &[34, 35, 48, 32, 20, 49, ENTER]).unchanged(EN);
}
