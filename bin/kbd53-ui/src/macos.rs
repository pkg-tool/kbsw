use std::ffi::{c_char, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicU32, mpsc::Sender, Arc, OnceLock};
use std::thread::JoinHandle;

use kbd53_app::{ipc, singleton, Dependencies};
use kbd53_config::{Config, Hotkey};
use kbd53_i18n::{is_english, tr, tr_format};
use kbd53_macos::{
    desktop,
    input::{MacInjector, MacInput},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::control::{Action, State};

unsafe extern "C" {
    fn kbd53_running(reveal: bool) -> bool;
    fn kbd53_menu_install(view: *mut c_void, dispatch: extern "C" fn(i32), english: bool);
    fn kbd53_check_menu(changed: bool, paused: bool, can_restart: bool, english: bool) -> bool;
    fn kbd53_menu_update(
        running: bool,
        paused: bool,
        auto: bool,
        ready: bool,
        layouts_changed: bool,
        hint: *const c_char,
        notice: *const c_char,
        has_offer: bool,
        english: bool,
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

extern "C" fn dispatch(number: i32) {
    let action = match number {
        1 => Action::Power,
        2 => Action::Auto,
        3 => Action::Quit,
        4 => Action::Refresh,
        5 => Action::Restart,
        _ => return,
    };
    if let Some(tx) = ACTIONS.get() {
        let _ = tx.send(action);
    }
}

pub fn install(cc: &eframe::CreationContext<'_>, actions: Sender<Action>) -> Result<(), String> {
    let RawWindowHandle::AppKit(handle) = cc.window_handle().map_err(|e| e.to_string())?.as_raw()
    else {
        return Err(tr(
            "Не удалось открыть окно AppKit",
            "Could not open AppKit window",
        )
        .into());
    };
    ACTIONS
        .set(actions)
        .map_err(|_| tr("Меню уже создано", "Menu is already created"))?;
    // SAFETY: eframe owns this live view on the main thread. The menu takes
    // a weak reference to its NSWindow. The callback has static lifetime.
    unsafe { kbd53_menu_install(handle.ns_view.as_ptr(), dispatch, is_english()) };
    Ok(())
}

/// --check-ui owns a separate channel. No controls worker or service ever
/// receives these actions, and the permission flags below are synthetic.
pub fn check_menu(cc: &eframe::CreationContext<'_>) -> Result<(), String> {
    use kbd53_i18n::Language;

    let (actions, requests) = std::sync::mpsc::channel();
    install(cc, actions)?;
    let mut state = State {
        status: crate::control::Status::parse(
            "OK paused=false layout=None app=None events=0 auto=true corrections=0 \
             hotkey=DoubleShift case_key=DoubleRightOption",
        ),
        ..State::default()
    };
    for language in [Language::Russian, Language::English] {
        language.apply();
        for (changed, paused, ready, restart) in [
            (true, false, false, false),
            (true, true, true, false),
            (true, false, true, true),
            (false, false, true, false),
        ] {
            let status = state.status.as_mut().expect("menu fixture");
            status.layouts_changed = changed;
            status.paused = paused;
            state.desktop = Desktop {
                listen: ready,
                accessibility: ready,
                post: ready,
            };
            update_menu(&state, false);
            // SAFETY: the installed menu and this synchronous probe are on
            // AppKit's main thread. The receiver is local to this function.
            if !unsafe { kbd53_check_menu(changed, paused, restart, is_english()) } {
                return Err(format!(
                    "AppKit menu mismatch ({language:?}, changed={changed}, paused={paused}, ready={ready})"
                ));
            }
            if restart {
                assert!(matches!(requests.try_recv(), Ok(Action::Refresh)));
                assert!(matches!(requests.try_recv(), Ok(Action::Restart)));
            }
            assert!(requests.try_recv().is_err(), "unexpected menu action");
        }
    }
    println!("PASS AppKit menu refresh, pause and restart in Russian and English");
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

fn menu_text(state: &State) -> (String, &'static str) {
    let active = state.status.as_ref();
    if let Some(s) = active.filter(|s| s.layouts_changed) {
        return (
            tr("Раскладки изменились", "Keyboard layouts changed").to_owned(),
            if s.paused {
                tr("Сначала снимите паузу.", "Resume before restarting.")
            } else {
                ""
            },
        );
    }
    let hint = match active {
        None => tr("Служба остановлена", "Service stopped"),
        Some(s) if !s.allows_fixes() => s.mode_title(),
        Some(s) if !s.word_available => tr(
            "Клавиша исправления недоступна",
            "Word shortcut unavailable",
        ),
        Some(s) => match s.hotkey {
            Hotkey::DoubleShift => tr(
                "2× левый Shift · отмена 2× правый",
                "2× Left Shift · undo 2× Right",
            ),
            Hotkey::F12 => tr("F12 · отмена Shift+F12", "F12 · undo Shift+F12"),
            Hotkey::Pause => tr("F15 · отмена Shift+F15", "F15 · undo Shift+F15"),
            Hotkey::Off | Hotkey::DoubleRightOption => {
                tr("Клавиша исправления отключена", "Word shortcut disabled")
            }
        },
    };
    let hint = match active
        .filter(|s| s.allows_fixes() && s.case_available)
        .and_then(|s| s.case_key)
    {
        Some(key @ (Hotkey::Pause | Hotkey::F12 | Hotkey::DoubleRightOption)) => {
            let name = crate::view::key_name(key);
            tr_format!("{hint} · регистр {name}", "{hint} · case {name}")
        }
        _ => hint.to_owned(),
    };
    (hint, active.and_then(|s| s.hint).unwrap_or_default())
}

pub fn update_menu(state: &State, reveal: bool) {
    let active = state.status.as_ref();
    let (title, notice) = menu_text(state);
    let title = CString::new(title).expect("constant menu strings");
    let has_offer = active.is_some_and(|s| s.offer.is_some_and(|id| id > 0));
    let notice = CString::new(notice).unwrap_or_default();
    // SAFETY: The bridge copies both strings before asynchronously updating AppKit.
    unsafe {
        kbd53_menu_update(
            active.is_some(),
            active.is_some_and(|s| s.paused),
            active.is_some_and(|s| s.auto),
            !state.starting && state.desktop.ready(),
            active.is_some_and(|s| s.layouts_changed),
            title.as_ptr(),
            notice.as_ptr(),
            has_offer,
            is_english(),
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
        (!self.ready()).then(|| {
            tr(
                "Разрешите kbd53 видеть нажатия и исправлять текст. Если доступ уже включён, выберите «Завершить kbd53» в меню и откройте приложение снова.",
                "Allow kbd53 to read keystrokes and correct text. If permissions are already on, choose Quit kbd53 in the menu bar and reopen the app.",
            )
        })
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
            return Err(tr("Служба уже запущена", "Service is already running").into());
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
                .unwrap_or_else(|_| Err(tr("Ошибка службы", "Service error").into())),
        )
    }
}

fn run(config_path: Option<PathBuf>, cfg: Config) -> Result<(), Box<dyn std::error::Error>> {
    let _instance = singleton::acquire(&singleton::default_lock_path())?;
    let shortcut = Arc::new(AtomicU32::new(0));
    let (layout, window) = desktop::connect(Arc::clone(&shortcut))?;
    let deps = Dependencies {
        dictionary_dirs: kbd53_app::dictionary::default_dirs(),
        layout,
        window,
        config_path,
        input: Box::new(MacInput::open(shortcut)?),
        injector: Box::new(MacInjector::open()?),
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
            tr("разрешено", "allowed")
        } else {
            tr("нет доступа", "not granted")
        }
    };
    let registry = crate::editor::Registry::read();
    let sources = kbd53_app::sources::describe(&registry.layouts, registry.current, &cfg);
    let mut layouts = kbd53_app::sources::summary(&sources, &cfg);
    if let Some(note) = registry.note {
        layouts.push_str(&format!("\n{note}"));
    }
    match ipc::send(&ipc::socket_path(&cfg), "LAYOUTS") {
        Err(_) => layouts.push_str(tr("\nСлужба остановлена.", "\nService is stopped.")),
        Ok(line) if line.starts_with("ERR ") => layouts.push_str(&format!("\n{line}")),
        _ => {}
    }
    let listen = label(access.listen);
    let accessibility = label(access.accessibility);
    let post = label(access.post);
    Ok(tr_format!(
        "Мониторинг ввода — {listen}\nУниверсальный доступ — {accessibility}\nОтправка исправлений — {post}\n\nИсточники ввода\n{layouts}\n\nЕсли после обновления права не действуют, удалите старую запись в системных настройках, заново добавьте kbd53.app и перезапустите приложение через «Завершить kbd53».\nПереключением раскладки для каждого документа управляет macOS. Исправления приостанавливаются в известных защищённых полях, при Caps Lock и в режиме композиции.",
        "Input Monitoring — {listen}\nAccessibility — {accessibility}\nSending corrections — {post}\n\nInput sources\n{layouts}\n\nIf access stops working after an update, remove the old entry in System Settings and add kbd53.app again. Choose Quit kbd53, then reopen the app.\nmacOS manages per-document layout switching. Corrections pause in detected secure fields, during Caps Lock and while composing text."
    ))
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
        assert_eq!(
            title,
            tr("Раскладки изменились", "Keyboard layouts changed")
        );
        assert!(notice.is_empty());
        state.status.as_mut().unwrap().paused = true;
        assert_eq!(
            menu_text(&state),
            (
                title,
                tr("Сначала снимите паузу.", "Resume before restarting.")
            )
        );
        state.status.as_mut().unwrap().paused = false;
        state.status.as_mut().unwrap().layouts_changed = false;
        assert_eq!(menu_text(&state), (shortcuts, advice));
    }
}
