use super::*;
use kbd53_platform::{layout::LayoutMemory, AppId};

fn app(id: &str, token: u64) -> Focus {
    Focus {
        app: Some(AppId(id.into())),
        token,
        restricted: false,
    }
}

#[derive(Clone)]
struct Desktop {
    keyboard: MockLayoutController,
    focus: Focus,
    recheck: Option<Focus>,
    support: LayoutMemory,
    stale: bool,
    disconnected: bool,
    no_ids: bool,
    reply_without_switch: Option<bool>,
    attempts: Arc<Mutex<Vec<(u64, String, String)>>>,
    controls: Arc<Mutex<Vec<Shortcuts>>>,
}

impl ActiveAppObserver for Desktop {
    fn identifies_apps(&self) -> bool {
        !self.no_ids
    }

    fn controls_changed(&mut self, keys: Shortcuts) {
        self.controls.lock().unwrap().push(keys);
    }

    fn focus(&mut self) -> Result<Focus, PlatformError> {
        Ok(self.focus.clone())
    }

    fn context(&mut self) -> Result<(Focus, Option<String>), PlatformError> {
        let source = match self.keyboard.current()? {
            US => Some("us".into()),
            RU => Some("ru+mac".into()),
            _ => Some("unknown".into()),
        };
        Ok((
            self.recheck.clone().unwrap_or_else(|| self.focus.clone()),
            source,
        ))
    }
}

impl LayoutController for Desktop {
    fn list(&self) -> Result<Vec<Layout>, PlatformError> {
        self.keyboard.list()
    }

    fn current(&self) -> Result<LayoutId, PlatformError> {
        self.keyboard.current()
    }

    fn check_layouts(&self) -> Result<(), PlatformError> {
        if self.disconnected {
            return Err(PlatformError::Unavailable("display".into()));
        }
        if self.stale {
            return Err(PlatformError::LayoutsChanged("sources changed".into()));
        }
        Ok(())
    }

    fn layout_memory(&self) -> LayoutMemory {
        self.support
    }

    fn restore_layout(
        &mut self,
        token: u64,
        expected: &str,
        target: &str,
    ) -> Result<bool, PlatformError> {
        self.attempts
            .lock()
            .unwrap()
            .push((token, expected.into(), target.into()));
        if let Some(reply) = self.reply_without_switch {
            return Ok(reply);
        }
        *self.keyboard.current.lock().unwrap() = match target {
            "us" => US,
            "ru+mac" => RU,
            _ => panic!("unexpected source"),
        };
        Ok(true)
    }

    fn switch_to(
        &mut self,
        id: LayoutId,
        token: u64,
        input: &mut dyn InputInjector,
    ) -> Result<(), PlatformError> {
        self.keyboard.switch_to(id, token, input)
    }
}

impl Desktop {
    fn install(&self, h: &mut TestHarness) {
        h.state.window = Box::new(self.clone());
        h.state.layout_ctl = Box::new(self.clone());
    }

    fn activate(&self, h: &mut TestHarness) {
        self.install(h);
        h.state.on_activation(Instant::now(), h.state.processed);
        h.state.restore_app_layout();
    }
}

fn session() -> (TestHarness, Desktop) {
    let mut h = typing();
    let keyboard = MockLayoutController::new(h.state.layouts.clone(), US);
    h.active = keyboard.current.clone();
    h.switches = keyboard.switch_log.clone();
    let desktop = Desktop {
        keyboard,
        focus: app("A", 1),
        recheck: None,
        support: LayoutMemory::Available,
        stale: false,
        disconnected: false,
        no_ids: false,
        reply_without_switch: None,
        attempts: Default::default(),
        controls: Default::default(),
    };
    h.state.cfg.apps.remember_layout = true;
    h.state.memory = memory::AppLayouts::new(true);
    desktop.activate(&mut h);
    (h, desktop)
}

#[test]
fn an_ambiguous_desktop_source_cannot_authorize_an_edit() {
    let (mut h, _) = session();
    h.type_keys(&GHBDTN);
    let mut duplicate = h.state.layouts[0].clone();
    duplicate.id = LayoutId(17);
    h.state.layouts.push(duplicate);
    assert!(matches!(
        h.state.refresh_context(),
        Err(PlatformError::Unavailable(_))
    ));
    assert!(h.command("WORD").starts_with("ERR "));
    assert!(take_calls(&h).is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
    assert!(!h.state.has_history());
}

#[test]
fn restores_only_the_keyboard_on_a_new_activation_and_learns_completed_edits() {
    let (mut h, mut desktop) = session();
    h.type_keys(&GHBDTN);
    desktop.focus = app("B", 2);
    desktop.activate(&mut h);
    assert!(!h.state.has_history());
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    assert!(h.state.undo.is_some());
    assert_eq!(h.state.current_layout, RU);

    desktop.focus = app("A", 3);
    desktop.activate(&mut h);
    assert_eq!(h.state.manual_actions(), (false, false));
    assert_eq!(h.state.current_layout, US);
    assert_eq!(h.contexts.lock().unwrap().last(), Some(&US));

    // A second signal or another field of A must not undo a manual choice.
    *h.active.lock().unwrap() = RU;
    desktop.activate(&mut h);
    desktop.focus = app("A", 4);
    desktop.activate(&mut h);
    assert_eq!(desktop.current().unwrap(), RU);

    *h.active.lock().unwrap() = US;
    desktop.focus = app("B", 5);
    desktop.activate(&mut h);
    assert_eq!(h.state.current_layout, RU);
    assert_eq!(
        *desktop.attempts.lock().unwrap(),
        [
            (3, "ru+mac".into(), "us".into()),
            (5, "us".into(), "ru+mac".into()),
        ]
    );
    assert_eq!(*h.switches.lock().unwrap(), [RU]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(7), Text("привет ".into())]
    );
}

// B types in Russian. Leave the return notification for the caller.
fn visit_b(h: &mut TestHarness, desktop: &mut Desktop) {
    let original = desktop.focus.clone();
    desktop.focus = app("B", 2);
    desktop.activate(h);
    *h.active.lock().unwrap() = RU;
    h.type_keys(&[35]);
    desktop.focus = Focus {
        token: 3,
        ..original
    };
}

fn returning() -> (TestHarness, Desktop) {
    let (mut h, mut desktop) = session();
    h.type_keys(&[35]);
    visit_b(&mut h, &mut desktop);
    (h, desktop)
}

#[test]
fn a_session_change_cancels_pending_restores_and_forgets_both_apps() {
    let (mut h, mut desktop) = returning();
    desktop.install(&mut h);
    h.state.on_activation(Instant::now(), h.state.processed);
    assert!(h.state.memory.ready().is_some());
    let (wake, transitions) = bounded(1);
    h.state.session_changes = transitions;
    wake.send(()).unwrap();
    h.state.restore_app_layout();
    assert!(desktop.attempts.lock().unwrap().is_empty());
    h.state.session_changes.try_recv().unwrap();
    h.state.reset_session();
    for (name, token, active) in [("B", 4, US), ("A", 5, RU)] {
        *h.active.lock().unwrap() = active;
        desktop.focus = app(name, token);
        desktop.activate(&mut h);
        assert_eq!(desktop.current().unwrap(), active);
    }
    assert!(desktop.attempts.lock().unwrap().is_empty());
}

#[test]
fn returning_to_a_new_field_restores_the_app_layout_without_its_prefix() {
    let (mut h, mut desktop) = session();
    h.key(30, EventKind::Press, ModState::CTRL);
    h.key(30, EventKind::Release, ModState::NONE);
    h.type_keys(&[14, 44, 57]); // Clear the original field and type "z ".
    assert!(matches!(h.state.run_start, RunStart::Cleared));
    visit_b(&mut h, &mut desktop);
    desktop.activate(&mut h);
    assert_eq!(desktop.attempts.lock().unwrap()[0].0, 3);
    assert_eq!(h.state.current_layout, US);
    assert!(matches!(h.state.run_start, RunStart::Unknown));
    assert!(!h.state.has_history());
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(7), Text("привет ".into())]
    );
}

#[test]
fn idle_focus_before_the_signal_does_not_consume_a_reentry() {
    let (mut h, mut desktop) = returning();
    desktop.install(&mut h);
    let start = Instant::now();
    h.state.check_idle_focus();
    assert_eq!(h.state.focus, desktop.focus);
    assert!(h.state.memory.ready().is_none());
    h.state.on_activation(Instant::now(), h.state.processed);
    assert!(h.state.memory.ready().unwrap() >= start + Duration::from_millis(32));
    desktop.focus.token += 1; // The new client publishes its input field.
    desktop.install(&mut h);
    h.state.restore_app_layout();
    assert_eq!(desktop.current().unwrap(), US);
    assert_eq!(desktop.attempts.lock().unwrap()[0].0, desktop.focus.token);
}

#[test]
fn unknown_app_never_schedules_a_restore_and_a_new_notification_can_cancel_it() {
    let (mut h, mut desktop) = returning();
    desktop.focus = app("third", 3);
    desktop.install(&mut h);
    h.state.on_activation(Instant::now(), h.state.processed);
    assert!(h.state.memory.ready().is_none());
    desktop.focus = app("A", 4);
    desktop.install(&mut h);
    h.state.on_activation(Instant::now(), h.state.processed);
    assert!(h.state.memory.ready().is_some());
    desktop.focus = app("third", 5);
    desktop.activate(&mut h);
    assert!(desktop.attempts.lock().unwrap().is_empty());
}

#[track_caller]
fn skipped_after_signal(prepare: impl FnOnce(&mut TestHarness, &mut Desktop)) {
    let (mut h, mut desktop) = returning();
    desktop.install(&mut h);
    h.state.on_activation(Instant::now(), h.state.processed);
    assert!(h.state.memory.ready().is_some());
    prepare(&mut h, &mut desktop);
    desktop.install(&mut h);
    h.state.restore_app_layout();
    assert!(h.state.memory.ready().is_none());
    assert!(desktop.attempts.lock().unwrap().is_empty());
}

#[test]
fn no_delayed_switch_if_focus_or_keyboard_state_changes_after_the_notification() {
    skipped_after_signal(|h, _| h.state.processed += 1);
    skipped_after_signal(|h, _| {
        h.state.pending = Some(Pending::new(Action::Word(1), Instant::now()))
    });
    skipped_after_signal(|h, _| {
        h.state.held.insert(42);
    });
    skipped_after_signal(|h, _| h.state.observe_toggle(Instant::now()));
    skipped_after_signal(|_, d| d.focus = app("third", 4));
    skipped_after_signal(|_, d| d.focus.restricted = true);
}

#[test]
fn entry_into_excluded_app_is_never_scheduled() {
    let (mut h, desktop) = returning();
    h.state.cfg.apps.blocklist.push("A".into());
    desktop.install(&mut h);
    h.state.on_activation(Instant::now(), h.state.processed);
    assert!(h.state.memory.ready().is_none());
}

#[test]
fn typing_during_activation_consumes_the_request_without_a_retry() {
    let (mut h, desktop) = returning();
    desktop.install(&mut h);
    h.state.on_activation(Instant::now(), h.state.processed);
    h.type_keys(&[35]);
    h.state.restore_app_layout();
    desktop.activate(&mut h);
    assert_eq!(desktop.current().unwrap(), RU);
    assert!(desktop.attempts.lock().unwrap().is_empty());
}

#[test]
fn a_new_choice_replaces_the_old_one_and_two_apps_can_share_a_source() {
    let (mut h, mut desktop) = session();
    h.type_keys(&[35]);
    *h.active.lock().unwrap() = RU;
    h.type_keys(&[35]); // A now prefers Russian.
    visit_b(&mut h, &mut desktop);
    for (app_id, token) in [("A", 3), ("B", 4)] {
        *h.active.lock().unwrap() = US;
        desktop.focus = app(app_id, token);
        desktop.activate(&mut h);
        assert_eq!(desktop.current().unwrap(), RU, "{app_id}");
    }
    assert_eq!(h.state.statistics.switches_done, 2);
    assert_eq!(h.state.statistics.corrections, 0);
}

#[test]
fn neither_an_unconfirmed_toggle_nor_an_invalidated_layout_replaces_a_preference() {
    for invalidate in [false, true] {
        let (mut h, mut desktop) = session();
        h.type_keys(&[35]);
        h.state.observe_toggle(Instant::now());
        assert_eq!(h.state.current_layout, RU);
        if invalidate {
            h.state.invalidate_context();
        }
        h.state.remember_source();
        visit_b(&mut h, &mut desktop);
        desktop.activate(&mut h);
        assert_eq!(desktop.current().unwrap(), US);
    }
}

#[test]
fn typing_in_the_settings_window_never_creates_a_preference() {
    let (mut h, mut desktop) = session();
    desktop.focus = app("io.github.kbd53.ui", 1);
    desktop.activate(&mut h);
    h.type_keys(&[35]);
    visit_b(&mut h, &mut desktop);
    desktop.activate(&mut h);
    assert!(desktop.attempts.lock().unwrap().is_empty());
    assert_eq!(desktop.current().unwrap(), RU);
}

#[track_caller]
fn skipped(prepare: impl FnOnce(&mut TestHarness, &mut Desktop)) {
    let (mut h, mut desktop) = returning();
    prepare(&mut h, &mut desktop);
    desktop.activate(&mut h);
    assert!(desktop.attempts.lock().unwrap().is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
    assert!(h.calls.lock().unwrap().is_empty());
}

#[test]
fn failed_restores_only_prompt_for_a_restart_on_confirmed_source_changes() {
    let (mut h, mut desktop) = returning();
    desktop.disconnected = true;
    desktop.activate(&mut h);
    assert!(!h.state.layouts_changed);
    assert!(desktop.attempts.lock().unwrap().is_empty());

    let (mut h, mut desktop) = returning();
    desktop.stale = true;
    desktop.activate(&mut h);
    assert!(h.state.layouts_changed);
    assert!(desktop.attempts.lock().unwrap().is_empty());
    desktop.disconnected = true;
    desktop.install(&mut h);
    assert!(h.state.check_layouts().is_err());
    assert!(h.state.layouts_changed);
    desktop.disconnected = false;
    desktop.stale = false;
    desktop.install(&mut h);
    h.state.check_layouts().unwrap();
    assert!(!h.state.layouts_changed);
    assert!(desktop.attempts.lock().unwrap().is_empty());
}

#[test]
fn private_unidentified_or_changed_contexts_cannot_restore() {
    skipped(|_, d| d.focus.restricted = true);
    skipped(|_, d| d.focus.app = None);
    skipped(|_, d| d.recheck = Some(app("A", 4)));
    skipped(|h, _| h.state.cfg.apps.blocklist.push("A".into()));
    skipped(|h, _| h.state.paused = true);
    skipped(|h, _| h.state.cfg.apps.remember_layout = false);
    skipped(|_, d| d.no_ids = true);
    skipped(|h, _| *h.active.lock().unwrap() = US);
    skipped(|h, _| *h.active.lock().unwrap() = LayoutId(8));
    skipped(|h, _| h.state.layouts[0].display_name = "different".into());
    skipped(|h, _| {
        let mut duplicate = h.state.layouts[0].clone();
        duplicate.id = LayoutId(8);
        h.state.layouts.push(duplicate);
    });
}

#[test]
fn new_input_held_keys_and_late_notifications_cancel_the_activation() {
    skipped(|h, _| h.key(42, EventKind::Press, ModState::SHIFT));
    skipped(|h, _| h.state.latest.store(1, Ordering::Release));
    skipped(|h, _| h.state.pending = Some(Pending::new(Action::Word(1), Instant::now())));
    skipped(|h, _| h.state.observe_toggle(Instant::now()));
    skipped(|h, d| {
        d.install(h);
        h.type_keys(&[35]); // Input in A arrived before the focus notification.
    });
    for (age, serial) in [(Duration::from_secs(1), 0), (Duration::ZERO, 1)] {
        let (mut h, desktop) = returning();
        desktop.install(&mut h);
        h.state.latest.store(serial, Ordering::Release);
        h.state.on_activation(Instant::now() - age, serial);
        if serial != h.state.processed {
            assert!(h.state.memory.ready().is_none());
        }
        desktop.activate(&mut h);
        assert!(desktop.attempts.lock().unwrap().is_empty());
    }
}

#[test]
fn rejected_or_unconfirmed_requests_never_retry_or_use_synthetic_keys() {
    for reply in [false, true] {
        let (mut h, mut desktop) = returning();
        desktop.reply_without_switch = Some(reply);
        desktop.activate(&mut h);
        desktop.reply_without_switch = None;
        desktop.activate(&mut h);
        h.state.check_idle_focus();
        assert_eq!(desktop.attempts.lock().unwrap().len(), 1);
        assert_eq!(h.state.statistics.switches_done, 0);
        assert_eq!(h.state.current_layout, RU);
        assert!(h.switches.lock().unwrap().is_empty());
        assert!(h.calls.lock().unwrap().is_empty());
    }
}

#[test]
fn system_preferences_and_loss_of_support_forget_previously_saved_apps() {
    let (mut h, _) = session();
    assert_eq!(h.state.memory.status(true), "on");
    assert_eq!(h.state.memory.status(false), "off");
    h.state.memory = memory::AppLayouts::new(false);
    h.state.check_memory_support();
    assert_eq!(h.state.memory.status(true), "unavailable");

    for (support, status) in [
        (LayoutMemory::SystemManaged, "system"),
        (LayoutMemory::Unavailable, "unavailable"),
    ] {
        let (mut h, mut desktop) = returning();
        desktop.controls.lock().unwrap().clear();
        desktop.support = support;
        desktop.activate(&mut h);
        assert_eq!(h.state.memory.status(true), status);
        assert_eq!(desktop.controls.lock().unwrap().len(), 1);
        desktop.support = LayoutMemory::Available;
        desktop.focus = app("B", 4);
        desktop.activate(&mut h);
        desktop.focus = app("A", 5);
        desktop.activate(&mut h);
        assert!(desktop.attempts.lock().unwrap().is_empty());
        // The panel needs both ownership changes, but no refresh on an
        // ordinary app switch while support and shortcuts stay the same.
        let keys = Shortcuts {
            word: Some(PAUSE),
            case: None,
        };
        assert_eq!(*desktop.controls.lock().unwrap(), [keys, keys]);
    }
}

#[test]
fn policy_reload_forgets_sources_but_dictionary_reload_keeps_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    for (policy, expected) in [("", US), ("manual_only=['B']", RU)] {
        let (mut h, desktop) = returning();
        let config = format!("[rules]\ndictionaries=[]\n[apps]\nremember_layout=true\n{policy}");
        std::fs::write(&path, config).unwrap();
        h.state.config_path = Some(path.clone());
        h.state.reload().unwrap();
        desktop.activate(&mut h);
        assert_eq!(desktop.current().unwrap(), expected);
    }
}

#[test]
fn temporary_retype_layout_is_never_learned() {
    let (mut h, mut desktop) = session();
    h.state.cfg.detection.return_layout_after_retype = true;
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    assert_eq!(*h.switches.lock().unwrap(), [RU, US]);
    visit_b(&mut h, &mut desktop);
    desktop.activate(&mut h);
    assert_eq!(desktop.current().unwrap(), US);
}
