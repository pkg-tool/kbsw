use super::*;
use kbd53_platform::AppId;

#[derive(Clone, Default)]
struct Window {
    focus: Focus,
    controls: Arc<Mutex<Vec<Shortcuts>>>,
    no_ids: bool,
    unavailable: bool,
}

impl ActiveAppObserver for Window {
    fn focus(&mut self) -> Result<Focus, PlatformError> {
        if self.unavailable {
            return Err(PlatformError::Unavailable("desktop disconnected".into()));
        }
        Ok(self.focus.clone())
    }

    fn identifies_apps(&self) -> bool {
        !self.no_ids
    }

    fn controls_changed(&mut self, keys: Shortcuts) {
        self.controls.lock().unwrap().push(keys);
    }

    fn selection(
        &mut self,
        _: &Focus,
        _: SelectionGesture,
    ) -> Result<Option<kbd53_platform::window::Selection>, PlatformError> {
        panic!("no request for a selection is expected")
    }
}

fn window(app: &str, token: u64) -> Window {
    Window {
        focus: Focus {
            app: Some(AppId(app.into())),
            token,
            restricted: false,
        },
        ..Window::default()
    }
}

#[test]
fn keyboard_changes_release_both_keys_and_never_restore_old_text() {
    let mut h = typing();
    let editor = window("editor", 42);
    h.state.window = Box::new(editor.clone());
    h.state.cfg.general.hotkey = Hotkey::F12;
    h.state.cfg.general.case_hotkey = Hotkey::Pause;
    let keys = Shortcuts {
        word: Some(F12),
        case: Some(PAUSE),
    };
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    assert!(h.state.undo.is_some());
    assert_eq!(h.state.shortcut_keys(), keys);
    editor.controls.lock().unwrap().clear();

    h.state.set_layouts_changed(true);
    assert!(h.state.blocked());
    assert!(!h.state.has_history());
    assert_eq!(h.state.status_hint(keys), "layouts-changed");
    h.state
        .cancel_edit(PlatformError::Unavailable("display".into()));
    assert!(h.state.layouts_changed);
    h.state.set_layouts_changed(true);
    assert_eq!(*editor.controls.lock().unwrap(), [Shortcuts::default()]);

    h.state.check_layouts().unwrap();
    assert!(!h.state.blocked());
    assert_eq!(
        *editor.controls.lock().unwrap(),
        [Shortcuts::default(), keys]
    );
    assert_eq!(h.state.manual_actions(), (false, false));
    h.state
        .cancel_edit(PlatformError::Unavailable("display".into()));
    assert!(!h.state.layouts_changed);
    h.state
        .cancel_edit(PlatformError::LayoutsChanged("external keyboard".into()));
    assert!(h.state.layouts_changed);
}

#[test]
fn rule_editor_keeps_literal_input_and_leaves_other_apps_alone() {
    for name in ["io.github.kbd53.ui", "KBD53-UI"] {
        let mut h = typing();
        let settings = window(name, 5);
        h.state.window = Box::new(settings.clone());
        h.type_keys(&GHBDTN);
        assert!(h.state.has_history());
        h.state.guard_editor(true);
        assert!(h.state.blocked() && !h.state.automatic());
        assert_eq!(
            settings.controls.lock().unwrap().last(),
            Some(&Shortcuts::default())
        );
        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        assert!(!h.state.has_history() && h.calls.lock().unwrap().is_empty());
        h.state.window = Box::new(window("unrelated", 5));
        h.state.check_foreground();
        assert!(h.state.automatic());
        h.type_keys(&GHBDTN);
        h.type_keys(&[57]);
        assert_eq!(h.state.current_layout, RU);
        h.state.guard_editor(false);
        assert!(h.state.undo.is_some());
        h.state.window = Box::new(settings);
        h.state.check_foreground();
        assert!(h.state.automatic());
        assert!(h.state.undo.is_none());
    }
}

#[test]
fn lost_settings_window_cannot_leave_live_input_disabled() {
    let mut h = typing();
    h.state.window = Box::new(window("io.github.kbd53.ui", 5));
    h.state.guard_editor(true);
    let until = h.state.editing.unwrap().0;
    h.state.expire(Instant::now());
    assert!(h.state.blocked());
    h.state.expire(until - Duration::from_millis(1));
    assert!(h.state.blocked());
    h.state.expire(until);
    assert!(!h.state.blocked());
    h.state.guard_editor(true);
    h.state.guard_editor(false);
    assert!(h.state.automatic());
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    assert_eq!(h.state.current_layout, RU);
}

#[test]
fn editor_without_app_ids_guards_only_the_same_input_context() {
    let mut h = typing();
    let mut field = Window {
        no_ids: true,
        ..Window::default()
    };
    field.focus.token = 4;
    h.state.window = Box::new(field.clone());
    h.state.guard_editor(true);
    assert!(h.state.blocked());
    field.focus.token += 1;
    h.state.window = Box::new(field);
    h.state.check_foreground();
    assert!(h.state.automatic());
}

#[test]
fn application_modes_are_applied_on_entry_even_without_an_input_event() {
    let mut h = typing();
    h.state.cfg.apps.manual_only.push("Editor".into());
    h.state.cfg.apps.blocklist.push("mail".into());
    h.state.cfg.general.case_hotkey = Hotkey::F12;
    let active = Shortcuts {
        word: Some(PAUSE),
        case: Some(F12),
    };
    for (app, mode, hint, keys) in [
        ("chat", "global", None, active),
        ("editor", "manual", Some("app-manual"), active),
        ("MAIL", "off", Some("app-off"), Shortcuts::default()),
        ("", "off", Some("unknown-off"), Shortcuts::default()),
        ("editor", "manual", Some("app-manual"), active),
    ] {
        let w = window(app, 1);
        h.state.window = Box::new(w.clone());
        h.state.check_idle_focus();
        assert_eq!(h.state.mode_name(), mode);
        assert_eq!(h.state.app_hint(), hint);
        assert_eq!(h.state.blocked(), keys == Shortcuts::default());
        assert_eq!(h.state.automatic(), mode == "global");
        assert_eq!(*w.controls.lock().unwrap(), [keys]);
        assert!(matches!(h.state.active_app(), IpcResponse::Ok(id) if id == format!("id={app}")));
        h.state.check_idle_focus();
        assert_eq!(w.controls.lock().unwrap().len(), 1);
    }
    h.state.cfg.apps.blocklist.clear();
    h.state.window = Box::new(Window {
        no_ids: true,
        ..Window::default()
    });
    h.state.check_idle_focus();
    assert!(matches!(h.state.active_app(), IpcResponse::Err(_)));
    assert_eq!(h.state.app_hint(), Some("unknown-manual"));
    assert!(!h.state.blocked() && !h.state.automatic());
    h.state.paused = true;
    assert!(h.state.app_hint().is_none());
    assert!(h.state.blocked());
}

#[test]
fn private_or_unavailable_context_releases_shortcuts_and_gets_no_picker_result() {
    let mut h = typing();
    for unavailable in [false, true] {
        let mut restricted = window("secret", 3);
        restricted.focus.restricted = true;
        restricted.unavailable = unavailable;
        h.state.window = Box::new(window("editor", 1));
        h.type_keys(&GHBDTN);
        h.state.window = Box::new(restricted.clone());
        h.state.check_foreground();
        assert!(!h.state.has_history() && h.state.blocked());
        assert_eq!(h.state.app_hint(), Some("restricted"));
        assert_eq!(h.state.unavailable_shortcuts(), Shortcuts::default());
        assert!(matches!(h.state.active_app(), IpcResponse::Ok(id) if id == "id="));
        assert_eq!(*restricted.controls.lock().unwrap(), [Shortcuts::default()]);
        h.state.window = Box::new(window("editor", 2));
        h.state.check_idle_focus();
        assert!(!h.state.blocked());
        assert_eq!(h.state.app_hint(), None);
        assert!(!h.state.has_history());
    }
}

#[test]
fn queued_edits_and_prior_undo_do_not_survive_an_app_change() {
    let mut h = typing();
    h.state.cfg.apps.manual_only.push("editor".into());
    h.state.window = Box::new(window("browser", 1));
    h.type_keys(&GHBDTN);
    h.key(57, EventKind::Press, ModState::NONE);
    h.key(57, EventKind::Release, ModState::NONE);
    assert!(h.state.pending.is_some());
    h.state.window = Box::new(window("editor", 2));
    h.state.check_foreground();
    assert!(h.state.pending.is_none());
    h.type_keys(&GHBDTN);
    h.type_keys(&[57]);
    assert!(h.calls.lock().unwrap().is_empty());
    h.type_keys(&[PAUSE]);
    assert_eq!(
        *h.calls.lock().unwrap(),
        [Backspace(7), Text("привет ".into())]
    );
    assert!(h.state.manual_actions().1);
    h.state.window = Box::new(window("editor", 3));
    h.state.check_foreground();
    assert_eq!(h.state.manual_actions(), (false, false));
    assert!(h.state.cfg.general.auto);
}

#[test]
fn a_new_blocked_focus_at_the_end_of_an_edit_prevents_the_selection_read() {
    let mut h = typing();
    h.state.cfg.apps.blocklist.push("mail".into());
    h.state.window = Box::new(window("editor", 1));
    h.state
        .arm_selection(Instant::now(), Instant::now(), Some(105))
        .unwrap();
    assert!(h.state.selection_gesture.is_some());
    h.state.window = Box::new(window("mail", 2));
    assert!(apply_word(&mut h.state, 1).is_err());
    assert!(h.state.selection_gesture.is_none());
    assert!(edit::change_case(&mut h.state).is_err());
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
}
