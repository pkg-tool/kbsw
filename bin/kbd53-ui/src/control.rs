//! Keep all service calls off the window thread. On macOS the service
//! synchronously visits the AppKit main queue to query the focused window.
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use eframe::egui;
use kbd53_app::ipc;
use kbd53_config::{Config, GeneralConfig, Hotkey};
#[cfg(target_os = "linux")]
use kbd53_linux::XdgAutoLaunch as LoginItem;
#[cfg(target_os = "macos")]
use kbd53_macos::autolaunch::LoginItem;
use kbd53_platform::AutoLaunch;

use crate::system::{self, Desktop, Service};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Refresh,
    Status,
    Power,
    Stop,
    Auto,
    Cycle,
    Hotkey(Hotkey),
    Startup,
    Doctor,
    #[cfg(target_os = "linux")]
    Extension,
    #[cfg(target_os = "linux")]
    Configure,
    #[cfg(target_os = "macos")]
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub paused: bool,
    pub auto: bool,
    pub cycle: Option<bool>,
    pub hotkey: Hotkey,
    pub code: String,
    pub corrections: u64,
    pub panel: bool,
}

impl Status {
    // STATUS contains a debug-quoted application identifier. Only decode the
    // fixed prefix and the final counters, never treat the identifier as flags.
    fn parse(reply: &str) -> Option<Self> {
        let (paused, rest) = reply.strip_prefix("OK paused=")?.split_once(" layout=")?;
        let (code, rest) = rest.split_once(" app=")?;
        let (_, flags) = rest.rsplit_once(" events=")?;
        let field = |key| {
            flags.split_ascii_whitespace().find_map(|pair| {
                let (name, value) = pair.split_once('=')?;
                (name == key).then_some(value)
            })
        };
        let code = code
            .strip_prefix("Some(\"")
            .and_then(|s| s.strip_suffix("\")"))
            .unwrap_or("");
        Some(Self {
            paused: paused.parse().ok()?,
            auto: field("auto")?.parse().ok()?,
            cycle: field("cycle_word").and_then(|v| v.parse().ok()),
            hotkey: match field("hotkey")? {
                "DoubleShift" => Hotkey::DoubleShift,
                "F12" => Hotkey::F12,
                "Pause" | "F15" => Hotkey::Pause,
                "off" => Hotkey::Off,
                _ => return None,
            },
            corrections: field("corrections")?.parse().ok()?,
            code: code.to_owned(),
            panel: field("panel") == Some("true"),
        })
    }

    pub fn layout(&self) -> &str {
        match self.code.as_str() {
            "us" => "Английская",
            "gb" => "Английская (UK)",
            "ru" => "Русская",
            "ru+mac" => "Русская (Mac)",
            "" => "Раскладка неизвестна",
            other => other,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct State {
    pub status: Option<Status>,
    pub saved: GeneralConfig,
    pub starting: bool,
    pub startup: Option<bool>,
    pub desktop: Desktop,
}

pub struct Update {
    pub state: State,
    pub message: Option<String>,
    pub completed: bool,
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
                    let message = worker.process(action).unwrap_or_else(Some);
                    #[cfg(target_os = "macos")]
                    if action == Some(Action::Quit) {
                        system::quit();
                        break;
                    }
                    let completed = action.is_some_and(Action::changes_state);
                    let state = &worker.state;
                    if previous.as_ref() != Some(state) || completed || message.is_some() {
                        system::update_menu(state, message.is_some());
                        previous = Some(state.clone());
                        let update = Update {
                            state: state.clone(),
                            message,
                            completed,
                        };
                        if reports.send(update).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                    let interval = if state.starting { 160 } else { 2000 };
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
}

impl Worker {
    fn new(config: Option<PathBuf>) -> Self {
        Self {
            config,
            socket: None,
            state: State::default(),
            service: Service::default(),
        }
    }

    fn login(&self) -> Result<LoginItem, String> {
        LoginItem::new()
            .and_then(|i| i.with_config(self.config.as_deref()))
            .map_err(|e| e.to_string())
    }

    fn load(&mut self) -> Result<Config, String> {
        let settings = kbd53_config::load(self.config.as_deref()).map_err(|e| e.to_string())?;
        self.socket = Some(ipc::socket_path(&settings));
        self.state.saved = settings.general.clone();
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

    fn send(&self, line: &str) -> Result<(), String> {
        let socket = self.socket.as_deref().ok_or("Служба недоступна")?;
        let reply = ipc::send(socket, line).map_err(|e| e.to_string())?;
        reply.strip_prefix("OK ").map(|_| ()).ok_or(reply)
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
                return Err(
                    "Служба ещё завершает работу. Повторите через несколько секунд.".into(),
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn action(&mut self, action: Action) -> Result<Option<String>, String> {
        let status = self.state.status.as_ref();
        match action {
            Action::Status => {}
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
            Action::Cycle => {
                if let Some(cycle) = status.and_then(|s| s.cycle) {
                    self.send(if cycle { "CYCLE OFF" } else { "CYCLE ON" })?;
                }
            }
            Action::Hotkey(key) => self.send(&format!("HOTKEY {}", key.name()))?,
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
                let message = system::command(&["extension"], None)?;
                self.state.desktop.refresh();
                return Ok(Some(message));
            }
            #[cfg(target_os = "linux")]
            Action::Configure => system::configure()?,
        }
        Ok(None)
    }

    fn process(&mut self, action: Option<Action>) -> Result<Option<String>, String> {
        let result = action.map(|a| self.action(a)).unwrap_or(Ok(None));
        #[cfg(target_os = "macos")]
        if action == Some(Action::Quit) {
            return result;
        }
        self.state.status = self.socket.as_deref().and_then(status);
        if let Some(s) = &self.state.status {
            self.state.starting = false;
            self.state.saved.hotkey = s.hotkey;
            self.state.saved.auto = s.auto;
            self.state.saved.cycle_word = s.cycle.unwrap_or_default();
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
                self.state.status = None;
            }
        }
        result
    }
}

impl Action {
    pub fn changes_state(self) -> bool {
        !matches!(self, Self::Refresh | Self::Status)
    }
}

fn status(socket: &Path) -> Option<Status> {
    Status::parse(&ipc::send(socket, "STATUS").ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_arguments_in_window_identifier() {
        let line = r#"OK paused=true layout=Some("ru+mac") app=Some("test auto=true events=10 hotkey=Pause panel=true") events=54 words=2 switches=1 blocked=false auto=false corrections=33 hotkey=DoubleShift can_word=false can_undo=true panel=false cycle_word=true"#;
        let s = Status::parse(line).unwrap();
        assert_eq!(s.layout(), "Русская (Mac)");
        assert_eq!(s.corrections, 33);
        assert!(s.paused && !s.auto && !s.panel);
        assert_eq!(s.hotkey, Hotkey::DoubleShift);
        assert_eq!(s.cycle, Some(true));
    }

    #[test]
    fn supports_older_daemon_and_handles_malformed_reply() {
        let line = "OK paused=false layout=None app=None events=1 auto=true corrections=0 hotkey=off panel=false";
        let s = Status::parse(line).unwrap();
        assert_eq!((s.cycle, s.hotkey), (None, Hotkey::Off));
        assert_eq!(s.layout(), "Раскладка неизвестна");
        assert!(Status::parse("ERR no service").is_none());
        assert!(Status::parse(&line.replace("off", "Ctrl")).is_none());
    }
}
