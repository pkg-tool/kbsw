//! Keep all service calls off the window thread. On macOS the service
//! synchronously visits the AppKit main queue to query the focused window.
mod layouts;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use eframe::egui;
use kbd53_app::ipc;
pub(crate) use kbd53_app::sources::layout_name;
use kbd53_config::{AppMode, Config, GeneralConfig, Hotkey};
use kbd53_i18n::{text, Language};
#[cfg(target_os = "linux")]
use kbd53_linux::XdgAutoLaunch as LoginItem;
#[cfg(target_os = "macos")]
use kbd53_macos::autolaunch::LoginItem;
use kbd53_platform::layout::LayoutMemory;
use kbd53_platform::AutoLaunch;

use crate::editor::{Editor, Event, Page, Save};
use crate::system::{self, Desktop, Service};

pub const WORD_KEYS: [Hotkey; 4] = [Hotkey::Pause, Hotkey::F12, Hotkey::DoubleShift, Hotkey::Off];

pub fn case_keys(macos: bool) -> &'static [Hotkey] {
    if macos {
        &[
            Hotkey::DoubleRightOption,
            Hotkey::Pause,
            Hotkey::F12,
            Hotkey::Off,
        ]
    } else {
        &[Hotkey::Pause, Hotkey::F12, Hotkey::Off]
    }
}

pub fn case_shortcut_hint(macos: bool) -> &'static str {
    if macos {
        text::hint_case_option()
    } else {
        text::hint_case_key()
    }
}

// Keep the service reply and the picker on the same list of valid choices.
fn parse_key(name: &str, choices: &[Hotkey]) -> Option<Hotkey> {
    let name = match name {
        "Pause" | "F15" => Hotkey::Pause.name(),
        other => other,
    };
    choices.iter().copied().find(|key| key.name() == name)
}

pub enum Action {
    Refresh,
    Status,
    #[cfg(target_os = "macos")]
    LayoutChanged,
    LayoutsClosed,
    Power,
    Stop,
    Restart,
    Auto,
    ShortWords(bool),
    Cycle,
    Hotkey(Hotkey),
    CaseKey(Hotkey),
    Language(Language),
    Startup,
    Doctor,
    Open(Page),
    Editing(bool),
    SampleEmpty,
    Pick(bool),
    Save(Box<Save>),
    Review(u64),
    Accept(u64),
    Dismiss(u64),
    #[cfg(target_os = "linux")]
    Extension,
    #[cfg(target_os = "linux")]
    Configure,
    #[cfg(target_os = "macos")]
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hint {
    Restricted,
    Excluded,
    Ambiguous,
    ShorterSelection,
    EditInterrupted,
    LayoutRetained,
    CaseLayout,
    WordUnavailable,
    CaseUnavailable,
    AppOff,
    AppManual,
    UnknownOff,
    UnknownManual,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub language: Option<Language>,
    resolved_language: Option<Language>,
    system_language: Option<Language>,
    pub paused: bool,
    pub auto: bool,
    pub short_words: Option<bool>,
    pub mode: AppMode,
    pub restricted: bool,
    pub layouts_changed: bool,
    pub cycle: Option<bool>,
    pub hotkey: Hotkey,
    pub case_key: Option<Hotkey>,
    pub word_available: bool,
    pub case_available: bool,
    pub code: String,
    pub corrections: u64,
    pub can_undo: bool,
    pub example: Option<(&'static str, &'static str)>,
    pub panel: bool,
    pub offer: Option<u64>,
    hint: Option<Hint>,
    pub supports_rules: bool,
    pub app_ids: Option<bool>,
    pub memory: LayoutMemory,
}

// The daemon prints each identifier as a Rust Debug Option<&str>. Consume
// the whole quoted value before looking for the next field, even when the
// identifier contains a closing delimiter or something resembling a flag.
fn status_identifier(input: &str, mut emit: impl FnMut(char)) -> Option<&str> {
    if let Some(rest) = input.strip_prefix("None") {
        return Some(rest);
    }
    let mut chars = input.strip_prefix("Some(\"")?.chars();
    loop {
        emit(match chars.next()? {
            '"' => return chars.as_str().strip_prefix(')'),
            '\\' => match chars.next()? {
                '"' => '"',
                '\\' => '\\',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                '0' => '\0',
                'u' => {
                    let (hex, rest) = chars.as_str().strip_prefix('{')?.split_once('}')?;
                    chars = rest.chars();
                    char::from_u32(u32::from_str_radix(hex, 16).ok()?)?
                }
                _ => return None,
            },
            c => c,
        });
    }
}

impl Status {
    pub(super) fn parse(reply: &str) -> Option<Self> {
        Self::parse_with_probe(reply, false)
    }

    fn parse_with_probe(reply: &str, layouts_failed: bool) -> Option<Self> {
        let (paused, rest) = reply.strip_prefix("OK paused=")?.split_once(" layout=")?;
        let mut code = String::new();
        let rest = status_identifier(rest, |c| code.push(c))?;
        let rest = status_identifier(rest.strip_prefix(" app=")?, |_| {})?;
        let (events, flags) = rest.strip_prefix(" events=")?.split_once(' ')?;
        events.parse::<u64>().ok()?;
        let field = |key| {
            flags.split_ascii_whitespace().find_map(|pair| {
                let (name, value) = pair.split_once('=')?;
                (name == key).then_some(value)
            })
        };
        let paused: bool = paused.parse().ok()?;
        let hint = field("hint");
        // Only services before 9.4 need the fallback. The current service
        // distinguishes temporary desktop errors from a changed keyboard.
        let layouts_changed = hint == Some("layouts-changed") || (hint.is_none() && layouts_failed);
        let mode = match field("mode") {
            Some("off") => AppMode::Off,
            Some("manual") => AppMode::Manual,
            _ => AppMode::Global,
        };
        // A paused or excluded app also reports blocked=true. Neither state
        // means that another application has claimed a configured shortcut.
        let restricted = !paused
            && !layouts_changed
            && mode != AppMode::Off
            && (hint == Some("restricted")
                || field("blocked") == Some("true")
                || field("shortcuts") == Some("false"));
        // A prior warning can outlive a failed grab. Prefer current flags.
        let word_available =
            field("word_available").map_or(hint != Some("word-unavailable"), |v| v != "false");
        let case_available =
            field("case_available").map_or(hint != Some("case-unavailable"), |v| v != "false");
        let case_key =
            field("case_key").and_then(|key| parse_key(key, case_keys(cfg!(target_os = "macos"))));
        let explicit_language = |key| {
            field(key)
                .and_then(Language::from_code)
                .filter(|lang| !lang.is_system())
        };
        Some(Self {
            language: field("language").and_then(Language::from_code),
            resolved_language: explicit_language("lang"),
            system_language: explicit_language("system_lang"),
            paused,
            auto: field("auto")?.parse().ok()?,
            short_words: field("short_words").and_then(|v| v.parse().ok()),
            mode,
            restricted,
            layouts_changed,
            word_available,
            case_available,
            cycle: field("cycle_word").and_then(|v| v.parse().ok()),
            hotkey: parse_key(field("hotkey")?, &WORD_KEYS)?,
            corrections: field("corrections")?.parse().ok()?,
            example: field("example").and_then(kbd53_app::sources::preview::example),
            can_undo: field("can_undo") == Some("true"),
            case_key,
            code,
            panel: field("panel") == Some("true"),
            app_ids: field("app_ids").and_then(|v| v.parse().ok()),
            memory: match field("memory") {
                Some("on" | "off") => LayoutMemory::Available,
                Some("system") => LayoutMemory::SystemManaged,
                _ => LayoutMemory::Unavailable,
            },
            supports_rules: field("offer").is_some(),
            offer: field("offer")
                .and_then(|v| v.parse().ok())
                .filter(|id| *id != 0),
            hint: match hint {
                _ if paused || layouts_changed => None,
                _ if restricted => Some(Hint::Restricted),
                Some("excluded") => Some(Hint::Excluded),
                Some("ambiguous") => Some(Hint::Ambiguous),
                Some("shorter-selection") => Some(Hint::ShorterSelection),
                Some("edit-interrupted") => Some(Hint::EditInterrupted),
                Some("layout-retained") => Some(Hint::LayoutRetained),
                Some("case-layout") => Some(Hint::CaseLayout),
                _ if !word_available => Some(Hint::WordUnavailable),
                _ if !case_available => Some(Hint::CaseUnavailable),
                Some("app-off") => Some(Hint::AppOff),
                Some("app-manual") => Some(Hint::AppManual),
                Some("unknown-off") => Some(Hint::UnknownOff),
                Some("unknown-manual") => Some(Hint::UnknownManual),
                _ => None,
            },
        })
    }

    // The service can change the language and the hint in the same reply.
    // Resolve the message only when drawing the UI or updating the menu.
    pub fn hint(&self) -> Option<&'static str> {
        Some(match self.hint? {
            Hint::Restricted => text::hint_restricted(),
            Hint::Excluded => text::hint_excluded(),
            Hint::Ambiguous => text::hint_ambiguous(),
            Hint::ShorterSelection => text::hint_selection(),
            Hint::EditInterrupted => text::panel_hint_edit_interrupted(),
            Hint::LayoutRetained => text::panel_hint_layout_retained(),
            Hint::CaseLayout => text::hint_case_layout(),
            Hint::WordUnavailable => text::hint_word_key(),
            Hint::CaseUnavailable => case_shortcut_hint(cfg!(target_os = "macos")),
            Hint::AppOff => text::hint_off(),
            Hint::AppManual => text::hint_manual(),
            Hint::UnknownOff => text::hint_unknown_off(),
            Hint::UnknownManual => text::hint_unknown_manual(),
        })
    }

    pub fn allows_fixes(&self) -> bool {
        !self.paused && !self.layouts_changed && !self.restricted && self.mode != AppMode::Off
    }

    pub fn mode_title(&self) -> &'static str {
        if self.paused {
            text::status_paused()
        } else if self.layouts_changed {
            text::status_restart()
        } else if self.restricted {
            text::status_restricted()
        } else {
            match self.mode {
                AppMode::Off => text::status_disabled(),
                AppMode::Manual => text::mode_manual(),
                AppMode::Global if self.auto => text::mode_automatic(),
                AppMode::Global => text::mode_here_manual(),
            }
        }
    }

    pub fn layout(&self) -> &str {
        layout_name(&self.code)
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct State {
    pub status: Option<Status>,
    pub saved: GeneralConfig,
    pub starting: bool,
    pub picking: bool,
    pub startup: Option<bool>,
    pub desktop: Desktop,
}

impl State {
    // Predict what selecting System will do even with an explicit override.
    // A login service and a Settings window can have different environments.
    pub fn system_language(&self) -> Language {
        if self.saved.language.is_system() {
            return kbd53_i18n::current();
        }
        self.status
            .as_ref()
            .and_then(|status| status.system_language)
            .unwrap_or_else(kbd53_i18n::system_language)
    }

    // The picker reflects the preference. Only a connected service resolves
    // "auto" on our behalf, as its login environment may differ from ours.
    pub fn effective_language(&self) -> Language {
        match self.status.as_ref() {
            Some(s) if s.language == Some(Language::System) => {
                s.resolved_language.unwrap_or_default()
            }
            Some(s) => s.language.unwrap_or(self.saved.language),
            None => self.saved.language,
        }
        .resolve()
    }

    fn set_status(&mut self, status: Option<Status>) {
        self.status = status;
        if let Some(s) = &self.status {
            self.starting = false;
            if let Some(language) = s.language {
                self.saved.language = language;
            }
            self.saved.hotkey = s.hotkey;
            if let Some(key) = s.case_key {
                self.saved.case_hotkey = key;
            }
            self.saved.auto = s.auto;
            if let Some(enabled) = s.short_words {
                self.saved.short_words = enabled;
            }
            if let Some(enabled) = s.cycle {
                self.saved.cycle_word = enabled;
            }
        }
        self.effective_language().apply();
    }
}

pub struct Update {
    pub state: State,
    pub message: Option<String>,
    pub completed: bool,
    pub event: Option<Event>,
}

pub struct Client {
    pub actions: Sender<Action>,
    pub updates: Receiver<Update>,
}

impl Client {
    pub fn new(ctx: egui::Context, config: Option<PathBuf>) -> std::io::Result<Self> {
        let (actions, requests) = mpsc::channel();
        let (reports, updates) = mpsc::channel();
        std::thread::Builder::new()
            .name("kbd53-controls".into())
            .spawn(move || {
                let mut worker = Worker::new(config);
                let mut action = Some(Action::Refresh);
                let mut previous = None;
                loop {
                    #[cfg(target_os = "macos")]
                    let quit = matches!(action, Some(Action::Quit));
                    let completed = action.as_ref().is_some_and(Action::changes_state);
                    let picking =
                        worker.pick_until.is_some() || matches!(action, Some(Action::Pick(_)));
                    let message = worker.process(action).unwrap_or_else(Some);
                    #[cfg(target_os = "macos")]
                    if quit && message.is_none() {
                        system::quit();
                        break;
                    }
                    let state = &worker.state;
                    let state_changed = previous.as_ref() != Some(state);
                    if state_changed || completed || message.is_some() || worker.event.is_some() {
                        if state_changed || completed || message.is_some() {
                            system::update_menu(state, message.is_some() && !picking);
                        }
                        previous = Some(state.clone());
                        let update = Update {
                            state: state.clone(),
                            message,
                            completed,
                            event: worker.event.take(),
                        };
                        if reports.send(update).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                    let interval = if state.starting || state.picking {
                        160
                    } else {
                        2000
                    };
                    action = match requests.recv_timeout(Duration::from_millis(interval)) {
                        Ok(request) => Some(request),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => break,
                    };
                }
            })?;
        Ok(Self { actions, updates })
    }
}

struct Worker {
    config: Option<PathBuf>,
    socket: Option<PathBuf>,
    state: State,
    service: Service,
    event: Option<Event>,
    pick_until: Option<Instant>,
    editing: bool,
    layouts_page: Option<layouts::Watch>,
}

impl Worker {
    fn new(config: Option<PathBuf>) -> Self {
        Self {
            config,
            socket: None,
            state: State::default(),
            service: Service::default(),
            event: None,
            pick_until: None,
            editing: false,
            layouts_page: None,
        }
    }

    fn login(&self) -> Result<LoginItem, String> {
        LoginItem::new()
            .and_then(|i| i.with_config(self.config.as_deref()))
            .map_err(|e| e.to_string())
    }

    fn load(&mut self) -> Result<Config, String> {
        let settings = kbd53_config::load(self.config.as_deref()).map_err(|e| e.to_string())?;
        let socket = ipc::socket_path(&settings);
        if self.state.status.is_some() && self.socket.as_ref() != Some(&socket) {
            return Err(text::socket_changed().into());
        }
        self.socket = Some(socket);
        self.state.saved = settings.general.clone();
        self.state.effective_language().apply();
        Ok(settings)
    }

    fn start(&mut self) -> Result<(), String> {
        if self.state.starting || self.state.status.is_some() {
            return Ok(());
        }
        let settings = self.load()?;
        if let Some(exit) = self.service.finished() {
            exit?;
        }
        self.service.start(self.config.clone(), settings)?;
        self.state.starting = true;
        Ok(())
    }

    fn request(&self, line: &str) -> Result<String, String> {
        let socket = self
            .socket
            .as_deref()
            .ok_or_else(|| text::service_unavailable())?;
        let reply = ipc::send(socket, line).map_err(|e| e.to_string())?;
        if let Some(message) = reply.strip_prefix("OK ") {
            Ok(message.to_owned())
        } else {
            Err(reply
                .strip_prefix("ERR ")
                .unwrap_or_else(|| text::ipc_reply())
                .to_owned())
        }
    }

    fn send(&self, line: &str) -> Result<(), String> {
        self.request(line).map(drop)
    }

    fn open(&mut self, page: Page) -> Result<(), String> {
        self.pick_until = None;
        let cfg = self.load()?;
        let status = self.state.status.as_ref();
        let editor = if page == Page::Layouts {
            let socket = status.and(self.socket.as_deref());
            let (watch, registry) = layouts::Watch::open(&cfg, socket, status);
            self.layouts_page = Some(watch);
            Editor::from_registry(page, cfg, registry)
        } else {
            self.layouts_page = None;
            Editor::open(page, cfg, status.is_some())
        };
        self.event = Some(Event::Open(Box::new(editor)));
        Ok(())
    }

    fn save(&mut self, change: Save) -> Result<(), String> {
        self.pick_until = None;
        let path = self.config.as_deref();
        match change {
            Save::Layouts(old, new) => kbd53_config::set_layouts(path, &old, &new),
            Save::Rules(old, new) => kbd53_config::set_rules(path, &old, &new),
            Save::Apps(old, new) => kbd53_config::set_apps(path, &old, &new),
        }
        .map_err(|error| text::save_failed(&error))?;
        self.layouts_page = None;
        self.event = Some(Event::Saved);
        if let Some(status) = &self.state.status {
            if !status.supports_rules {
                return Err(text::save_upgrade().into());
            }
            self.send("RELOAD")
                .map_err(|e| text::save_reload_failed(&e))?;
        }
        Ok(())
    }

    // QUIT is acknowledged before resources are released. Serialize a quick
    // stop/start here, keeping the UI thread free to process AppKit calls.
    fn stop(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut requested = false;
        loop {
            if let Some(exit) = self.service.finished() {
                self.state.starting = false;
                return exit;
            }
            if self.socket.as_ref().is_some_and(|s| s.exists()) {
                if !requested {
                    self.send("QUIT")?;
                    requested = true;
                }
            } else if !self.service.running() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(text::still_stopping().into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn action(&mut self, action: Action) -> Result<Option<String>, String> {
        let status = self.state.status.as_ref();
        match action {
            Action::Status => {}
            #[cfg(target_os = "macos")]
            Action::LayoutChanged => {}
            Action::LayoutsClosed => self.layouts_page = None,
            Action::Open(page) => self.open(page)?,
            Action::Editing(enabled) => {
                self.editing = enabled;
                if !enabled {
                    let _ = self.send("EDITING OFF");
                }
            }
            Action::SampleEmpty => {
                let _ = self.send("SAMPLE EMPTY");
            }
            Action::Pick(enabled) => {
                self.pick_until = enabled.then(|| Instant::now() + Duration::from_secs(20));
            }
            Action::Save(change) => self.save(*change)?,
            Action::Review(id) => {
                let word = self.request(&format!("REVIEW {id}"))?;
                self.event = Some(Event::Reviewed(id, word));
            }
            Action::Accept(id) => {
                self.send(&format!("ACCEPT {id}"))?;
                self.open(Page::Rules)?;
            }
            Action::Dismiss(id) => self.send(&format!("DISMISS {id}"))?,
            Action::Refresh => {
                self.state.startup = self.login().ok().and_then(|i| i.is_enabled().ok());
                #[cfg(target_os = "linux")]
                self.state.desktop.refresh();
                if self.socket.is_none() {
                    self.load()?;
                }
            }
            Action::Power => match status {
                None => self.start()?,
                Some(s) if s.paused => self.send("RESUME")?,
                Some(_) => self.send("PAUSE")?,
            },
            Action::Stop => self.stop()?,
            Action::Restart => {
                // Validate the profile before stopping a working service.
                // Don't silently resume a session paused from the tray.
                self.load()?;
                let current = self
                    .socket
                    .as_deref()
                    .and_then(query_status)
                    .ok_or_else(|| text::service_unresponsive())?;
                if !current.paused {
                    self.stop()?;
                    self.state.set_status(None);
                    self.state.starting = false;
                    self.start()?;
                }
            }
            #[cfg(target_os = "macos")]
            Action::Quit => {
                if self.service.running() {
                    self.stop()?;
                }
            }
            Action::Auto => {
                if let Some(s) = status {
                    self.send(if s.auto { "AUTO OFF" } else { "AUTO ON" })?;
                }
            }
            Action::ShortWords(enabled) => {
                if status.and_then(|s| s.short_words).is_some() {
                    self.send(if enabled {
                        "SHORT-WORDS ON"
                    } else {
                        "SHORT-WORDS OFF"
                    })?;
                }
            }
            Action::Cycle => {
                if let Some(cycle) = status.and_then(|s| s.cycle) {
                    self.send(if cycle { "CYCLE OFF" } else { "CYCLE ON" })?;
                }
            }
            Action::Hotkey(key) => self.send(&format!("HOTKEY {}", key.name()))?,
            Action::CaseKey(key) => self.send(&format!("CASEKEY {}", key.name()))?,
            Action::Language(language) => {
                if let Some(status) = status {
                    if status.language.is_none() {
                        return Err(text::language_upgrade().into());
                    }
                    self.send(&format!("LANGUAGE {}", language.code()))?;
                } else {
                    kbd53_config::set_language(self.config.as_deref(), language)?;
                }
                // Apply the resolved language when STATUS arrives below.
                self.state.saved.language = language;
            }
            Action::Startup => {
                let entry = self.login()?;
                if self.state.startup == Some(true) {
                    entry.disable()
                } else {
                    entry.enable()
                }
                .map_err(|e| e.to_string())?;
                self.state.startup = Some(entry.is_enabled().map_err(|e| e.to_string())?);
            }
            Action::Doctor => return system::doctor(self.config.as_deref()).map(Some),
            #[cfg(target_os = "linux")]
            Action::Extension => {
                let message = system::command(&["extension"], self.config.as_deref())?;
                self.state.desktop.refresh();
                return Ok(Some(message));
            }
            #[cfg(target_os = "linux")]
            Action::Configure => system::configure(self.config.as_deref())?,
        }
        Ok(None)
    }

    // Poll only during an explicit, time-limited picker session. No record
    // of visited apps and no return of focus to Settings on a match.
    fn pick_app(&mut self) -> Result<(), String> {
        let Some(deadline) = self.pick_until.take() else {
            return Ok(());
        };
        if Instant::now() >= deadline {
            return Ok(());
        }
        let reply = self.request("ACTIVEAPP")?;
        let id = reply
            .strip_prefix("id=")
            .ok_or_else(|| text::update_service())?;
        if !kbd53_config::AppsConfig::usable_id(id) || kbd53_config::AppsConfig::is_settings(id) {
            self.pick_until = Some(deadline);
        } else {
            self.event = Some(Event::Picked(id.to_owned()));
        }
        Ok(())
    }

    fn process(&mut self, action: Option<Action>) -> Result<Option<String>, String> {
        #[cfg(target_os = "macos")]
        if matches!(action, Some(Action::Quit)) {
            return self.action(Action::Quit);
        }
        let opened_layouts = matches!(action, Some(Action::Open(Page::Layouts)));
        let trigger = match &action {
            Some(Action::Refresh) => layouts::Trigger::Refresh,
            #[cfg(target_os = "macos")]
            Some(Action::LayoutChanged) => layouts::Trigger::Active,
            _ => layouts::Trigger::Idle,
        };
        let refresh = matches!(
            action,
            Some(Action::Refresh | Action::Doctor | Action::Restart)
        ) || self.state.status.is_none();
        let result = action.map(|a| self.action(a)).unwrap_or(Ok(None));
        if self.editing {
            // Refresh the short-lived guard with the existing status poll.
            // Older services ignore this command.
            let _ = self.send("EDITING ON");
        }
        let picked = self.pick_app();
        self.state.picking = self.pick_until.is_some();
        let recheck = refresh
            || self
                .state
                .status
                .as_ref()
                .is_some_and(|s| s.layouts_changed);
        let status = self.socket.as_deref().and_then(|socket| {
            // Ask the daemon to check its snapshot before reading the hint.
            let failed = recheck
                && ipc::send(socket, "LAYOUTS").is_ok_and(|reply| reply.starts_with("ERR "));
            Status::parse_with_probe(&ipc::send(socket, "STATUS").ok()?, failed)
        });
        self.state.set_status(status);
        if let Some(watch) = &mut self.layouts_page {
            let status = self.state.status.as_ref();
            if !opened_layouts || watch.service_changed(status) {
                watch.poll(
                    trigger,
                    status.and(self.socket.as_deref()),
                    status,
                    &mut self.event,
                );
            }
        }
        if let Some(exit) = self.service.finished() {
            self.state.starting = false;
            exit?;
        }
        #[cfg(target_os = "macos")]
        {
            let ready = self.state.desktop.ready();
            self.state.desktop.refresh();
            if !ready && self.state.desktop.ready() && self.socket.is_some() {
                self.start()?;
            } else if ready && !self.state.desktop.ready() && self.service.running() {
                self.stop()?;
                self.state.set_status(None);
            }
        }
        let message = result?;
        picked?;
        Ok(message)
    }
}

impl Action {
    pub fn changes_state(&self) -> bool {
        match self {
            Self::Refresh
            | Self::Status
            | Self::LayoutsClosed
            | Self::Pick(false)
            | Self::Editing(_)
            | Self::SampleEmpty => false,
            #[cfg(target_os = "macos")]
            Self::LayoutChanged => false,
            _ => true,
        }
    }
}

fn query_status(socket: &Path) -> Option<Status> {
    Status::parse(&ipc::send(socket, "STATUS").ok()?)
}

// Changing the interface language affects every thread in this process.
#[cfg(test)]
pub(crate) fn isolated_language_test(name: &str, run: impl FnOnce()) {
    const CHILD: &str = "KBD53_UI_LANGUAGE_TEST";
    if std::env::var(CHILD).as_deref() == Ok(name) {
        return run();
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name])
        .env(CHILD, name)
        .env("LANGUAGE", "ru")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_is_saved_offline_and_never_reported_saved_on_failure() {
        isolated_language_test(
            "control::tests::language_is_saved_offline_and_never_reported_saved_on_failure",
            || {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("work profile.toml");
                let mut worker = Worker::new(Some(path.clone()));
                // Skip the platform status probe. On a Mac it can start a service.
                for code in [
                    Language::Russian,
                    Language::German,
                    Language::English,
                    Language::System,
                ] {
                    worker.action(Action::Language(code)).unwrap();
                    worker.state.set_status(None);
                    assert_eq!(worker.state.saved.language, code);
                    assert_eq!(
                        kbd53_config::load(Some(&path)).unwrap().general.language,
                        code
                    );
                    let effective = if code.is_system() {
                        Language::Russian
                    } else {
                        code
                    };
                    assert_eq!(kbd53_i18n::current(), effective);
                }

                let good = std::fs::read_to_string(&path).unwrap();
                assert!(!good.contains("language"));
                worker.state.status = Status::parse(
                    "OK paused=false layout=None app=None events=1 auto=true corrections=0 hotkey=off panel=false",
                );
                let error = worker
                    .action(Action::Language(Language::German))
                    .unwrap_err();
                assert_eq!(error, text::language_upgrade());
                assert_eq!(std::fs::read_to_string(&path).unwrap(), good);

                worker.state.set_status(None);
                let invalid = "language = [";
                std::fs::write(&path, invalid).unwrap();
                assert!(worker.action(Action::Language(Language::German)).is_err());
                assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
                assert_eq!(worker.state.saved.language, Language::System);
                assert_eq!(kbd53_i18n::current(), Language::Russian);
            },
        );
    }

    // On Mac a permission transition may start the integrated service.
    // Use the Linux worker to test the shared failure path with no socket.
    #[cfg(target_os = "linux")]
    #[test]
    fn picker_error_cannot_keep_a_stale_running_status() {
        let mut worker = Worker::new(None);
        worker.state.saved.language = kbd53_i18n::current();
        worker.state.status = Status::parse(
            "OK paused=false layout=None app=None events=1 auto=true corrections=0 hotkey=off panel=false",
        );
        assert!(worker.state.status.is_some());
        assert!(worker.process(Some(Action::Pick(true))).is_err());
        assert!(!worker.state.picking);
        assert!(worker.state.status.is_none());
    }

    #[test]
    fn ignores_arguments_in_window_identifier() {
        let line = r#"OK paused=true layout=Some("ru+mac") app=Some("test auto=true events=10 hotkey=Pause panel=true") events=54 words=2 switches=1 blocked=false auto=false corrections=33 hotkey=DoubleShift can_word=false can_undo=true panel=false cycle_word=true"#;
        let s = Status::parse(line).unwrap();
        assert_eq!(s.layout(), "Russian (Mac)");
        assert_eq!(s.corrections, 33);
        assert!(s.can_undo);
        assert!(s.paused && !s.auto && !s.panel);
        assert_eq!(s.hotkey, Hotkey::DoubleShift);
        assert_eq!(s.cycle, Some(true));
    }

    #[test]
    fn status_consumes_debug_identifiers_before_parsing_flags() {
        let layout = "custom\\\") app=None events=12 auto=false\nде\u{7}\r\t\0";
        let app = Some("editor\\path\") events=3 auto=false hotkey=Pause corrections=5\\");
        let line = format!(
            "OK paused=false layout={layout:?} app={app:?} events=42 words=2 switches=1 \
             blocked=false auto=true corrections=1 hotkey=DoubleShift can_word=true",
            layout = Some(layout),
        );
        let status = Status::parse(&line).unwrap();
        assert_eq!(status.code, layout);
        assert_eq!(status.hotkey, Hotkey::DoubleShift);
        assert!(status.auto);
        assert_eq!(status.corrections, 1);
        // A truncated identifier must never promote embedded flags to status.
        let truncated = line.split_once(" events=42").unwrap().0;
        assert!(Status::parse(truncated).is_none());
        assert!(Status::parse(&line.replace("\") events=42", " events=42")).is_none());
    }

    #[test]
    fn only_known_status_fields_can_change_saved_preferences() {
        let mut worker = Worker::new(None);
        worker.state.saved.language = kbd53_i18n::current();
        let status = |flag: &str| {
            Status::parse(&format!(
                r#"OK paused=true layout=None app=Some("short_words=true") events=7 auto=false corrections=1 hotkey=Pause {flag}"#
            )).unwrap()
        };
        assert!(!worker.state.saved.short_words);
        worker.state.set_status(Some(status(
            "short_words=true case_key=F12 cycle_word=true",
        )));
        assert!(worker.state.saved.short_words);
        assert!(!worker.state.saved.auto);
        for flag in [
            "",
            "short_words=unknown case_key=unknown cycle_word=unknown",
        ] {
            let old = status(flag);
            assert_eq!(old.short_words, None);
            assert_eq!(old.case_key, None);
            assert_eq!(old.cycle, None);
            worker.state.set_status(Some(old));
            // There is no socket. Sending a command would fail the test.
            worker.action(Action::ShortWords(false)).unwrap();
            worker.action(Action::Cycle).unwrap();
        }
        worker.state.set_status(None);
        assert!(worker.state.saved.short_words);
        assert_eq!(worker.state.saved.case_hotkey, Hotkey::F12);
        assert!(worker.state.saved.cycle_word);
        worker.state.set_status(Some(status(
            "short_words=false case_key=off cycle_word=false",
        )));
        assert!(!worker.state.saved.short_words);
        assert_eq!(worker.state.saved.case_hotkey, Hotkey::Off);
        assert!(!worker.state.saved.cycle_word);
    }

    #[test]
    fn reads_shortcuts_offers_and_effective_limits_without_parsing_app_ids_as_controls() {
        let line = r#"OK paused=false layout=Some("com.apple.keylayout.ABC") app=Some("app_ids=true hint=case-layout offer=6 events=2") events=7 auto=true corrections=1 hotkey=F12 case_key=F15 offer=41 app_ids=false hint=unknown-manual"#;
        let s = Status::parse(line).unwrap();
        assert_eq!(s.layout(), "English");
        assert_eq!(s.case_key, Some(Hotkey::Pause));
        assert_eq!(s.app_ids, Some(false));
        assert_eq!(s.offer, Some(41));
        assert!(s
            .hint()
            .unwrap()
            .starts_with("App not identified. Manual fixes only"));
        let s = Status::parse(
            &line
                .replace("offer=41", "offer=0")
                .replace("unknown-manual", "case-unavailable"),
        )
        .unwrap();
        assert!(s.offer.is_none());
        if cfg!(target_os = "macos") {
            assert_eq!(s.hint(), Some("Try 2× Right Option for case"));
        } else {
            assert_eq!(s.hint(), Some("Choose another case shortcut"));
        }
        assert!(!s.case_available && s.word_available);
    }

    #[test]
    fn double_right_option_is_only_a_mac_case_shortcut() {
        let gesture = Hotkey::DoubleRightOption;
        assert_eq!(gesture.name(), "DoubleRightOption");
        assert_eq!(parse_key(gesture.name(), case_keys(true)), Some(gesture));
        assert_eq!(parse_key(gesture.name(), case_keys(false)), None);
        assert_eq!(parse_key("DoubleShift", case_keys(true)), None);
        let line = "OK paused=false layout=None app=None events=7 auto=true corrections=1 hotkey=DoubleShift case_key=DoubleRightOption";
        let status = Status::parse(line).unwrap();
        assert_eq!(status.hotkey, Hotkey::DoubleShift);
        assert_eq!(
            status.case_key,
            cfg!(target_os = "macos").then_some(gesture)
        );
        assert!(
            Status::parse(&line.replace("hotkey=DoubleShift", "hotkey=DoubleRightOption"))
                .is_none()
        );
    }

    #[test]
    fn a_temporary_desktop_error_does_not_override_an_explicit_service_hint() {
        let legacy =
            "OK paused=false layout=None app=None events=12 auto=true corrections=1 hotkey=F12";
        assert!(
            Status::parse_with_probe(legacy, true)
                .unwrap()
                .layouts_changed
        );
        assert!(
            !Status::parse_with_probe(legacy, false)
                .unwrap()
                .layouts_changed
        );
        for hint in ["none", "ambiguous", "layouts-changed"] {
            for failed in [false, true] {
                let status =
                    Status::parse_with_probe(&format!("{legacy} hint={hint}"), failed).unwrap();
                assert_eq!(status.layouts_changed, hint == "layouts-changed");
                assert_eq!(status.hint().is_some(), hint == "ambiguous");
            }
        }
    }

    #[test]
    fn stale_layouts_request_a_restart_instead_of_a_field_or_shortcut_warning() {
        let line = "OK paused=false layout=None app=None events=12 auto=true corrections=1 hotkey=F12 blocked=true shortcuts=false hint=layouts-changed";
        let s = Status::parse(line).unwrap();
        assert!(s.layouts_changed && !s.restricted && !s.allows_fixes());
        assert_eq!(s.mode_title(), "Restart needed");
        assert!(s.hint().is_none());
        let paused = Status::parse(&line.replace("paused=false", "paused=true")).unwrap();
        assert!(paused.layouts_changed && !paused.allows_fixes());
        assert_eq!(paused.mode_title(), "Paused");
        let resumed = Status::parse(&line.replace(
            "blocked=true shortcuts=false hint=layouts-changed",
            "hint=none",
        ))
        .unwrap();
        assert!(!resumed.layouts_changed && resumed.allows_fixes());
    }

    #[test]
    fn headline_follows_the_current_field_without_changing_the_global_toggle() {
        let parse = |paused, flags| {
            Status::parse(&format!(
            r#"OK paused={paused} layout=Some("us") app=Some("editor") events=7 auto=true corrections=0 hotkey=Pause {flags}"#
        )).unwrap()
        };
        let global = parse(false, "mode=global blocked=false shortcuts=true");
        assert_eq!(global.mode_title(), "Automatic");
        assert!(global.allows_fixes());
        let manual = parse(
            false,
            "mode=manual blocked=false shortcuts=true hint=app-manual",
        );
        assert_eq!(manual.mode_title(), "Manual only");
        assert!(manual.auto && manual.allows_fixes());
        let off = parse(false, "mode=off blocked=true shortcuts=false hint=app-off");
        assert_eq!(off.mode_title(), "Disabled here");
        assert!(!off.allows_fixes() && !off.restricted);
        let paused = parse(
            true,
            "mode=global blocked=true shortcuts=false hint=case-layout",
        );
        assert_eq!(paused.mode_title(), "Paused");
        assert_eq!(paused.hint(), None);
        assert!(!paused.allows_fixes() && !paused.restricted);
        for flags in ["hint=restricted", "blocked=true", "shortcuts=false"] {
            let restricted = parse(false, flags);
            assert_eq!(restricted.mode_title(), "Restricted input");
            assert_eq!(restricted.hint(), Some("Corrections are unavailable here"));
            assert!(!restricted.allows_fixes() && restricted.word_available);
        }
    }

    #[test]
    fn unavailable_keys_stay_selected_and_recovery_clears_a_stale_warning() {
        let parse = |flags| {
            Status::parse(&format!(
            r#"OK paused=false layout=Some("us") app=Some("word_available=false case_available=false") events=4 auto=false corrections=0 hotkey=F12 case_key=Pause {flags}"#
        )).unwrap()
        };
        let s = parse("hint=word-unavailable word_available=false case_available=true");
        assert_eq!(s.mode_title(), "Manual");
        assert_eq!((s.hotkey, s.case_key), (Hotkey::F12, Some(Hotkey::Pause)));
        assert!(!s.word_available && s.case_available);
        assert_eq!(s.hint(), Some("Choose another word shortcut"));
        let case = parse("word_available=true case_available=false");
        assert!(case.word_available && !case.case_available);
        assert_eq!(
            case.hint(),
            Some(case_shortcut_hint(cfg!(target_os = "macos")))
        );
        let selection = parse("hint=ambiguous word_available=true case_available=false");
        assert_eq!(
            selection.hint(),
            Some("Pick a layout and select text again")
        );
        assert!(!selection.case_available);
        let restored = parse("hint=word-unavailable word_available=true case_available=true");
        assert!(restored.word_available && restored.case_available);
        assert_eq!(restored.hint(), None);
        assert!(parse("").word_available && parse("").case_available);
    }

    #[test]
    fn keeps_language_preference_separate_from_layout_and_resolved_language() {
        let status = |layout: &str, controls: &str| {
            Status::parse(&format!(
                r#"OK paused=false layout=Some("{layout}") app=None events=7 words=2 switches=1 blocked=false auto=true corrections=1 {controls}"#
            ))
            .unwrap()
        };
        let gnome = status(
            "de",
            "hotkey=Pause panel=true cycle_word=false hint=none offer=0 case_key=F12 app_ids=true memory=system language=auto lang=en",
        );
        assert_eq!(gnome.language, Some(Language::System));
        assert_eq!(gnome.resolved_language, Some(Language::English));
        assert_eq!(gnome.layout(), "German");
        assert_eq!(gnome.hotkey, Hotkey::Pause);
        assert_eq!(gnome.case_key, Some(Hotkey::F12));
        assert_eq!(gnome.memory, LayoutMemory::SystemManaged);
        assert!(gnome.panel && gnome.supports_rules && gnome.hint().is_none());

        let mac = status(
            "com.apple.keylayout.Russian",
            "hotkey=F15 case_key=off memory=on language=en lang=en",
        );
        assert_eq!(mac.language, Some(Language::English));
        assert_eq!(mac.layout(), "Russian");
        assert_eq!(mac.hotkey, Hotkey::Pause);
        assert_eq!(mac.case_key, Some(Hotkey::Off));
        assert_eq!(mac.memory, LayoutMemory::Available);

        let x11 = status(
            "gb",
            "hotkey=F12 case_key=Pause memory=off language=ru lang=ru",
        );
        assert_eq!(x11.language, Some(Language::Russian));
        assert_eq!(x11.layout(), "English (UK)");
        assert_eq!(x11.hotkey, Hotkey::F12);
        assert_eq!(x11.case_key, Some(Hotkey::Pause));
        assert_eq!(x11.memory, LayoutMemory::Available);
    }

    #[test]
    fn follows_service_language_until_disconnect() {
        isolated_language_test(
            "control::tests::follows_service_language_until_disconnect",
            || {
                let prefix = r#"OK paused=false layout=Some("us") app=Some("language=en lang=en") events=7 auto=true corrections=1 hotkey=Pause hint=shorter-selection"#;
                let reply = |fields: &str| Status::parse(&format!("{prefix} {fields}")).unwrap();
                let mut state = State::default();
                Language::System.apply();
                let first = reply("language=auto lang=en");
                assert_eq!(kbd53_i18n::current(), Language::Russian);
                state.set_status(Some(first));
                assert_eq!(state.saved.language, Language::System);
                assert_eq!(kbd53_i18n::current(), Language::English);
                assert_eq!(
                    state.status.as_ref().unwrap().hint(),
                    Some("Select less text")
                );

                let before = state.clone();
                state.set_status(Some(reply("language=auto lang=de")));
                assert!(state != before);
                assert_eq!(state.saved.language, Language::System);
                assert_eq!(kbd53_i18n::current(), Language::German);
                state.set_status(None);
                assert_eq!(kbd53_i18n::current(), Language::Russian);
                assert_eq!(
                    before.status.unwrap().hint(),
                    Some("Выделите меньше текста")
                );

                for fields in [
                    "",
                    "language=auto",
                    "language=auto lang=auto",
                    "language=auto lang=invalid",
                ] {
                    state.set_status(Some(reply(fields)));
                    assert_eq!(kbd53_i18n::current(), Language::Russian);
                }
                state.set_status(Some(reply("language=en lang=ru")));
                assert_eq!(state.saved.language, Language::English);
                assert_eq!(kbd53_i18n::current(), Language::English);
                assert_eq!(state.system_language(), Language::Russian);
                state.set_status(Some(reply("language=en lang=en system_lang=de")));
                assert_eq!(state.system_language(), Language::German);
                assert_eq!(kbd53_i18n::current(), Language::English);
                state.set_status(None);
                assert_eq!(state.system_language(), Language::Russian);
                assert_eq!(kbd53_i18n::current(), Language::English);
            },
        );
    }

    #[test]
    fn distinguishes_layout_guidance_from_app_restrictions() {
        let editor = Some("org.example.Editor");
        for (app, hint, phrase) in [
            (editor, "excluded", "Manual fixes off for this layout"),
            (editor, "ambiguous", "Pick a layout and select text again"),
            (editor, "shorter-selection", "Select less text"),
            (
                editor,
                "edit-interrupted",
                "Correction interrupted. Check the text",
            ),
            (
                editor,
                "layout-retained",
                "Couldn’t restore the previous layout",
            ),
            (
                editor,
                "case-layout",
                "Choose the layout for the selected text",
            ),
            (editor, "app-off", "Fixes are disabled in this app"),
            (editor, "app-manual", "Only manual fixes in this app"),
            (
                None,
                "unknown-off",
                "App not identified. Fixes are disabled",
            ),
        ] {
            let reply = format!(
                r#"OK paused=false layout=Some("us") app={app:?} events=7 auto=true corrections=0 hotkey=DoubleShift hint={hint} offer=0 case_key=F12 language=ru lang=ru"#
            );
            let message = Status::parse(&reply).unwrap().hint().unwrap();
            assert_eq!(message, phrase, "hint={hint}");
        }
    }

    #[test]
    fn supports_older_daemon_and_handles_malformed_reply() {
        let line = "OK paused=false layout=None app=None events=1 auto=true corrections=0 hotkey=off panel=false";
        let s = Status::parse(line).unwrap();
        assert_eq!((s.cycle, s.hotkey), (None, Hotkey::Off));
        assert_eq!((s.case_key, s.language), (None, None));
        assert_eq!(s.memory, LayoutMemory::Unavailable);
        assert!(!s.supports_rules);
        assert!(s.allows_fixes() && s.word_available && s.case_available);
        assert!(!s.can_undo);
        assert_eq!(s.layout(), "Unknown layout");
        assert!(Status::parse("ERR no service").is_none());
        assert!(Status::parse(&line.replace("off", "Ctrl")).is_none());
    }
}
