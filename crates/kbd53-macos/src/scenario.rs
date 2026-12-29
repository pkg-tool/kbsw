//! Complete gestures through the real service, with no tap or system input.
//! On macOS with WindowServer the input and replacement events are CGEvents.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use kbd53_app::{ipc, run, Dependencies};
use kbd53_config::{Config, Hotkey, Rule};
use kbd53_core::{EventKind, Layout, LayoutId, ModState, RawKeyEvent};
use kbd53_platform::mock::{InjectorCall::*, MockInjector, MockLayoutController};
use kbd53_platform::window::{AppId, Focus, Selection, SelectionGesture, Shortcuts};
use kbd53_platform::{
    ActiveAppObserver, InputInjector, InputSource, LayoutController, PlatformError,
};

use crate::desktop::test_layout;
use crate::keys::{load_shortcuts, store_shortcuts, Keyboard, SystemShortcuts};

const WORD: &[u16] = &[0x05, 0x04, 0x0b, 0x02, 0x11, 0x2d]; // G H B D T N
const Y: u16 = 0x10;
const Z: u16 = 0x06;
const F12: u16 = 0x6f;
const F15: u16 = 0x71;
const LEFT_OPTION: u16 = 0x3a;
const RIGHT_OPTION: u16 = 0x3d;

fn layout(id: u32, name: &str, language: &str, letters: &str) -> Layout {
    let keys = WORD.iter().copied().chain([Y, Z]);
    test_layout(
        id,
        &format!("com.apple.keylayout.{name}"),
        language,
        keys.zip(letters.chars()),
    )
}

fn abc() -> Layout {
    layout(0, "ABC", "en-US", "ghbdtnyz")
}

fn russian(id: u32) -> Layout {
    layout(id, "Russian", "ru", "приветня")
}

// Unsupported TIS maps can leave holes in the service's layout IDs.
fn three_layouts() -> Vec<Layout> {
    vec![abc(), layout(2, "German", "de-DE", "ghbdtnzy"), russian(5)]
}

fn phrase_layouts() -> Vec<Layout> {
    // Quartz positions in keyboard row order, including the key for [ and х.
    let codes = [
        0x0c, 0x0d, 0x0e, 0x0f, 0x11, 0x10, 0x20, 0x22, 0x1f, 0x23, 0x21, 0x00, 0x01, 0x02, 0x03,
        0x05, 0x04, 0x26, 0x28, 0x25, 0x06, 0x07, 0x08, 0x09, 0x0b, 0x2d, 0x2e,
    ];
    let source = |id, name, language, text: &str| {
        test_layout(id, name, language, codes.into_iter().zip(text.chars()))
    };
    vec![
        source(
            0,
            "com.apple.keylayout.ABC",
            "en-US",
            "qwertyuiop[asdfghjklzxcvbnm",
        ),
        source(
            1,
            "com.apple.keylayout.Russian",
            "ru",
            "йцукенгшщзхфывапролдячсмить",
        ),
    ]
}

// Unlike the press-only mock, this source reports releases and accepts the
// next gesture after the service has committed the previous one.
struct Input(mpsc::Receiver<RawKeyEvent>);

impl InputSource for Input {
    fn poll(&mut self, timeout: Duration) -> Result<Option<RawKeyEvent>, PlatformError> {
        match self.0.recv_timeout(timeout) {
            Ok(event) => Ok(Some(event)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(_) => Err(PlatformError::Unavailable("test input closed".into())),
        }
    }
}

#[derive(Default)]
struct Foreground {
    focus: Focus,
    system: SystemShortcuts,
    caret: Option<isize>,
    selection: Option<&'static str>,
    activate_on_switch: Option<AppId>,
    notify: Option<Box<dyn Fn() + Send + Sync>>,
    session: Option<Box<dyn Fn() + Send + Sync>>,
    observed: Option<mpsc::Sender<()>>,
}

#[derive(Clone)]
struct Desktop {
    controller: MockLayoutController,
    identifiers: HashMap<LayoutId, String>,
    stale: Arc<AtomicBool>,
    change_on_switch: Arc<AtomicBool>,
    checks: Arc<AtomicU32>,
    restricted: Arc<AtomicBool>,
    shortcut: Arc<AtomicU32>,
    composing: Arc<AtomicBool>,
    foreground: Arc<Mutex<Foreground>>,
}

impl ActiveAppObserver for Desktop {
    fn select_all_modifier(&self) -> ModState {
        crate::desktop::SELECT_ALL_MODIFIER
    }

    fn watch_focus(&mut self, notify: Box<dyn Fn() + Send + Sync>) -> bool {
        self.foreground.lock().unwrap().notify = Some(notify);
        true
    }

    fn watch_session(&mut self, notify: Box<dyn Fn() + Send + Sync>) -> bool {
        self.foreground.lock().unwrap().session = Some(notify);
        true
    }

    fn focus(&mut self) -> Result<Focus, PlatformError> {
        let mut foreground = self.foreground.lock().unwrap();
        let mut focus = foreground.focus.clone();
        focus.restricted = self.restricted.load(SeqCst) || self.composing.load(SeqCst);
        if let Some(observed) = foreground.observed.take() {
            let _ = observed.send(());
        }
        Ok(focus)
    }

    fn context(&mut self) -> Result<(Focus, Option<String>), PlatformError> {
        let focus = self.focus()?;
        if focus.restricted {
            return Ok((focus, None));
        }
        Ok((focus, Some(self.identifiers[&self.current()?].clone())))
    }

    fn controls_changed(&mut self, keys: Shortcuts) {
        let active =
            SystemShortcuts::resolve(keys, || Some(self.foreground.lock().unwrap().system));
        store_shortcuts(&self.shortcut, active);
    }

    fn active_shortcuts(&self, _: Shortcuts) -> Shortcuts {
        load_shortcuts(&self.shortcut)
    }

    fn typing_matches(
        &mut self,
        focus: &Focus,
        length: usize,
        minimum: usize,
        from_start: bool,
        _: Instant,
    ) -> Result<Option<bool>, PlatformError> {
        crate::desktop::check_caret(focus, length, minimum, from_start, |token| {
            let mut foreground = self.foreground.lock().unwrap();
            assert_eq!(token, foreground.focus.token);
            foreground.caret.take().unwrap_or(-2)
        })
    }

    fn selection(
        &mut self,
        _: &Focus,
        _: SelectionGesture,
    ) -> Result<Option<Selection>, PlatformError> {
        assert!(!self.restricted.load(SeqCst));
        let foreground = self.foreground.lock().unwrap();
        Ok(Some(Selection {
            text: foreground
                .selection
                .expect("unexpected selection read")
                .into(),
            token: 7,
        }))
    }
}

impl LayoutController for Desktop {
    fn check_layouts(&self) -> Result<(), PlatformError> {
        self.checks.fetch_add(1, SeqCst);
        if self.stale.load(SeqCst) {
            return Err(PlatformError::LayoutsChanged("restart required".into()));
        }
        Ok(())
    }

    fn list(&self) -> Result<Vec<Layout>, PlatformError> {
        self.controller.list()
    }

    fn current(&self) -> Result<LayoutId, PlatformError> {
        if self.composing.load(SeqCst) {
            return Err(PlatformError::Unsupported("input method".into()));
        }
        self.controller.current()
    }

    fn switch_to(
        &mut self,
        id: LayoutId,
        window: u64,
        input: &mut dyn InputInjector,
    ) -> Result<(), PlatformError> {
        self.controller.switch_to(id, window, input)?;
        if self.change_on_switch.swap(false, SeqCst) {
            self.stale.store(true, SeqCst);
        }
        // A focus change inside TISSelectInputSource can be visible to AX
        // before the activation notification reaches the service.
        let mut foreground = self.foreground.lock().unwrap();
        if let Some(app) = foreground.activate_on_switch.take() {
            foreground.focus.token += 1;
            foreground.focus.app = Some(app);
        }
        Ok(())
    }
}

struct Session {
    dir: tempfile::TempDir,
    socket: PathBuf,
    desktop: Desktop,
    injector: MockInjector,
    tx: mpsc::Sender<RawKeyEvent>,
    worker: thread::JoinHandle<()>,
    keyboard: Keyboard,
    #[cfg(target_os = "macos")]
    quartz: Option<crate::input::tests::Quartz>,
    count: usize,
}

impl Session {
    fn app_profiles() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let settings = format!(
            r#"
            [general]
            hotkey = "F12"
            case_hotkey = "{}"
            cycle_word = true
            [apps]
            blocklist = ["com.example.Private"]
            manual_only = ["com.example.Editor"]
            [rules]
            dictionaries = []
            [[rules.entries]]
            pattern = "ghbdtn"
            target = "com.apple.keylayout.Russian"
        "#,
            Hotkey::Pause.name()
        );
        std::fs::write(&path, settings).unwrap();
        let cfg = kbd53_config::load(Some(&path)).unwrap();
        Self::start_with(vec![abc(), russian(1)], false, dir, cfg)
    }

    fn start(layouts: Vec<Layout>, composing: bool) -> Self {
        let mut cfg = Config::default();
        cfg.general.hotkey = Hotkey::DoubleShift;
        cfg.general.cycle_word = true;
        cfg.rules.dictionaries = vec!["ru".into()];
        Self::start_with(layouts, composing, tempfile::tempdir().unwrap(), cfg)
    }

    fn phrases() -> Self {
        // The extra connectors need both the English and Russian dictionaries.
        let mut cfg = Config::default();
        cfg.general.hotkey = Hotkey::DoubleShift;
        Self::start_with(phrase_layouts(), false, tempfile::tempdir().unwrap(), cfg)
    }

    fn option_case() -> Self {
        let mut cfg = Config::default();
        cfg.general.hotkey = Hotkey::DoubleShift;
        // Only macOS exposes this setting. On Linux supply the same config
        // directly so the Quartz decoding and service path are still tested.
        if !cfg!(target_os = "macos") {
            cfg.general.case_hotkey = Hotkey::DoubleRightOption;
        }
        let s = Self::start_with(
            vec![abc(), russian(1)],
            false,
            tempfile::tempdir().unwrap(),
            cfg,
        );
        #[cfg(target_os = "macos")]
        assert_eq!(
            s.command("CASEKEY DoubleRightOption"),
            "OK case_key=DoubleRightOption"
        );
        s
    }

    fn start_with(
        layouts: Vec<Layout>,
        composing: bool,
        dir: tempfile::TempDir,
        cfg: Config,
    ) -> Self {
        let socket = dir.path().join("test.sock");
        let injector = MockInjector::new();
        let desktop = Desktop {
            identifiers: layouts
                .iter()
                .map(|l| (l.id, l.display_name.clone()))
                .collect(),
            controller: MockLayoutController::new(layouts, LayoutId(0)),
            composing: Arc::new(AtomicBool::new(composing)),
            restricted: Arc::default(),
            shortcut: Arc::default(),
            stale: Arc::default(),
            change_on_switch: Arc::default(),
            checks: Arc::default(),
            foreground: Arc::new(Mutex::new(Foreground {
                focus: Focus {
                    token: 1,
                    ..Focus::default()
                },
                ..Foreground::default()
            })),
        };
        let (tx, rx) = mpsc::channel();
        #[cfg(target_os = "macos")]
        let (quartz, output) =
            crate::input::tests::devices(Arc::clone(&desktop.shortcut), injector.clone());
        #[cfg(not(target_os = "macos"))]
        let output = Box::new(injector.clone());
        let deps = Dependencies {
            dictionary_dirs: Vec::new(),
            input: Box::new(Input(rx)),
            injector: output,
            layout: Box::new(desktop.clone()),
            window: Box::new(desktop.clone()),
            config_path: Some(dir.path().join("config.toml")),
            socket_path: socket.clone(),
            version: "test",
            layout_toggle_keys: vec![],
        };
        let worker = thread::spawn(move || run(deps, cfg).expect("mock service failed"));
        let mut session = Self {
            dir,
            socket,
            desktop,
            injector,
            tx,
            worker,
            keyboard: Keyboard::default(),
            #[cfg(target_os = "macos")]
            quartz,
            count: 0,
        };
        session.tap(&[]); // Wait for IPC and the initial controls.
        session
    }

    fn tap(&mut self, keys: &[u16]) {
        self.type_keys(keys, 0);
    }

    fn shifted(&mut self, keys: &[u16]) {
        self.type_keys(keys, 0x20002);
    }

    fn clear_document(&mut self) {
        let left_command = (1 << 20) | 0x08;
        self.send(0x37, None, left_command, false);
        self.send(0x00, Some(EventKind::Press), left_command, false);
        self.send(0x00, Some(EventKind::Release), left_command, false);
        self.send(0x37, None, 0, false);
        self.tap(&[0x33]); // Delete after Command+A
    }

    fn type_abc(&mut self, text: &str) {
        let layouts = self.desktop.list().unwrap();
        assert_eq!(self.desktop.current().unwrap(), layouts[0].id);
        let keys: Vec<_> = text
            .chars()
            .map(|ch| {
                let (code, shift) = crate::keys::typing_key(&layouts[0].map, ch).unwrap();
                assert!(!shift);
                code
            })
            .collect();
        // Keep the entire phrase in one burst, with no STATUS wait at spaces.
        self.tap(&keys);
    }

    fn check_suffix_and_undo(&mut self, original: &str, corrected: &str) {
        let replacement =
            |from: &str, to: &str| [Backspace(from.chars().count() as u32), Text(to.into())];
        assert_eq!(
            self.edits(),
            replacement(original, corrected),
            "{original:?}"
        );
        assert_eq!(self.desktop.current().unwrap(), LayoutId(1));
        self.tap(&[0x3c, 0x3c]); // Double right Shift
        assert_eq!(self.edits(), replacement(corrected, original));
        assert_eq!(self.desktop.current().unwrap(), LayoutId(0));
        assert_eq!(self.command("UNDO"), "OK nothing to undo");
    }

    fn select(&mut self, text: Option<&'static str>) {
        self.desktop.foreground.lock().unwrap().selection = text;
        if let Some(text) = text {
            self.shifted(&vec![0x7b; text.chars().count()]);
        }
    }

    fn shortcuts(&self) -> Shortcuts {
        load_shortcuts(&self.desktop.shortcut)
    }

    // Keep the same editor and token even across a fast round trip. The
    // service cannot sample focus until all queued transitions have fired.
    fn session_edges(&self, restricted: &[bool]) -> String {
        let (tx, rx) = mpsc::channel();
        {
            let mut foreground = self.desktop.foreground.lock().unwrap();
            foreground.observed = Some(tx);
            for &blocked in restricted {
                self.desktop.restricted.store(blocked, SeqCst);
                foreground.session.as_ref().expect("session listener")();
            }
        }
        rx.recv_timeout(Duration::from_secs(2))
            .expect("session change not observed");
        self.command("STATUS")
    }

    fn activate(&self, app: Option<&str>, mode: &str) -> String {
        let (tx, rx) = mpsc::channel();
        {
            let mut foreground = self.desktop.foreground.lock().unwrap();
            foreground.focus.token += 1;
            foreground.focus.app = app.map(|id| AppId(id.into()));
            foreground.observed = Some(tx);
            foreground.notify.as_ref().expect("focus listener")();
        }
        // Wait for the notification, then use STATUS as a barrier. Neither a
        // key nor ACTIVEAPP may initiate the change to the reserved shortcuts.
        rx.recv_timeout(Duration::from_millis(750))
            .expect("focus not observed");
        let status = self.command("STATUS");
        let enabled = mode != "off";
        assert!(status.contains(&format!("mode={mode}")), "{status}");
        assert!(status.contains(&format!("shortcuts={enabled}")), "{status}");
        assert!(status.contains("app_ids=true"), "{status}");
        assert_eq!(
            self.shortcuts(),
            Shortcuts {
                word: enabled.then_some(88),
                case: enabled.then_some(119),
            }
        );
        assert_eq!(
            self.command("ACTIVEAPP"),
            format!("OK id={}", app.unwrap_or_default())
        );
        status
    }

    fn send(&mut self, mac: u16, phase: Option<EventKind>, flags: u64, expected: bool) {
        let (event, reserved) =
            self.keyboard
                .key(mac, phase, flags, self.shortcuts(), Instant::now());
        assert_eq!(reserved, expected, "Quartz key {mac:#x}, {phase:?}");
        #[cfg(target_os = "macos")]
        let event = match &self.quartz {
            Some(quartz) => quartz.key(mac, phase, flags, &event, reserved),
            None => event,
        };
        self.tx.send(event).unwrap();
        self.count += 1;
    }

    fn key_phase(&mut self, mac: u16, phase: EventKind) {
        self.send(mac, Some(phase), 0, mac == F12);
        self.tap(&[]);
    }

    fn type_keys(&mut self, keys: &[u16], modifiers: u64) {
        let shortcuts = self.shortcuts();
        // A shifted shortcut is completed only after both physical releases.
        if modifiers != 0 {
            self.send(0x38, None, modifiers, false);
        }
        for &mac in keys {
            let modifier = match mac {
                0x38 => 0x20002,
                0x3c => 0x20004,
                LEFT_OPTION => 0x80020,
                RIGHT_OPTION => 0x80040,
                0x39 => 0x10000, // One lock-on / lock-off pair, both flagsChanged.
                _ => 0,
            };
            let expected = match mac {
                F12 => shortcuts.word == Some(88) || (shortcuts.case == Some(88) && modifiers == 0),
                F15 => {
                    shortcuts.word == Some(119) || (shortcuts.case == Some(119) && modifiers == 0)
                }
                _ => false,
            };
            for kind in [EventKind::Press, EventKind::Release] {
                let phase = (modifier == 0).then_some(kind);
                let flags = modifiers
                    | if kind == EventKind::Press {
                        modifier
                    } else {
                        0
                    };
                self.send(mac, phase, flags, expected);
            }
        }
        if modifiers != 0 {
            self.send(0x38, None, 0, false);
        }
        // STATUS runs on the same thread as the edits. Wait until it has
        // processed the release and its timer, even for an unchanged word.
        let expected = format!("events={}", self.count);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !ipc::send(&self.socket, "STATUS").is_ok_and(|s| {
            s.split_whitespace().any(|f| f == expected) && s.contains("scheduled=false")
        }) {
            assert!(
                !self.worker.is_finished(),
                "service exited before {expected}"
            );
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {expected}"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn command(&self, command: &str) -> String {
        ipc::send(&self.socket, command).unwrap()
    }

    fn edits(&self) -> Vec<kbd53_platform::mock::InjectorCall> {
        std::mem::take(&mut *self.injector.log.lock().unwrap())
    }

    fn config_path(&self) -> PathBuf {
        self.dir.path().join("config.toml")
    }

    fn reload(&self, settings: &str) {
        let config = format!(
            "[general]\nhotkey = 'F12'\ncycle_word = true\n[rules]\ndictionaries = ['ru']\n{settings}\n"
        );
        std::fs::write(self.config_path(), config).unwrap();
        assert_eq!(self.command("RELOAD"), "OK reloaded");
        assert_eq!(self.shortcuts().word, Some(88));
    }

    fn wait_for_edit(&self) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.injector.log.lock().unwrap().len() < 2 {
            assert!(Instant::now() < deadline, "automatic edit missing");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn unchanged_word(&mut self) {
        let source = self.desktop.current().unwrap();
        self.tap(WORD);
        self.tap(&[0x31]);
        // The last physical release can schedule an edit up to 100 ms later.
        // Use STATUS as a barrier before checking the untouched document.
        thread::sleep(Duration::from_millis(130));
        assert!(self.command("STATUS").contains("can_undo=false"));
        assert_eq!(self.desktop.current().unwrap(), source);
        assert!(self.edits().is_empty());
    }

    fn undo_automatic_word(&mut self) {
        self.tap(WORD);
        self.tap(&[0x31]);
        self.wait_for_edit();
        assert_eq!(self.edits(), [Backspace(7), Text("привет ".into())]);
        assert_eq!(self.command("UNDO"), "OK undone");
        assert_eq!(self.edits(), [Backspace(7), Text("ghbdtn ".into())]);
    }

    fn offer(&self) -> u64 {
        let status = self.command("STATUS").to_lowercase();
        assert!(!status.contains("ghbdtn") && !status.contains("привет"));
        status
            .split_whitespace()
            .find_map(|field| field.strip_prefix("offer="))
            .expect("missing offer ID")
            .parse()
            .unwrap()
    }

    fn restart(self) -> Self {
        let layouts = self.desktop.list().unwrap();
        let path = self.config_path();
        let dir = self.stop();
        let cfg = kbd53_config::load(Some(&path)).unwrap();
        Self::start_with(layouts, false, dir, cfg)
    }

    fn stop(self) -> tempfile::TempDir {
        assert_eq!(self.command("QUIT"), "OK bye");
        self.worker.join().unwrap();
        assert_eq!(load_shortcuts(&self.desktop.shortcut), Shortcuts::default());
        assert!(!self.socket.exists());
        self.dir
    }
}

#[test]
fn language_keeps_the_quartz_word_shortcut_keyboard_and_undo() {
    // Language changes affect all threads. Give this session its own process.
    const CHILD: &str = "KBD53_TEST_QUARTZ_LANGUAGE";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "scenario::language_keeps_the_quartz_word_shortcut_keyboard_and_undo",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        return;
    }
    kbd53_i18n::use_system_languages("ru-RU");
    let mut s = Session::start(vec![abc(), russian(1)], false);
    s.tap(WORD);
    let keys = s.shortcuts();
    assert_eq!(s.command("LANGUAGE de"), "OK language=de");
    let status = s.command("STATUS");
    assert!(status.contains("language=de lang=de") && status.contains("system_lang=ru"));
    assert!(status.contains("can_word=true"));
    assert_eq!(s.shortcuts(), keys);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(0));
    s.tap(&[0x38, 0x38]);
    assert_eq!(s.edits(), [Backspace(6), Text("привет".into())]);
    assert_eq!(s.command("LANGUAGE en"), "OK language=en");
    assert_eq!(s.desktop.current().unwrap(), LayoutId(1));
    assert!(s.command("STATUS").contains("can_undo=true"));
    assert_eq!(s.command("UNDO"), "OK undone");
    assert_eq!(s.edits(), [Backspace(6), Text("ghbdtn".into())]);
    assert_eq!(s.command("LANGUAGE auto"), "OK language=auto");
    assert!(s.command("STATUS").contains("language=auto lang=ru"));
    assert!(!std::fs::read_to_string(s.config_path())
        .unwrap()
        .contains("language"));
    s.stop();
}

#[test]
fn control_a_then_delete_may_join_lines_and_must_not_rewrite_a_suffix() {
    let mut s = Session::app_profiles();
    s.activate(Some("com.example.writer"), "global");
    s.tap(WORD);
    // Control+A moves to the start of a line in AppKit. Unlike Command+A,
    // it does not select the document for replacement.
    let left_control = (1 << 18) | 0x01;
    s.send(0x3b, None, left_control, false);
    s.send(0x00, Some(EventKind::Press), left_control, false);
    s.send(0x00, Some(EventKind::Release), left_control, false);
    s.send(0x3b, None, 0, false);
    s.tap(&[0x33]);
    s.unchanged_word();
    s.undo_automatic_word();
    s.stop();
}

#[test]
fn command_a_then_delete_allows_the_first_retyped_word_and_its_undo() {
    let mut s = Session::app_profiles();
    s.activate(Some("com.example.writer"), "global");
    s.tap(WORD);
    s.clear_document();
    assert!(s.edits().is_empty());
    assert_eq!(s.command("UNDO"), "OK nothing to undo");
    s.undo_automatic_word();
    s.stop();
}

#[test]
fn quartz_short_words_require_opt_in_and_undo_the_whole_phrase_once() {
    let mut s = Session::phrases();
    assert!(s.command("STATUS").contains("short_words=false"));
    s.clear_document();
    s.type_abc("b ghbdtn ");
    s.check_suffix_and_undo("ghbdtn ", "привет ");

    assert_eq!(s.command("SHORT-WORDS ON"), "OK short_words=true");
    assert!(s.command("STATUS").contains("short_words=true"));
    // Keep the Mac shortcut after reloading the saved profile on Linux too.
    assert_eq!(s.command("HOTKEY DoubleShift"), "OK hotkey=DoubleShift");
    let mut s = s.restart();
    assert!(s.command("STATUS").contains("short_words=true"));
    for (before, after) in [
        ("b ghbdtn ", "и привет "),
        ("f rfr ", "а как "),
        ("b z [jxe ", "и я хочу "),
        ("ghbdtn b vbh ", "привет и мир "),
    ] {
        s.clear_document();
        s.type_abc(before);
        s.check_suffix_and_undo(before, after);
    }
    s.clear_document();
    s.type_abc("plan b ghbdtn ");
    s.check_suffix_and_undo("ghbdtn ", "привет ");

    assert_eq!(s.command("SHORT-WORDS OFF"), "OK short_words=false");
    assert!(s.command("STATUS").contains("short_words=false"));
    s.clear_document();
    s.type_abc("b ghbdtn ");
    s.check_suffix_and_undo("ghbdtn ", "привет ");
    s.stop();
}

#[test]
fn quartz_isolated_short_word_waits_for_a_manual_request() {
    let mut s = Session::phrases();
    assert_eq!(s.command("SHORT-WORDS ON"), "OK short_words=true");
    s.clear_document();
    s.type_abc("b ");
    assert!(s.edits().is_empty());
    assert_eq!(s.desktop.current().unwrap(), LayoutId(0));
    s.tap(&[0x38, 0x38]); // Double left Shift
    s.check_suffix_and_undo("b ", "и ");
    s.stop();
}

#[test]
fn quartz_home_and_end_cannot_turn_a_word_ending_into_a_short_prefix() {
    let mut s = Session::phrases();
    let check = |s: &mut Session, start: &str, tail: &str| {
        s.clear_document();
        s.type_abc(start);
        s.tap(&[0x73, 0x77]); // Home, End
        s.type_abc(tail);
        // Deleting exactly seven characters leaves "quiz " or "web " intact.
        s.check_suffix_and_undo("ghbdtn ", "привет ");
    };
    check(&mut s, "qui", "z ghbdtn ");
    assert_eq!(s.command("SHORT-WORDS ON"), "OK short_words=true");
    check(&mut s, "we", "b ghbdtn ");
    s.stop();
}

#[test]
fn quartz_caret_can_confirm_a_fresh_field_or_veto_an_apparent_start() {
    let mut s = Session::phrases();
    assert_eq!(s.command("SHORT-WORDS ON"), "OK short_words=true");
    s.tap(&[0x73, 0x77]); // Navigation invalidated the start of this field.
    s.desktop.foreground.lock().unwrap().caret = Some(9);
    s.type_abc("b ghbdtn ");
    s.check_suffix_and_undo("b ghbdtn ", "и привет ");

    for offset in [8, 11] {
        s.clear_document();
        s.desktop.foreground.lock().unwrap().caret = Some(offset);
        s.type_abc("b ghbdtn ");
        s.check_suffix_and_undo("ghbdtn ", "привет ");
    }

    for offset in [13, 30] {
        s.clear_document();
        s.desktop.foreground.lock().unwrap().caret = Some(offset);
        s.type_abc("ghbdtn b vbh ");
        s.check_suffix_and_undo("ghbdtn b vbh ", "привет и мир ");
    }

    // An unsafe AX result, such as a selection or multiple cursors, must
    // veto even a final-word replacement despite the apparent fresh field.
    for offset in [-1, 3] {
        s.clear_document();
        s.desktop.foreground.lock().unwrap().caret = Some(offset);
        s.type_abc("b ghbdtn ");
        assert!(s.edits().is_empty());
        assert_eq!(s.desktop.current().unwrap(), LayoutId(0));
        assert_eq!(s.command("UNDO"), "OK nothing to undo");
    }
    s.stop();
}

#[test]
fn app_focus_updates_both_shortcuts_before_typing_and_keeps_the_global_switch() {
    let mut s = Session::app_profiles();
    assert_eq!(s.shortcuts(), Shortcuts::default()); // No bundle ID yet.
    let global = s.activate(Some("foo"), "global");
    assert!(global.contains("auto=true"));
    s.undo_automatic_word();

    let off = s.activate(Some("com.example.PRIVATE"), "off");
    assert!(off.contains("blocked=true") && off.contains("auto=true"));
    s.tap(&[F12, F15]); // Both keys must pass through the Quartz tap.
    s.tap(WORD);
    s.shifted(&[0x7b; 6]);
    // The selection mock panics if it is consulted without an explicit fixture.
    s.tap(&[F12, F15]);
    for command in ["WORD", "CASE", "UNDO", "CONVERT"] {
        assert!(s.command(command).starts_with("ERR "), "{command}");
    }
    assert!(s.edits().is_empty());

    let manual = s.activate(Some("com.example.editor"), "manual");
    assert!(manual.contains("auto=true") && manual.contains("blocked=false"));
    assert_eq!(s.command("WORD"), "OK nothing to convert");
    assert_eq!(s.command("UNDO"), "OK nothing to undo");
    s.unchanged_word();
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(7), Text("привет ".into())]);
    s.shifted(&[F12]);
    assert_eq!(s.edits(), [Backspace(7), Text("ghbdtn ".into())]);
    s.select(Some("Ghbdtn"));
    s.tap(&[F15]);
    assert_eq!(s.edits(), [Text("GHBDTN".into())]);
    s.select(None);
    assert!(s.command("STATUS").contains("can_undo=true"));

    // A second field in the same application has a different focus token.
    let second = s.activate(Some("com.example.editor"), "manual");
    assert!(second.contains("can_undo=false") && second.contains("can_word=false"));
    assert_eq!(s.command("UNDO"), "OK nothing to undo");
    s.activate(Some("foo"), "global");
    s.undo_automatic_word();
    assert_eq!(s.command("AUTO OFF"), "OK auto=false");
    s.activate(Some("com.example.Editor"), "manual");
    assert!(s.activate(Some("foo"), "global").contains("auto=false"));
    s.unchanged_word();
    assert!(
        !kbd53_config::load(Some(&s.config_path()))
            .unwrap()
            .general
            .auto
    );
    s.stop();
}

#[test]
fn focus_cancels_pending_quartz_shortcuts_and_unknown_ids_use_the_strictest_mode() {
    let mut s = Session::app_profiles();
    s.activate(Some("foo"), "global");
    s.tap(WORD);
    s.key_phase(F12, EventKind::Press);
    s.activate(Some("com.example.Editor"), "manual");
    s.key_phase(F12, EventKind::Release);
    assert!(s.edits().is_empty());
    assert_eq!(s.command("WORD"), "OK nothing to convert");

    s.tap(WORD);
    assert!(s.command("STATUS").contains("can_word=true"));
    assert!(s.activate(None, "off").contains("hint=unknown-off"));
    s.tap(WORD);
    s.activate(Some("foo"), "global");
    s.tap(&[F12]);
    assert!(s.edits().is_empty());

    // Hold the final space while visiting an excluded window and returning.
    // The automatic edit must not revive on release back in the same app.
    s.tap(WORD);
    s.key_phase(0x31, EventKind::Press);
    s.activate(Some("com.example.Private"), "off");
    s.activate(Some("foo"), "global");
    s.key_phase(0x31, EventKind::Release);
    thread::sleep(Duration::from_millis(130));
    assert!(s.command("STATUS").contains("can_word=false"));
    assert!(s.edits().is_empty());

    // Removing only the exclusion leaves unknown applications manual-only.
    let path = s.config_path();
    let apps = kbd53_config::load(Some(&path)).unwrap().apps;
    let mut manual = apps.clone();
    manual.blocklist.clear();
    kbd53_config::set_apps(Some(&path), &apps, &manual).unwrap();
    assert_eq!(s.command("RELOAD"), "OK reloaded");
    assert!(s.activate(None, "manual").contains("hint=unknown-manual"));
    s.unchanged_word();
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(7), Text("привет ".into())]);
    kbd53_config::set_apps(Some(&path), &manual, &Default::default()).unwrap();
    assert_eq!(s.command("RELOAD"), "OK reloaded");
    assert!(s.activate(None, "global").contains("can_undo=false"));
    s.stop();
}

#[test]
fn session_changes_disarm_shortcuts_and_never_revive_a_word_or_undo() {
    let mut s = Session::app_profiles();
    s.activate(Some("com.example.Editor"), "manual");
    s.tap(WORD);
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(6), Text("привет".into())]);
    assert!(s.command("STATUS").contains("can_undo=true"));

    let status = s.session_edges(&[true, false]);
    assert!(status.contains("can_undo=false"), "{status}");
    assert!(status.contains("can_word=false"), "{status}");
    s.shifted(&[F12]);
    assert!(s.edits().is_empty());

    s.tap(WORD);
    assert!(s.session_edges(&[true]).contains("blocked=true"));
    assert_eq!(s.shortcuts(), Shortcuts::default());
    s.tap(WORD);
    assert!(s.session_edges(&[false]).contains("blocked=false"));
    assert_eq!(s.shortcuts().word, Some(88));
    s.tap(&[F12]);
    assert!(s.edits().is_empty());
    s.tap(WORD);
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(6), Text("ghbdtn".into())]);
    s.stop();
}

#[test]
fn entering_an_excluded_app_during_the_undo_switch_vetoes_the_rewrite() {
    let mut s = Session::app_profiles();
    s.activate(Some("com.example.Editor"), "manual");
    s.tap(WORD);
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(6), Text("привет".into())]);

    s.desktop.foreground.lock().unwrap().activate_on_switch =
        Some(AppId("com.example.Private".into()));
    s.shifted(&[F12]);
    // The source change succeeded, but the original caret no longer exists.
    assert_eq!(s.desktop.current().unwrap(), LayoutId(0));
    assert_eq!(s.shortcuts(), Shortcuts::default());
    assert!(s.command("STATUS").contains("mode=off"));
    s.activate(Some("com.example.Editor"), "manual");
    assert_eq!(s.command("UNDO"), "OK nothing to undo");
    assert_eq!(s.command("WORD"), "OK nothing to convert");
    assert!(s.edits().is_empty());
    s.stop();
}

#[test]
fn quartz_gestures_cycle_undo_and_respect_pause_and_secure_focus() {
    let mut s = Session::start(vec![abc(), russian(1)], true);
    // Login while an IME is selected. Stay running, report no layout, and
    // forget the text typed before a conventional layout becomes active.
    s.tap(WORD);
    let status = s.command("STATUS");
    assert!(status.contains("layout=None") && status.contains("blocked=true"));
    s.desktop.composing.store(false, SeqCst);
    s.tap(&[0x38, 0x38]);
    assert!(s.edits().is_empty());
    s.tap(WORD);
    for (shift, expected) in [(0x38, "привет"), (0x38, "ghbdtn"), (0x3c, "привет")] {
        s.tap(&[0x39, shift, shift]);
        assert_eq!(s.edits(), [Backspace(6), Text(expected.into())]);
    }

    assert_eq!(s.command("HOTKEY F12"), "OK hotkey=F12");
    assert_eq!(s.command("PAUSE"), "OK paused");
    assert_eq!(s.shortcuts(), Shortcuts::default());
    s.tap(WORD);
    s.tap(&[F12]);
    assert_eq!(s.command("RESUME"), "OK resumed");
    assert_eq!(s.shortcuts().word, Some(88));
    s.tap(&[F12]);
    assert!(s.edits().is_empty());

    // Neither a pending word nor keys typed inside the protected field may
    // survive a focus transition.
    s.tap(WORD);
    s.desktop.restricted.store(true, SeqCst);
    s.tap(&[F12]);
    s.tap(WORD);
    s.tap(&[F12]);
    s.desktop.restricted.store(false, SeqCst);
    s.tap(&[F12]);
    assert!(s.edits().is_empty());
    s.tap(WORD);
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(6), Text("ghbdtn".into())]);
    assert_eq!(
        *s.desktop.controller.switch_log.lock().unwrap(),
        [1, 0, 1, 0].map(LayoutId)
    );
    // macOS exposes Pause as F15. It can continue a correction made by
    // the automatic mode without consuming the trailing space.
    let pause = Hotkey::Pause.name();
    assert_eq!(
        s.command(&format!("HOTKEY {pause}")),
        format!("OK hotkey={pause}")
    );
    s.tap(WORD);
    s.tap(&[0x31]);
    s.wait_for_edit();
    assert_eq!(s.edits(), [Backspace(7), Text("привет ".into())]);
    s.tap(&[F15]);
    assert_eq!(s.edits(), [Backspace(7), Text("ghbdtn ".into())]);
    s.tap(&[F15]);
    assert_eq!(s.edits(), [Backspace(7), Text("привет ".into())]);
    // Replace a highlighted English word while the Russian source is
    // already active. The original input history must never be erased.
    s.select(Some("Ghbdtn"));
    assert!(s.edits().is_empty());
    s.tap(&[F15]);
    assert_eq!(s.edits(), [Text("Привет".into())]);
    s.select(None);
    s.tap(&[F15]);
    assert_eq!(s.edits(), [Backspace(6), Text("Ghbdtn".into())]);
    s.stop();
}

#[test]
fn all_six_direct_switches_decode_the_first_quartz_key_in_the_target_layout() {
    let mut s = Session::start(three_layouts(), false);
    assert_eq!(
        s.command("LAYOUTS"),
        "OK 0=com.apple.keylayout.ABC,2=com.apple.keylayout.German,5=com.apple.keylayout.Russian"
    );
    assert!(s.command("SWITCH 1").starts_with("ERR "));
    assert_eq!(s.command("HOTKEY F12"), "OK hotkey=F12");
    // Test the first physical Y or Z, convert it once and undo. The text
    // restored by undo must match the layout selected by the direct switch.
    for (id, key, typed, converted) in [
        (2, Y, "z", "н"),
        (5, Z, "я", "z"),
        (0, Y, "y", "z"),
        (5, Y, "н", "y"),
        (2, Z, "y", "я"),
        (0, Z, "z", "y"),
    ] {
        assert_eq!(s.command(&format!("SWITCH {id}")), "OK switched");
        assert_eq!(s.desktop.current().unwrap(), LayoutId(id));
        s.tap(&[key, F12]);
        assert_eq!(s.edits(), [Backspace(1), Text(converted.into())]);
        assert_eq!(s.command("UNDO"), "OK undone");
        assert_eq!(s.edits(), [Backspace(1), Text(typed.into())]);
        assert_eq!(s.desktop.current().unwrap(), LayoutId(id));
    }
    s.stop();
}

#[test]
fn rapid_quartz_shortcuts_undo_to_the_intermediate_layout() {
    for (binding, gestures) in [
        ("DoubleShift", &[0x38, 0x38, 0x38, 0x38][..]),
        ("F12", &[F12, F12][..]),
        ("Pause", &[F15, F15][..]),
    ] {
        let mut s = Session::start(three_layouts(), false);
        assert!(s.command(&format!("HOTKEY {binding}")).starts_with("OK "));
        s.shifted(&[Y]);
        s.tap(gestures);
        assert_eq!(s.edits(), [Backspace(1), Text("Н".into())]);
        assert_eq!(s.desktop.current().unwrap(), LayoutId(5));
        assert_eq!(s.command("UNDO"), "OK undone");
        assert_eq!(s.edits(), [Backspace(1), Text("Z".into())]);
        assert_eq!(s.desktop.current().unwrap(), LayoutId(2));
        s.stop();
    }
}

#[test]
fn quartz_undo_restores_the_keyboard_once_without_retyping_or_cycling() {
    let mut s = Session::start(three_layouts(), false);
    for (settings, target) in [
        (
            "[[rules.entries]]\npattern = 'ghbdtn'\ntarget = 'com.apple.keylayout.German'",
            LayoutId(2),
        ),
        ("[detection]\nallow_retype = false", LayoutId(5)),
    ] {
        s.reload(settings);
        assert_eq!(s.command("CYCLE OFF"), "OK cycle_word=false");
        s.tap(WORD);
        s.tap(&[0x31]); // Space
        assert_eq!(s.desktop.current().unwrap(), target);
        assert!(s.command("STATUS").contains("can_undo=true"));
        for _ in 0..2 {
            s.shifted(&[F12]);
            assert_eq!(s.desktop.current().unwrap(), LayoutId(0));
            assert!(s.command("STATUS").contains("can_undo=false"));
            assert!(s.edits().is_empty());
        }
    }
    assert_eq!(
        *s.desktop.controller.switch_log.lock().unwrap(),
        [2, 0, 5, 0].map(LayoutId)
    );
    s.stop();
}

#[test]
fn manual_dictionary_choice_cycle_and_selection_share_three_quartz_layouts() {
    let mut s = Session::start(three_layouts(), false);
    assert_eq!(s.command("HOTKEY F12"), "OK hotkey=F12");
    assert_eq!(s.command("CYCLE OFF"), "OK cycle_word=false");
    s.tap(WORD);
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(6), Text("привет".into())]);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(5));
    assert_eq!(s.command("CYCLE ON"), "OK cycle_word=true");
    assert_eq!(s.command("SWITCH 0"), "OK switched");
    s.shifted(&[Y]);
    for (id, text) in [(2, "Z"), (5, "Н"), (0, "Y")] {
        s.tap(&[F12]);
        assert_eq!(s.edits(), [Backspace(1), Text(text.into())]);
        assert_eq!(s.desktop.current().unwrap(), LayoutId(id));
    }

    // ABC and German render these keys identically. Collapse the selection
    // exactly once, then use its original positions for the next step.
    s.select(Some("Ghbdtn"));
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Text("Ghbdtn".into())]);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(2));
    s.select(None);
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(6), Text("Привет".into())]);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(5));
    assert_eq!(s.command("UNDO"), "OK undone");
    assert_eq!(s.edits(), [Backspace(6), Text("Ghbdtn".into())]);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(2));
    s.stop();
}

#[test]
fn changed_sources_veto_edits_without_enumerating_on_typing_or_status() {
    let mut s = Session::start(three_layouts(), false);
    let initial = s.desktop.checks.load(SeqCst);
    s.tap(WORD);
    assert_eq!(s.desktop.checks.load(SeqCst), initial);
    s.desktop.stale.store(true, SeqCst);
    s.tap(&[0x38, 0x38]);
    assert!(s.desktop.checks.load(SeqCst) > initial);
    let stale = s.command("STATUS");
    assert!(stale.contains("hint=layouts-changed"));
    assert!(stale.contains("shortcuts=false"));
    assert!(s.command("LAYOUTS").contains("restart required"));
    assert!(s.command("SWITCH 5").contains("restart required"));
    assert!(s.desktop.controller.switch_log.lock().unwrap().is_empty());
    s.desktop.stale.store(false, SeqCst);
    assert!(s.command("STATUS").contains("hint=none"));
    assert_eq!(s.command("WORD"), "OK nothing to convert");
    assert_eq!(s.command("UNDO"), "OK nothing to undo");
    assert!(s.edits().is_empty());

    // The target may be confirmed just as another layout is removed.
    // Do not start a rewrite or record an undo under the outdated map.
    s.desktop.change_on_switch.store(true, SeqCst);
    s.tap(&[Y, 0x38, 0x38]);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(2));
    assert!(s.desktop.stale.load(SeqCst));
    assert!(s.edits().is_empty());
    s.desktop.stale.store(false, SeqCst);
    assert_eq!(s.command("UNDO"), "OK nothing to undo");
    s.stop();
}

#[test]
fn current_source_uses_the_full_identifier_when_two_variants_share_a_code() {
    let international = layout(3, "USInternational-PC", "en", "ghbdtnyz");
    assert_eq!(international.code, abc().code);
    let mut s = Session::start(vec![abc(), international, russian(4)], false);
    assert_eq!(s.command("HOTKEY F12"), "OK hotkey=F12");
    // Select the second US variant outside the service. Using just "us"
    // here would send the word to the other Latin layout instead of Russian.
    *s.desktop.controller.current.lock().unwrap() = LayoutId(3);
    s.tap(WORD);
    s.tap(&[F12]);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(4));
    assert_eq!(s.edits(), [Backspace(6), Text("привет".into())]);
    assert_eq!(s.command("UNDO"), "OK undone");
    assert_eq!(s.desktop.current().unwrap(), LayoutId(3));
    assert_eq!(s.edits(), [Backspace(6), Text("ghbdtn".into())]);
    s.stop();
}

#[test]
fn external_tis_switch_keeps_the_typed_word_but_undo_restores_the_new_keyboard() {
    let mut s = Session::start(three_layouts(), false);
    s.reload(
        r#"
        [layouts]
        manual = ["com.apple.keylayout.ABC", "com.apple.keylayout.Russian"]
    "#,
    );
    assert_eq!(s.command("AUTO OFF"), "OK auto=false");
    s.shifted(&[Y]);
    s.tap(&[0x31, 0x31]);
    // Select German in macOS, where the same physical key would produce Z.
    // The word belongs to ABC even though the new keyboard is outside the pair.
    *s.desktop.controller.current.lock().unwrap() = LayoutId(2);
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(3), Text("Н  ".into())]);
    s.shifted(&[F12]);
    assert_eq!(s.edits(), [Backspace(3), Text("Y  ".into())]);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(2));
    assert_eq!(
        *s.desktop.controller.switch_log.lock().unwrap(),
        [5, 0, 2].map(LayoutId)
    );
    s.stop();
}

#[test]
fn reloaded_manual_and_automatic_pairs_use_the_full_apple_source_ids() {
    let mut layouts = three_layouts();
    layouts.insert(2, layout(3, "USInternational-PC", "en", "ghbdtnyz"));
    let mut s = Session::start(layouts, false);
    s.reload(
        r#"
        [layouts]
        manual = ["com.apple.keylayout.ABC", "com.apple.keylayout.Russian"]
        pairs = [["=com.apple.keylayout.USInternational-PC", "=com.apple.keylayout.Russian"]]
    "#,
    );

    // Both Latin variants have the code "us". Only International may
    // auto-correct, while the word shortcut goes directly from ABC to Russian.
    s.unchanged_word();
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(7), Text("привет ".into())]);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(5));
    assert_eq!(s.command("SWITCH 0"), "OK switched");
    s.select(Some("Ghbdtn"));
    s.tap(&[F12]);
    s.select(None);
    assert_eq!(s.edits(), [Text("Привет".into())]);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(5));
    assert_eq!(s.command("SWITCH 3"), "OK switched");
    s.undo_automatic_word();
    assert_eq!(s.desktop.current().unwrap(), LayoutId(3));
    s.stop();
}

#[test]
fn reloading_a_prefix_exception_controls_an_explicit_apple_target() {
    let mut s = Session::start(
        vec![
            abc(),
            layout(3, "USInternational-PC", "en", "ghbdtnyz"),
            russian(5),
        ],
        false,
    );
    let target = r#"
        [[rules.entries]]
        pattern = "привет"
        target = "com.apple.keylayout.USInternational-PC"
    "#;
    s.reload(&format!(
        "{target}\n[[rules.entries]]\npattern = 'при'\nprefix = true"
    ));
    assert_eq!(s.command("SWITCH 5"), "OK switched");
    s.unchanged_word();
    s.reload(target);
    s.tap(WORD);
    s.tap(&[0x31]);
    s.wait_for_edit();
    assert_eq!(s.edits(), [Backspace(7), Text("ghbdtn ".into())]);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(3));
    s.stop();
}

#[test]
fn only_opted_in_automatic_undos_offer_a_private_exception_and_dismissal_saves_nothing() {
    let mut s = Session::start(vec![abc(), russian(1)], false);
    s.reload("");
    s.undo_automatic_word();
    s.undo_automatic_word();
    assert_eq!(s.offer(), 0);

    s.reload("suggest_exceptions = true");
    let before = std::fs::read(s.config_path()).unwrap();
    s.undo_automatic_word();
    s.tap(WORD);
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(6), Text("привет".into())]);
    assert_eq!(s.command("UNDO"), "OK undone");
    assert_eq!(s.edits(), [Backspace(6), Text("ghbdtn".into())]);
    assert_eq!(s.offer(), 0);
    s.undo_automatic_word();
    let id = s.offer();
    assert_ne!(id, 0);
    assert_eq!(s.command(&format!("REVIEW {id}")), "OK ghbdtn");
    assert_eq!(s.offer(), id);
    assert_eq!(s.command(&format!("DISMISS {id}")), "OK dismissed");
    assert!(s.command(&format!("ACCEPT {id}")).starts_with("ERR "));
    assert!(s.edits().is_empty());
    s.undo_automatic_word();
    assert_eq!(s.offer(), 0);
    s = s.restart();
    assert_eq!(s.offer(), 0);
    assert_eq!(std::fs::read(s.config_path()).unwrap(), before);
    s.stop();
}

#[test]
fn pause_expires_an_offer_and_accepting_the_next_one_saves_one_removable_rule() {
    let mut s = Session::start(vec![abc(), russian(1)], false);
    s.reload("suggest_exceptions = true");
    s.undo_automatic_word();
    s.undo_automatic_word();
    let expired = s.offer();
    assert_ne!(expired, 0);
    assert_eq!(s.command("PAUSE"), "OK paused");
    assert_eq!(s.offer(), 0);
    assert_eq!(s.command("RESUME"), "OK resumed");
    s.undo_automatic_word();
    assert_eq!(s.offer(), 0);
    s.undo_automatic_word();
    let id = s.offer();
    assert_ne!(id, 0);
    assert_ne!(id, expired);
    assert!(s.command(&format!("ACCEPT {expired}")).starts_with("ERR "));
    assert_eq!(s.command(&format!("ACCEPT {id}")), "OK accepted");
    assert_eq!(s.offer(), 0);
    assert!(s.command(&format!("ACCEPT {id}")).starts_with("ERR "));
    let saved = kbd53_config::load(Some(&s.config_path())).unwrap();
    assert_eq!(saved.rules.entries, [Rule::keep("ghbdtn".into())]);
    assert!(saved.rules.suggest_exceptions);
    s = s.restart();
    assert!(s.command(&format!("REVIEW {id}")).starts_with("ERR "));
    s.unchanged_word();
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(7), Text("привет ".into())]);
    assert_eq!(s.command("SWITCH 0"), "OK switched");
    s.reload("suggest_exceptions = true");
    s.undo_automatic_word();
    assert_eq!(s.offer(), 0);
    s.undo_automatic_word();
    let next = s.offer();
    assert_ne!(next, 0);
    assert_ne!(next, id);
    assert!(s.command(&format!("ACCEPT {id}")).starts_with("ERR "));
    assert_eq!(s.offer(), next);
    s.stop();
}

#[test]
fn russian_case_uses_the_active_tis_map_and_undo_restores_mixed_case() {
    let ru = test_layout(
        5,
        "com.apple.keylayout.Russian",
        "ru",
        WORD.iter().copied().chain([0x2a]).zip("приветё".chars()),
    );
    let mut s = Session::start(vec![abc(), ru], false);
    assert_eq!(s.command("CASEKEY F12"), "OK case_key=F12");

    s.select(Some("Привет ё"));
    s.tap(&[F12]);
    assert!(s.command("STATUS").contains("hint=case-layout"));
    assert!(s.edits().is_empty());

    // Choosing an appropriate keyboard must not reactivate the previous range.
    s.select(None);
    *s.desktop.controller.current.lock().unwrap() = LayoutId(5);
    s.tap(&[F12]);
    assert!(s.edits().is_empty());
    s.select(Some("Привет ё"));
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Text("ПРИВЕТ Ё".into())]);
    s.select(None);
    s.tap(&[0x3c, 0x3c]);
    assert_eq!(s.edits(), [Backspace(8), Text("Привет ё".into())]);
    assert_eq!(s.desktop.current().unwrap(), LayoutId(5));
    assert!(s.desktop.controller.switch_log.lock().unwrap().is_empty());
    s.stop();
}

#[test]
fn case_shortcut_needs_a_fresh_selection_and_word_undo_keeps_the_apple_source() {
    let mut s = Session::start(three_layouts(), false);
    let pause = Hotkey::Pause.name();
    assert_eq!(s.command("HOTKEY F12"), "OK hotkey=F12");
    assert!(s.command(&format!("CASEKEY {pause}")).starts_with("OK "));
    assert!(s.command("STATUS").contains(&format!("case_key={pause}")));

    s.tap(WORD);
    s.tap(&[F15]);
    assert!(s.edits().is_empty());
    s.select(Some("Ghbdtn"));
    s.shifted(&[F15]);
    assert!(s.edits().is_empty());
    s.shifted(&[0x7b; 6]);
    s.tap(&[F15]);
    assert_eq!(s.edits(), [Text("GHBDTN".into())]);
    s.select(None);
    assert_eq!(s.command("CASE"), "OK nothing selected");
    s.shifted(&[F12]);
    assert_eq!(s.edits(), [Backspace(6), Text("Ghbdtn".into())]);
    s.tap(&[F15]);
    assert!(s.edits().is_empty());
    assert!(s.desktop.controller.switch_log.lock().unwrap().is_empty());
    assert_eq!(s.desktop.current().unwrap(), LayoutId(0));
    s.stop();
}

#[test]
fn right_option_changes_only_selected_text_and_right_shift_undoes_it() {
    let mut s = Session::option_case();
    assert_eq!(s.shortcuts(), Shortcuts::default());
    let status = s.command("STATUS");
    assert!(status.contains("case_key=DoubleRightOption"), "{status}");
    assert!(status.contains("case_available=true"), "{status}");

    s.tap(WORD);
    s.tap(&[RIGHT_OPTION; 2]);
    assert!(s.edits().is_empty());
    s.select(Some("Ghbdtn"));
    s.tap(&[RIGHT_OPTION; 2]);
    assert_eq!(s.edits(), [Text("GHBDTN".into())]);
    s.select(None);
    s.tap(&[0x3c; 2]);
    assert_eq!(s.edits(), [Backspace(6), Text("Ghbdtn".into())]);
    assert!(s.desktop.controller.switch_log.lock().unwrap().is_empty());

    assert_eq!(s.command("CASEKEY OFF"), "OK case_key=off");
    s.select(Some("Ghbdtn"));
    s.tap(&[RIGHT_OPTION; 2]);
    assert!(s.edits().is_empty());
    s.stop();
}

#[test]
fn option_chords_and_focus_changes_interrupt_the_case_gesture() {
    let mut s = Session::option_case();
    s.select(Some("Ghbdtn"));
    s.tap(&[LEFT_OPTION; 2]);
    assert!(s.edits().is_empty());

    // Shift alone preserves the highlight but interrupts the Option pair.
    s.select(Some("Ghbdtn"));
    s.tap(&[RIGHT_OPTION, 0x38, RIGHT_OPTION]);
    assert!(s.edits().is_empty());

    // Both sides overlap. Releasing left leaves right down.
    s.select(Some("Ghbdtn"));
    for (mac, flags) in [
        (RIGHT_OPTION, 0x80040),
        (LEFT_OPTION, 0x80060),
        (LEFT_OPTION, 0x80040),
        (RIGHT_OPTION, 0),
    ] {
        s.send(mac, None, flags, false);
    }
    s.tap(&[RIGHT_OPTION]);
    assert!(s.edits().is_empty());

    // Option+G is ordinary application input, never a first tap.
    s.select(Some("Ghbdtn"));
    s.send(RIGHT_OPTION, None, 0x80040, false);
    for phase in [EventKind::Press, EventKind::Release] {
        s.send(WORD[0], Some(phase), 0x80040, false);
    }
    s.send(RIGHT_OPTION, None, 0, false);
    s.tap(&[RIGHT_OPTION]);
    assert!(s.edits().is_empty());

    s.select(Some("Ghbdtn"));
    s.tap(&[RIGHT_OPTION]);
    assert!(s.edits().is_empty());
    s.desktop.foreground.lock().unwrap().focus.token += 1;
    s.tap(&[RIGHT_OPTION]);
    assert!(s.edits().is_empty());
    s.stop();
}

#[test]
fn symbolic_conflicts_release_the_key_and_veto_edits_until_the_binding_recovers() {
    let mut s = Session::start(vec![abc(), russian(1)], false);
    s.desktop.foreground.lock().unwrap().system = SystemShortcuts {
        shift_f12: true,
        shift_f15: true,
        ..Default::default()
    };
    assert_eq!(s.command("HOTKEY F12"), "OK hotkey=F12");
    let pause = Hotkey::Pause.name();
    assert!(s.command(&format!("CASEKEY {pause}")).starts_with("OK "));
    assert_eq!(
        s.shortcuts(),
        Shortcuts {
            word: None,
            case: Some(119)
        }
    );
    assert!(s
        .command("STATUS")
        .contains("word_available=false case_available=true"));
    s.tap(WORD);
    s.tap(&[F12]);
    s.shifted(&[F12]);
    assert!(s.edits().is_empty());
    s.select(Some("Ghbdtn"));
    s.tap(&[F15]);
    assert_eq!(s.edits(), [Text("GHBDTN".into())]);
    s.select(None);

    // The user freed Shift+F12 and assigned bare F15 in System Settings.
    assert_eq!(s.command("PAUSE"), "OK paused");
    s.desktop.foreground.lock().unwrap().system = SystemShortcuts {
        f15: true,
        ..Default::default()
    };
    assert_eq!(s.command("RESUME"), "OK resumed");
    assert_eq!(
        s.shortcuts(),
        Shortcuts {
            word: Some(88),
            case: None
        }
    );
    assert!(s
        .command("STATUS")
        .contains("word_available=true case_available=false"));
    s.shifted(&[0x7b; 6]);
    s.tap(&[F15]); // An attempted selection read would fail the fixture.
    assert!(s.edits().is_empty());
    s.tap(WORD);
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Backspace(6), Text("привет".into())]);
    s.stop();
}

#[test]
fn case_and_word_bindings_reject_conflicts_and_resume_independently() {
    let mut s = Session::start(vec![abc(), russian(1)], false);
    let pause = Hotkey::Pause.name();
    assert_eq!(s.shortcuts(), Shortcuts::default());
    assert!(s.command("STATUS").contains("case_key=off"));
    assert!(s.command("CASEKEY DoubleShift").starts_with("ERR "));
    assert_eq!(s.command("HOTKEY F12"), "OK hotkey=F12");
    assert!(s.command("CASEKEY F12").starts_with("ERR "));
    assert!(s.command(&format!("CASEKEY {pause}")).starts_with("OK "));
    assert!(s.command(&format!("HOTKEY {pause}")).starts_with("ERR "));
    let both = Shortcuts {
        word: Some(88),
        case: Some(119),
    };
    assert_eq!(s.shortcuts(), both);
    assert_eq!(s.command("PAUSE"), "OK paused");
    assert_eq!(s.shortcuts(), Shortcuts::default());
    s.tap(&[F12, F15]);
    assert!(s.edits().is_empty());
    assert_eq!(s.command("RESUME"), "OK resumed");
    assert_eq!(s.shortcuts(), both);

    assert!(s.command("CASEKEY OFF").starts_with("OK "));
    assert_eq!(
        s.shortcuts(),
        Shortcuts {
            word: Some(88),
            case: None
        }
    );
    // Disabling the shortcut leaves the explicit selection command available.
    s.select(Some("Ghbdtn"));
    assert_eq!(s.command("CASE"), "OK changed case");
    assert_eq!(s.edits(), [Text("GHBDTN".into())]);
    s.select(None);
    assert!(s.command("HOTKEY OFF").starts_with("OK "));
    assert!(s.command("CASEKEY F12").starts_with("OK "));
    assert_eq!(
        s.shortcuts(),
        Shortcuts {
            word: None,
            case: Some(88)
        }
    );
    assert!(s.command(&format!("HOTKEY {pause}")).starts_with("OK "));
    assert_eq!(s.command("RELOAD"), "OK reloaded");
    assert_eq!(
        s.shortcuts(),
        Shortcuts {
            word: Some(119),
            case: Some(88)
        }
    );
    s.select(Some("Ghbdtn"));
    s.tap(&[F12]);
    assert_eq!(s.edits(), [Text("GHBDTN".into())]);
    s.select(None);
    s.shifted(&[F15]);
    assert_eq!(s.edits(), [Backspace(6), Text("Ghbdtn".into())]);
    s.stop();
}
