use super::*;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

pub(super) struct Queued {
    client: UnixStream,
    request: IpcRequest,
}

// Use the wire format and the real arrival time. Let the test dispatch
// the request after a focus change or after another input queue advances.
pub(super) fn queue(command: &str) -> Queued {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sock");
    let listener = IpcListener::bind(&path).unwrap();
    let (tx, rx) = bounded(1);
    listener.spawn(tx, |_| true).unwrap();
    let mut client = UnixStream::connect(&path).unwrap();
    writeln!(client, "{command}").unwrap();
    let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    Queued { client, request }
}

impl Queued {
    pub(super) fn run(mut self, h: &mut TestHarness) -> String {
        h.state.handle_ipc(self.request);
        let mut response = String::new();
        self.client.read_to_string(&mut response).unwrap();
        response.trim_end().to_owned()
    }
}

impl TestHarness {
    pub(super) fn command(&mut self, command: &str) -> String {
        queue(command).run(self)
    }
}

#[test]
fn the_case_command_cannot_convert_an_unselected_word() {
    let mut h = typing();
    h.type_keys(&GHBDTN);
    assert_eq!(h.command("CASE"), "OK nothing selected");
    assert!(take_calls(&h).is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
}

#[test]
fn resume_checks_the_current_field_before_reserving_shortcuts() {
    let mut h = typing();
    h.state.window = Box::new(MockActiveAppObserver {
        next: Some(kbd53_platform::AppId("editor".into())),
    });
    h.state.check_foreground();
    assert_eq!(h.command("PAUSE"), "OK paused");
    h.state.cfg.apps.blocklist.push("private".into());
    h.state.window = Box::new(MockActiveAppObserver {
        next: Some(kbd53_platform::AppId("private".into())),
    });
    assert_eq!(h.command("RESUME"), "OK resumed");
    let status = h.command("STATUS");
    assert!(status.contains("paused=false"));
    assert!(status.contains("blocked=true"));
    assert!(status.contains("shortcuts=false"));
    assert!(status.contains("app=Some(\"private\")"));
}

#[test]
fn status_rechecks_a_missing_source_and_recovers_without_reusing_history() {
    struct Changed(Option<LayoutId>);
    impl LayoutController for Changed {
        fn list(&self) -> Result<Vec<Layout>, PlatformError> {
            unreachable!()
        }

        fn current(&self) -> Result<LayoutId, PlatformError> {
            self.0
                .ok_or_else(|| PlatformError::Unavailable("source missing".into()))
        }

        fn check_layouts(&self) -> Result<(), PlatformError> {
            Err(PlatformError::LayoutsChanged("external keyboard".into()))
        }

        fn switch_to(
            &mut self,
            _: LayoutId,
            _: u64,
            _: &mut dyn InputInjector,
        ) -> Result<(), PlatformError> {
            unreachable!()
        }
    }

    let mut h = typing();
    h.type_keys(&GHBDTN);
    // A routine status poll should not enumerate every keyboard. A
    // missing active source does require checking the cached snapshot.
    let working = std::mem::replace(&mut h.state.layout_ctl, Box::new(Changed(Some(US))));
    let status = h.command("STATUS");
    assert!(status.contains("layout=Some(\"us\")"));
    assert!(status.contains("can_word=true"));
    assert!(status.contains("shortcuts=true"));
    h.state.layout_ctl = Box::new(Changed(None));
    let status = h.command("STATUS");
    assert!(status.contains("layout=None"));
    assert!(status.contains("hint=layouts-changed"));
    assert!(status.contains("shortcuts=false"));
    h.state.layout_ctl = working;
    let status = h.command("STATUS");
    assert!(status.contains("shortcuts=true"));
    assert!(status.contains("can_word=false"));
    assert_eq!(h.command("WORD"), "OK nothing to convert");
    assert!(take_calls(&h).is_empty());
}

#[test]
fn rejected_settings_keep_the_live_shortcuts_and_word_intact() {
    // A file in place of the parent directory fails deterministically even
    // under an elevated test runner.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, "keep me").unwrap();
    let mut h = typing();
    h.state.config_path = Some(file.join("config.toml"));
    let initial = h.state.cfg.general.clone();
    let keys = h.state.shortcut_keys();
    h.type_keys(&GHBDTN);
    for command in [
        "AUTO OFF",
        "SHORT-WORDS ON",
        "CYCLE ON",
        "HOTKEY F12",
        "CASEKEY F12",
        "LANGUAGE DE",
    ] {
        let reply = h.command(command);
        assert!(reply.starts_with("ERR "), "{command}: {reply}");
        assert_eq!(h.state.cfg.general, initial, "{command}");
        assert_eq!(h.state.shortcut_keys(), keys, "{command}");
    }
    assert_eq!(std::fs::read_to_string(file).unwrap(), "keep me");
    assert_eq!(h.command("WORD"), "OK converted word");
    assert_eq!(take_calls(&h), [Backspace(6), Text("привет".into())]);
}

#[test]
fn changing_shortcuts_checks_the_live_pair_before_updating_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut h = typing();
    h.state.config_path = Some(path.clone());
    assert_eq!(h.command("CASEKEY F12"), "OK case_key=F12");
    let valid = std::fs::read(&path).unwrap();
    assert!(h.command("HOTKEY F12").starts_with("ERR "));
    assert_eq!(std::fs::read(&path).unwrap(), valid);
    assert_eq!(
        h.state.shortcut_keys(),
        Shortcuts {
            word: Some(PAUSE),
            case: Some(F12)
        }
    );
    assert_eq!(h.command("CASEKEY OFF"), "OK case_key=off");
    assert_eq!(h.command("HOTKEY F12"), "OK hotkey=F12");
    assert_eq!(
        kbd53_config::load(Some(&path)).unwrap().general,
        h.state.cfg.general
    );
}

#[test]
fn cycling_changes_immediately_and_only_a_mode_change_resets_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = typing_with_german();
    let path = dir.path().join("config.toml");
    h.state.config_path = Some(path.clone());
    kbd53_config::set_cycle_word(Some(&path), true).unwrap();
    for (command, enabled) in [("CYCLE OFF", false), ("CYCLE ON", true)] {
        h.type_keys(&GHBDTN);
        let reply = format!("OK cycle_word={enabled}");
        assert_eq!(h.command(command), reply);
        assert!(h
            .command("STATUS")
            .contains(&format!(" cycle_word={enabled} ")));
        assert_eq!(
            kbd53_config::load(Some(&path)).unwrap().general.cycle_word,
            enabled
        );
        assert_eq!(h.command("WORD"), "OK nothing to convert");
        assert!(take_calls(&h).is_empty());

        h.type_keys(&GHBDTN);
        assert_eq!(h.command(command), reply);
        // The intermediate German keyboard has the same spelling. Its
        // place in the cycle still matters when the user asks for it.
        if enabled {
            assert_eq!(h.command("WORD"), "OK already correct");
            assert_eq!(h.state.current_layout, LayoutId(8));
            assert!(take_calls(&h).is_empty());
        }
        assert_eq!(h.command("WORD"), "OK converted word");
        assert_eq!(h.state.current_layout, RU);
        assert_eq!(take_calls(&h), [Backspace(6), Text("привет".into())]);
        *h.active.lock().unwrap() = US;
    }
}

#[test]
fn status_counts_completed_words_independently_of_auto_and_repeated_polls() {
    let mut h = typing();
    h.state.cfg.general.auto = false;
    for i in 0..=2 {
        h.type_keys(&GHBDTN);
        for _ in 0..2 {
            let status = h.command("STATUS");
            assert!(status.contains(&format!(" words={i} ")), "{status}");
        }
        h.type_keys(&[57]);
    }
    assert!(h.command("STATUS").contains(" words=3 "));
    assert!(take_calls(&h).is_empty());
}
