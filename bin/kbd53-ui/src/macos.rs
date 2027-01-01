use std::ffi::c_void;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicU32, mpsc::Sender, Arc, OnceLock};
use std::thread::JoinHandle;

use kbd53_app::{ipc, singleton, Dependencies};
use kbd53_config::{Config, Hotkey};
use kbd53_i18n::{text, LANGUAGES};
use kbd53_macos::{desktop, input::MacInput};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::control::{Action, State};
use crate::quit as menu_quit;

// UTF-8 views live only for the duration of a call into menu.m. Passing the
// length avoids allocating C strings and keeps a translated NUL harmless.
#[repr(C)]
struct Label<'a> {
    bytes: *const u8,
    len: usize,
    borrow: PhantomData<&'a str>,
}

impl<'a> From<&'a str> for Label<'a> {
    fn from(value: &'a str) -> Self {
        Self {
            bytes: value.as_ptr(),
            len: value.len(),
            borrow: PhantomData,
        }
    }
}

#[repr(C)]
struct MenuLabels<'a> {
    shortcut: Label<'a>,
    hint: Label<'a>,
    automatic: Label<'a>,
    power: Label<'a>,
    restart: Label<'a>,
    settings: Label<'a>,
    quit: Label<'a>,
    tooltip: Label<'a>,
}

impl<'a> MenuLabels<'a> {
    fn new(shortcut: &'a str, hint: &'a str, power: &'a str, offer: bool) -> Self {
        let (settings, tooltip) = if offer {
            (text::mac_menu_offer(), text::mac_menu_tooltip())
        } else {
            (text::mac_menu_settings(), "kbd53")
        };
        Self {
            shortcut: shortcut.into(),
            hint: hint.into(),
            automatic: text::mac_menu_auto().into(),
            power: power.into(),
            restart: text::mac_menu_restart().into(),
            settings: settings.into(),
            quit: text::mac_menu_quit().into(),
            tooltip: tooltip.into(),
        }
    }
}

unsafe extern "C" {
    fn kbd53_running(reveal: bool) -> bool;
    fn kbd53_menu_install(
        view: *mut c_void,
        dispatch: extern "C" fn(i32) -> bool,
        labels: &MenuLabels<'_>,
    );
    fn kbd53_check_menu(
        labels: &MenuLabels<'_>,
        running: bool,
        can_power: bool,
        automatic: bool,
        changed: bool,
        can_restart: bool,
    ) -> bool;
    fn kbd53_menu_update(
        labels: &MenuLabels<'_>,
        running: bool,
        paused: bool,
        auto: bool,
        ready: bool,
        layouts_changed: bool,
        has_offer: bool,
        reveal: bool,
    );
    fn kbd53_hide();
    fn kbd53_quit();
    fn kbd53_permissions() -> u32;
    fn kbd53_request(permission: u32, open_settings: bool);
}

static ACTIONS: OnceLock<Sender<Action>> = OnceLock::new();

pub fn running(reveal: bool) -> bool {
    // SAFETY: Main thread, no borrowed objects cross this call.
    unsafe { kbd53_running(reveal) }
}

// AppKit opens Settings only for a guarded quit. No service call or egui
// context lock is allowed inside a native menu callback.
extern "C" fn dispatch(number: i32) -> bool {
    let action = match number {
        1 => Action::Power,
        2 => Action::Auto,
        3 if menu_quit::request() => return true,
        3 => Action::Quit,
        4 => Action::Refresh,
        5 => Action::Restart,
        6 => Action::LayoutChanged,
        _ => return false,
    };
    if let Some(tx) = ACTIONS.get() {
        let _ = tx.send(action);
    }
    false
}

pub fn install(cc: &eframe::CreationContext<'_>, actions: Sender<Action>) -> Result<(), String> {
    let RawWindowHandle::AppKit(handle) = cc.window_handle().map_err(|e| e.to_string())?.as_raw()
    else {
        return Err(text::appkit_window().into());
    };
    ACTIONS.set(actions).map_err(|_| text::menu_exists())?;
    let labels = MenuLabels::new(text::mac_menu_word(), "", text::mac_menu_start(), false);
    // SAFETY: eframe owns this live view on the main thread. The menu takes
    // a weak reference to its NSWindow and copies the titles synchronously.
    // The callback has static lifetime.
    unsafe { kbd53_menu_install(handle.ns_view.as_ptr(), dispatch, &labels) };
    Ok(())
}

/// --check-ui owns a separate channel. No controls worker or service ever
/// receives these actions, and the permission flags below are synthetic.
pub fn check_menu(cc: &eframe::CreationContext<'_>) -> Result<(), String> {
    let (actions, requests) = std::sync::mpsc::channel();
    install(cc, actions)?;
    for &language in LANGUAGES {
        language.apply();
        let active = crate::control::Status::parse(
            "OK paused=false layout=None app=None events=0 auto=true corrections=0 \
             hotkey=DoubleShift case_key=DoubleRightOption",
        )
        .expect("menu fixture");
        let mut suggested = active.clone();
        suggested.offer = Some(1);
        let mut changed = active.clone();
        changed.layouts_changed = true;
        let mut paused = changed.clone();
        paused.paused = true;
        paused.auto = false;
        let mut restart_with_offer = changed.clone();
        restart_with_offer.offer = Some(1);
        let start = text::mac_menu_start();
        let pause = text::mac_menu_pause();
        let resume = text::mac_menu_resume();
        // Verify startup before and after permissions, a suggestion, changes
        // in keyboard availability, pause and recovery in the same NSMenu.
        for (status, ready, restart, power) in [
            (None, false, false, start),
            (None, true, false, start),
            (Some(suggested), true, false, pause),
            (Some(changed), false, false, pause),
            (Some(paused), true, false, resume),
            (Some(restart_with_offer), true, true, pause),
            (Some(active), true, false, pause),
        ] {
            let running = status.is_some();
            let paused = status.as_ref().is_some_and(|s| s.paused);
            let changed = status.as_ref().is_some_and(|s| s.layouts_changed);
            let offer = status.as_ref().is_some_and(|s| s.offer.is_some());
            let state = State {
                status,
                desktop: Desktop {
                    listen: ready,
                    accessibility: ready,
                    post: ready,
                },
                ..State::default()
            };
            update_menu(&state, false);
            let (title, hint) = menu_text(&state);
            if changed {
                assert_eq!(title, changed_layouts_title());
                assert_eq!(!hint.is_empty(), paused);
            } else if running {
                assert!(title.contains(crate::view::key_name(Hotkey::DoubleRightOption)));
            }
            let expected = MenuLabels::new(&title, hint, power, offer);
            // SAFETY: the installed menu and this synchronous probe are on
            // AppKit's main thread. The receiver is local to this function.
            if !unsafe {
                kbd53_check_menu(
                    &expected,
                    running,
                    running || ready,
                    running && !paused,
                    changed,
                    restart,
                )
            } {
                return Err(format!(
                    "AppKit menu mismatch ({language:?}, running={running}, changed={changed}, paused={paused}, ready={ready}, offer={offer})"
                ));
            }
            // The real selectors must reach the worker in order without an egui
            // frame, just as when the clean window is ordered out at login.
            assert!(matches!(requests.try_recv(), Ok(Action::Quit)));
            assert!(matches!(requests.try_recv(), Ok(Action::LayoutChanged)));
            if restart {
                assert!(matches!(requests.try_recv(), Ok(Action::Refresh)));
                assert!(matches!(requests.try_recv(), Ok(Action::Restart)));
            }
            // Check the callback's reveal decision without activating the
            // test window or letting the guarded quit reach the worker.
            assert!(!menu_quit::after_frame(false, false, true));
            assert!(dispatch(3));
            assert!(menu_quit::after_frame(false, false, true));
            assert!(!menu_quit::after_frame(false, false, false));
            assert!(requests.try_recv().is_err(), "unexpected menu action");
        }
        println!(
            "PASS AppKit menu refresh, pause and restart ({})",
            language.code()
        );
    }
    Ok(())
}

pub fn hide() {
    // SAFETY: Called by eframe on the main thread.
    unsafe { kbd53_hide() }
}

pub fn quit() {
    // SAFETY: The bridge enqueues termination on the main queue.
    unsafe { kbd53_quit() }
}

fn changed_layouts_title() -> &'static str {
    text::layouts_changed()
}

fn menu_text(state: &State) -> (String, &'static str) {
    let active = state.status.as_ref();
    if let Some(s) = active.filter(|s| s.layouts_changed) {
        return (
            changed_layouts_title().to_owned(),
            if s.paused {
                text::resume_before_restart()
            } else {
                ""
            },
        );
    }
    let hint = match active {
        None => text::service_stopped(),
        Some(s) if !s.allows_fixes() => s.mode_title(),
        Some(s) if !s.word_available => text::shortcut_unavailable(),
        Some(s) => match s.hotkey {
            Hotkey::DoubleShift => text::mac_shortcut_shift(),
            Hotkey::F12 => text::mac_shortcut_f12(),
            Hotkey::Pause => text::mac_shortcut_f15(),
            Hotkey::Off | Hotkey::DoubleRightOption => text::shortcut_disabled(),
        },
    };
    let hint = match active
        .filter(|s| s.allows_fixes() && s.case_available)
        .and_then(|s| s.case_key)
    {
        Some(key @ (Hotkey::Pause | Hotkey::F12 | Hotkey::DoubleRightOption)) => {
            let name = crate::view::key_name(key);
            text::shortcut_with_case(hint, name)
        }
        _ => hint.to_owned(),
    };
    (hint, active.and_then(|s| s.hint()).unwrap_or_default())
}

pub fn update_menu(state: &State, reveal: bool) {
    let active = state.status.as_ref();
    let (title, notice) = menu_text(state);
    let has_offer = active.is_some_and(|s| s.offer.is_some_and(|id| id > 0));
    let power = match active {
        None => text::mac_menu_start(),
        Some(s) if s.paused => text::mac_menu_resume(),
        Some(_) => text::mac_menu_pause(),
    };
    let labels = MenuLabels::new(&title, notice, power, has_offer);
    // SAFETY: The bridge copies all strings before asynchronously updating AppKit.
    unsafe {
        kbd53_menu_update(
            &labels,
            active.is_some(),
            active.is_some_and(|s| s.paused),
            active.is_some_and(|s| s.auto),
            !state.starting && state.desktop.ready(),
            active.is_some_and(|s| s.layouts_changed),
            has_offer,
            reveal,
        );
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Desktop {
    pub listen: bool,
    pub accessibility: bool,
    pub post: bool,
}

#[derive(Clone, Copy)]
#[repr(u32)]
pub enum Permission {
    Listen = 0,
    Accessibility = 1,
    Post = 2,
}

impl Desktop {
    pub fn refresh(&mut self) {
        // SAFETY: Only preflight queries, no prompts or object lifetimes.
        let flags = unsafe { kbd53_permissions() };
        self.listen = flags & 1 != 0;
        self.accessibility = flags & 2 != 0;
        self.post = flags & 4 != 0;
    }

    pub fn permissions_granted() -> bool {
        let mut desktop = Self::default();
        desktop.refresh();
        desktop.ready()
    }

    pub fn ready(&self) -> bool {
        self.listen && self.accessibility && self.post
    }

    pub fn warning(&self, _: &State) -> Option<&'static str> {
        (!self.ready()).then(text::mac_permissions_grant)
    }
}

pub fn request(permission: Permission, open_settings: bool) {
    // SAFETY: Triggered by an explicit click on the main thread.
    unsafe { kbd53_request(permission as u32, open_settings) }
}

#[derive(Default)]
pub struct Service(Option<JoinHandle<Result<(), String>>>);

impl Service {
    pub fn running(&self) -> bool {
        self.0.is_some()
    }

    pub fn start(&mut self, config: Option<PathBuf>, cfg: Config) -> Result<(), String> {
        if self.running() {
            return Err(text::service_already_running().into());
        }
        let _ = tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(&cfg.general.log_level)),
            )
            .compact()
            .try_init();
        self.0 = Some(
            std::thread::Builder::new()
                .name("kbd53-service".into())
                .spawn(move || run(config, cfg).map_err(|e| e.to_string()))
                .map_err(|e| e.to_string())?,
        );
        Ok(())
    }

    pub fn finished(&mut self) -> Option<Result<(), String>> {
        if !self.0.as_ref()?.is_finished() {
            return None;
        }
        Some(
            self.0
                .take()?
                .join()
                .unwrap_or_else(|_| Err(text::service_error().into())),
        )
    }
}

fn run(config_path: Option<PathBuf>, cfg: Config) -> Result<(), Box<dyn std::error::Error>> {
    let _instance = singleton::acquire(&singleton::default_lock_path())?;
    let shortcut = Arc::new(AtomicU32::new(0));
    let (layout, window, injector) = desktop::connect(Arc::clone(&shortcut))?;
    let deps = Dependencies {
        dictionary_dirs: kbd53_app::dictionary::default_dirs(),
        layout,
        window,
        config_path,
        input: Box::new(MacInput::open(shortcut)?),
        injector,
        socket_path: ipc::socket_path(&cfg),
        version: env!("CARGO_PKG_VERSION"),
        layout_toggle_keys: Vec::new(),
    };
    kbd53_app::run(deps, cfg)?;
    Ok(())
}

pub fn doctor(config: Option<&Path>) -> Result<String, String> {
    let cfg = kbd53_config::load(config).map_err(|e| e.to_string())?;
    let mut access = Desktop::default();
    access.refresh();
    let label = |ok| {
        if ok {
            text::access_allowed()
        } else {
            text::access_denied()
        }
    };
    let registry = crate::editor::Registry::read();
    let sources = kbd53_app::sources::describe(&registry.layouts, registry.current, &cfg);
    let mut layouts = kbd53_app::sources::summary(&sources, &cfg);
    if let Some(note) = registry.note() {
        layouts.push_str(&format!("\n{note}"));
    }
    match ipc::send(&ipc::socket_path(&cfg), "LAYOUTS") {
        Err(_) => layouts.push_str(text::mac_doctor_stopped()),
        Ok(line) if line.starts_with("ERR ") => {
            layouts.push('\n');
            layouts.push_str(&line[4..]);
        }
        _ => {}
    }
    let listen = label(access.listen);
    let accessibility = label(access.accessibility);
    let post = label(access.post);
    Ok(text::mac_doctor(accessibility, layouts, listen, post))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::Status;

    #[test]
    fn changed_layouts_replace_both_shortcuts_and_stale_advice() {
        let mut state = State {
            status: Status::parse(
                "OK paused=false layout=None app=None events=12 auto=true corrections=1 \
                 hotkey=DoubleShift case_key=DoubleRightOption hint=ambiguous",
            ),
            ..State::default()
        };
        let (shortcuts, advice) = menu_text(&state);
        assert!(shortcuts.contains("Shift") && shortcuts.contains("Option"));
        assert!(!advice.is_empty());

        state.status.as_mut().unwrap().layouts_changed = true;
        let (title, notice) = menu_text(&state);
        assert_eq!(title, text::layouts_changed());
        assert!(notice.is_empty());
        state.status.as_mut().unwrap().paused = true;
        assert_eq!(menu_text(&state), (title, text::resume_before_restart()));
        state.status.as_mut().unwrap().paused = false;
        state.status.as_mut().unwrap().layouts_changed = false;
        assert_eq!(menu_text(&state), (shortcuts, advice));
    }
}
