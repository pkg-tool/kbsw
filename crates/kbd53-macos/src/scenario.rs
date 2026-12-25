//! A complete key gesture reaches the real service, with no tap or system input.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use kbd53_app::{ipc, run, Dependencies};
use kbd53_config::{Config, Hotkey};
use kbd53_core::{EventKind, Layout, LayoutId, LayoutMap, RawKeyEvent};
use kbd53_platform::mock::{InjectorCall::*, MockInjector, MockLayoutController};
use kbd53_platform::window::{Focus, Selection, SelectionGesture};
use kbd53_platform::{
    ActiveAppObserver, InputInjector, InputSource, LayoutController, PlatformError,
};

use crate::keys::Keyboard;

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

#[derive(Clone, Default)]
struct Desktop {
    restricted: Arc<AtomicBool>,
    shortcut: Arc<AtomicU32>,
    composing: Arc<AtomicBool>,
    selected: Arc<AtomicBool>,
}

impl ActiveAppObserver for Desktop {
    fn focus(&mut self) -> Result<Focus, PlatformError> {
        Ok(Focus {
            restricted: self.restricted.load(SeqCst) || self.composing.load(SeqCst),
            ..Focus::default()
        })
    }

    fn controls_changed(&mut self, key: Option<u32>) {
        self.shortcut.store(key.unwrap_or(0), SeqCst);
    }

    fn selection(
        &mut self,
        _: &Focus,
        _: SelectionGesture,
    ) -> Result<Option<Selection>, PlatformError> {
        assert!(self.selected.load(SeqCst) && !self.restricted.load(SeqCst));
        Ok(Some(Selection {
            text: "Ghbdtn".into(),
            token: 7,
        }))
    }
}

struct Sources {
    controller: MockLayoutController,
    composing: Arc<AtomicBool>,
}

impl LayoutController for Sources {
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
        self.controller.switch_to(id, window, input)
    }
}

fn layout(id: LayoutId, code: &str, language: &str, letters: &str) -> Layout {
    let mut map = LayoutMap::new();
    for (key, ch) in [34, 35, 48, 32, 20, 49].into_iter().zip(letters.chars()) {
        map.insert(key, ch, ch.to_uppercase().next().unwrap());
    }
    map.insert(57, ' ', ' ');
    Layout {
        id,
        code: code.into(),
        language: language.into(),
        display_name: code.into(),
        map,
    }
}

#[test]
fn quartz_gestures_cycle_undo_and_respect_pause_and_secure_focus() {
    const WORD: &[u16] = &[0x05, 0x04, 0x0b, 0x02, 0x11, 0x2d]; // G H B D T N
    const F12: u16 = 0x6f;
    const F15: u16 = 0x71;
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("test.sock");
    let mut cfg = Config::default();
    cfg.general.hotkey = Hotkey::DoubleShift;
    cfg.general.cycle_word = true;
    cfg.rules.dictionaries = vec!["ru".into()];
    let en = layout(LayoutId(0), "us", "en", "ghbdtn");
    let ru = layout(LayoutId(1), "ru", "ru", "привет");
    let controller = MockLayoutController::new(vec![en, ru], LayoutId(0));
    let injector = MockInjector::new();
    let desktop = Desktop::default();
    desktop.composing.store(true, SeqCst);
    let (tx, rx) = mpsc::channel();
    let deps = Dependencies {
        input: Box::new(Input(rx)),
        injector: Box::new(injector.clone()),
        layout: Box::new(Sources {
            controller: controller.clone(),
            composing: desktop.composing.clone(),
        }),
        window: Box::new(desktop.clone()),
        config_path: Some(dir.path().join("config.toml")),
        socket_path: socket.clone(),
        version: "test",
        layout_toggle_keys: vec![],
    };
    let worker = thread::spawn(move || run(deps, cfg).expect("mock service failed"));
    let mut keyboard = Keyboard::default();
    let mut count = 0;
    let mut tap = |keys: &[u16]| {
        let shortcut = desktop.shortcut.load(SeqCst);
        for &mac in keys {
            let modifier = match mac {
                0x38 => 0x20002,
                0x3c => 0x20004,
                0x39 => 0x10000, // One lock-on / lock-off pair, both flagsChanged.
                _ => 0,
            };
            for kind in [EventKind::Press, EventKind::Release] {
                let phase = (modifier == 0).then_some(kind);
                let flags = if mac == 0x7b {
                    0x20002 // Left arrow with Shift held
                } else if kind == EventKind::Press {
                    modifier
                } else {
                    0
                };
                let (event, reserved) = keyboard.key(mac, phase, flags, shortcut, Instant::now());
                assert_eq!(reserved, matches!((mac, shortcut), (F12, 88) | (F15, 119)));
                tx.send(event).unwrap();
                count += 1;
            }
        }
        // STATUS runs on the same thread as the edits. Wait for the release.
        let expected = format!("events={count}");
        let deadline = Instant::now() + Duration::from_secs(2);
        while !ipc::send(&socket, "STATUS")
            .is_ok_and(|s| s.split_whitespace().any(|f| f == expected))
        {
            assert!(!worker.is_finished(), "service exited before {expected}");
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {expected}"
            );
            thread::sleep(Duration::from_millis(2));
        }
    };
    let edits = || std::mem::take(&mut *injector.log.lock().unwrap());
    // Login while an IME is selected. Stay running, report no layout, and
    // forget the text typed before a conventional layout becomes active.
    tap(WORD);
    let status = ipc::send(&socket, "STATUS").unwrap();
    assert!(status.contains("layout=None") && status.contains("blocked=true"));
    desktop.composing.store(false, SeqCst);
    tap(&[0x38, 0x38]);
    assert!(edits().is_empty());
    tap(WORD);
    for (shift, expected) in [(0x38, "привет"), (0x38, "ghbdtn"), (0x3c, "привет")] {
        tap(&[0x39, shift, shift]);
        assert_eq!(edits(), [Backspace(6), Text(expected.into())]);
    }

    assert_eq!(ipc::send(&socket, "HOTKEY F12").unwrap(), "OK hotkey=F12");
    assert_eq!(ipc::send(&socket, "PAUSE").unwrap(), "OK paused");
    assert_eq!(desktop.shortcut.load(SeqCst), 0);
    tap(WORD);
    tap(&[F12]);
    assert_eq!(ipc::send(&socket, "RESUME").unwrap(), "OK resumed");
    assert_eq!(desktop.shortcut.load(SeqCst), 88);
    tap(&[F12]);
    assert!(edits().is_empty());

    // Neither a pending word nor keys typed inside the protected field may
    // survive a focus transition.
    tap(WORD);
    desktop.restricted.store(true, SeqCst);
    tap(&[F12]);
    tap(WORD);
    tap(&[F12]);
    desktop.restricted.store(false, SeqCst);
    tap(&[F12]);
    assert!(edits().is_empty());
    tap(WORD);
    tap(&[F12]);
    assert_eq!(edits(), [Backspace(6), Text("ghbdtn".into())]);
    assert_eq!(
        *controller.switch_log.lock().unwrap(),
        [1, 0, 1, 0].map(LayoutId)
    );
    // macOS exposes Pause as F15. It can continue a correction made by
    // the automatic mode without consuming the trailing space.
    let pause = Hotkey::Pause.name();
    assert_eq!(
        ipc::send(&socket, &format!("HOTKEY {pause}")).unwrap(),
        format!("OK hotkey={pause}")
    );
    tap(WORD);
    tap(&[0x31]);
    let deadline = Instant::now() + Duration::from_secs(2);
    while injector.log.lock().unwrap().len() < 2 {
        assert!(Instant::now() < deadline, "automatic edit missing");
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(edits(), [Backspace(7), Text("привет ".into())]);
    tap(&[F15]);
    assert_eq!(edits(), [Backspace(7), Text("ghbdtn ".into())]);
    tap(&[F15]);
    assert_eq!(edits(), [Backspace(7), Text("привет ".into())]);
    // Replace a highlighted English word while the Russian source is
    // already active. The original input history must never be erased.
    desktop.selected.store(true, SeqCst);
    tap(&[0x7b; 6]);
    assert!(edits().is_empty());
    tap(&[F15]);
    assert_eq!(edits(), [Text("Привет".into())]);
    desktop.selected.store(false, SeqCst);
    tap(&[F15]);
    assert_eq!(edits(), [Backspace(6), Text("Ghbdtn".into())]);
    assert_eq!(ipc::send(&socket, "QUIT").unwrap(), "OK bye");
    worker.join().unwrap();
    assert_eq!(desktop.shortcut.load(SeqCst), 0);
    assert!(!socket.exists());
}
