use std::ffi::{c_char, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicU32, mpsc::Sender, Arc, OnceLock};
use std::thread::JoinHandle;

use kbd53_app::{ipc, singleton, Dependencies};
use kbd53_config::{Config, Hotkey};
use kbd53_macos::{
    desktop,
    input::{MacInjector, MacInput},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::control::{Action, State};

unsafe extern "C" {
    fn kbd53_running(reveal: bool) -> bool;
    fn kbd53_menu_install(view: *mut c_void, dispatch: extern "C" fn(i32));
    fn kbd53_menu_update(
        running: bool,
        paused: bool,
        auto: bool,
        ready: bool,
        hint: *const c_char,
        reveal: bool,
    );
    fn kbd53_hide();
    fn kbd53_quit();
    fn kbd53_permissions() -> u32;
    fn kbd53_request(listen: bool, open_settings: bool);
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
        _ => return,
    };
    if let Some(tx) = ACTIONS.get() {
        let _ = tx.send(action);
    }
}

pub fn install(cc: &eframe::CreationContext<'_>, actions: Sender<Action>) -> Result<(), String> {
    let RawWindowHandle::AppKit(handle) = cc.window_handle().map_err(|e| e.to_string())?.as_raw()
    else {
        return Err("Не удалось открыть окно AppKit".into());
    };
    ACTIONS.set(actions).map_err(|_| "Меню уже создано")?;
    // SAFETY: eframe owns this live view on the main thread. The menu takes
    // a weak reference to its NSWindow. The callback has static lifetime.
    unsafe { kbd53_menu_install(handle.ns_view.as_ptr(), dispatch) };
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

pub fn update_menu(state: &State, reveal: bool) {
    let active = state.status.as_ref();
    let hint = match active.map(|s| s.hotkey) {
        Some(Hotkey::DoubleShift) => "2× левый Shift · отмена 2× правый",
        Some(Hotkey::F12) => "F12 · отмена Shift+F12",
        Some(Hotkey::Pause) => "F15 · отмена Shift+F15",
        Some(Hotkey::Off) => "Горячие клавиши отключены",
        None => "Служба остановлена",
    };
    let title = CString::new(hint).expect("constant menu strings");
    // SAFETY: The bridge copies title before asynchronously updating AppKit.
    unsafe {
        kbd53_menu_update(
            active.is_some(),
            active.is_some_and(|s| s.paused),
            active.is_some_and(|s| s.auto),
            !state.starting && state.desktop.ready(),
            title.as_ptr(),
            reveal,
        );
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Desktop {
    pub listen: bool,
    pub accessibility: bool,
}

impl Desktop {
    pub fn refresh(&mut self) {
        // SAFETY: Only preflight queries, no prompts or object lifetimes.
        let flags = unsafe { kbd53_permissions() };
        self.listen = flags & 1 != 0;
        self.accessibility = flags & 2 != 0;
    }

    pub fn permissions_granted() -> bool {
        let mut desktop = Self::default();
        desktop.refresh();
        desktop.ready()
    }

    pub fn ready(&self) -> bool {
        self.listen && self.accessibility
    }

    pub fn warning(&self, _: &State) -> Option<&'static str> {
        (!self.ready()).then_some("Разрешите kbd53 видеть нажатия и исправлять текст. После выдачи прав может понадобиться перезапуск.")
    }
}

pub fn request(listen: bool, open_settings: bool) {
    // SAFETY: Triggered by an explicit click on the main thread.
    unsafe { kbd53_request(listen, open_settings) }
}

#[derive(Default)]
pub struct Service(Option<JoinHandle<Result<(), String>>>);

impl Service {
    pub fn running(&self) -> bool {
        self.0.is_some()
    }

    pub fn start(&mut self, config: Option<PathBuf>, cfg: Config) -> Result<(), String> {
        if self.running() {
            return Err("Служба уже запущена".into());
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
                .unwrap_or_else(|_| Err("Ошибка службы".into())),
        )
    }
}

fn run(config_path: Option<PathBuf>, cfg: Config) -> Result<(), Box<dyn std::error::Error>> {
    let _instance = singleton::acquire(&singleton::default_lock_path())?;
    let shortcut = Arc::new(AtomicU32::new(0));
    let (layout, window) = desktop::connect(Arc::clone(&shortcut))?;
    let deps = Dependencies {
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
            "разрешено"
        } else {
            "нет доступа"
        }
    };
    let layouts = ipc::send(&ipc::socket_path(&cfg), "LAYOUTS")
        .ok().and_then(|line| line.strip_prefix("OK ").map(|s| s.replace(',', "\n")))
        .unwrap_or_else(|| "Служба остановлена. Добавьте две раскладки в настройках клавиатуры, например ABC и Русская.".into());
    Ok(format!("Мониторинг ввода — {}\nУниверсальный доступ — {}\n\nИсточники ввода\n{layouts}\n\nЗащищённые поля пропускаются. При Caps Lock и в режиме композиции исправление приостановлено.", label(access.listen), label(access.accessibility)))
}
