use std::env;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use kbd53_i18n::tr;
use kbd53_linux::layout::gnome;

use crate::control::State;

#[derive(Default)]
pub struct Service(Option<Child>);

fn sibling(name: &str) -> Result<PathBuf, String> {
    env::current_exe()
        .map(|p| p.with_file_name(name))
        .map_err(|e| e.to_string())
}

fn program(name: &str, config: Option<&Path>) -> Result<Command, String> {
    let mut cmd = Command::new(sibling(name)?);
    if let Some(path) = config {
        cmd.arg("--config").arg(path);
    }
    cmd.stdin(Stdio::null());
    Ok(cmd)
}

impl Service {
    pub fn running(&self) -> bool {
        self.0.is_some()
    }

    pub fn start(
        &mut self,
        config: Option<PathBuf>,
        _: kbd53_config::Config,
    ) -> Result<(), String> {
        if self.running() {
            return Err(tr("Служба уже запущена", "Service is already running").into());
        }
        self.0 = Some(
            program("kbd53d", config.as_deref())?
                .spawn()
                .map_err(|e| e.to_string())?,
        );
        Ok(())
    }

    pub fn finished(&mut self) -> Option<Result<(), String>> {
        let result = self.0.as_mut()?.try_wait();
        match result {
            Ok(None) => None,
            Ok(Some(exit)) => {
                self.0 = None;
                if exit.success() {
                    Some(Ok(()))
                } else {
                    Some(Err(kbd53_app::setup::startup_failure_hint().to_owned()))
                }
            }
            Err(error) => {
                self.0 = None;
                Some(Err(error.to_string()))
            }
        }
    }
}

pub fn command(args: &[&str], config: Option<&Path>) -> Result<String, String> {
    let output = program("kbd53", config)?
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    let text = [output.stdout, output.stderr].concat();
    let message = String::from_utf8_lossy(&text).trim().to_owned();
    if output.status.success() {
        Ok(message)
    } else {
        Err(message)
    }
}

pub fn doctor(config: Option<&Path>) -> Result<String, String> {
    command(&["doctor"], config)
}

pub fn configure() -> Result<(), String> {
    let path = sibling("kbd53")?;
    for (terminal, option) in [
        ("x-terminal-emulator", "-e"),
        ("gnome-terminal", "--"),
        ("konsole", "-e"),
        ("xterm", "-e"),
    ] {
        if let Ok(mut child) = Command::new(terminal)
            .arg(option)
            .arg(&path)
            .args(["configure", "--wait"])
            .spawn()
        {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }
    }
    Err(tr(
        "Откройте терминал и выполните kbd53 configure",
        "Open a terminal and run kbd53 configure",
    )
    .into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ExtensionReason {
    CheckLayout,
    MultipleSources,
}

impl ExtensionReason {
    pub fn for_sources(info: &gnome::SourceInfo) -> Option<Self> {
        info.needs_extension().then_some(if info.total > 2 {
            Self::MultipleSources
        } else {
            Self::CheckLayout
        })
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::CheckLayout => tr(
                "В этой версии GNOME для проверки текущей раскладки нужно расширение.",
                "This version of GNOME needs the extension to check the active layout.",
            ),
            Self::MultipleSources => tr(
                "Если в системе три источника ввода или больше, нужно расширение GNOME.",
                "The GNOME extension is required when three or more input sources are configured.",
            ),
        }
    }

    pub fn instructions(self, running: bool) -> String {
        let next = if running {
            tr(
                "Включите его перед перезапуском службы.",
                "Enable it before restarting the service.",
            )
        } else {
            tr(
                "Включите его перед запуском службы.",
                "Enable it before starting the service.",
            )
        };
        format!("{} {next}", self.message())
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Desktop {
    pub gnome: bool,
    pub extension: bool,
    pub x11: bool,
    pub extension_reason: Option<ExtensionReason>,
    pub missing_layouts: bool,
}

impl Desktop {
    pub fn refresh(&mut self) {
        self.gnome = env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .contains("gnome");
        self.x11 = match env::var("XDG_SESSION_TYPE").as_deref() {
            Ok("x11") => true,
            Ok("wayland") => false,
            _ => env::var_os("DISPLAY").is_some() && env::var_os("WAYLAND_DISPLAY").is_none(),
        };
        // The layout list is still available when the service cannot start.
        // Query it on the worker, only when opening or returning to Settings.
        let sources = (self.gnome && !self.x11)
            .then(gnome::source_info)
            .and_then(Result::ok);
        self.extension = self.gnome
            && sources
                .as_ref()
                .map_or_else(gnome::extension_active, |info| info.extension_active);
        self.missing_layouts = sources.as_ref().is_some_and(|s| s.layouts.len() < 2);
        self.extension_reason = sources.as_ref().and_then(ExtensionReason::for_sources);
    }

    pub fn warning(&self, state: &State) -> Option<&'static str> {
        if self.missing_layouts {
            Some(tr(
                "Добавьте две раскладки XKB в «Параметрах» GNOME → «Клавиатура». Затем вернитесь сюда.",
                "Add at least two XKB layouts in GNOME Settings → Keyboard, then return here.",
            ))
        } else if let Some(reason) = self.extension_reason {
            Some(reason.message())
        } else if self.x11 {
            Some(tr(
                "В X11 тип поля неизвестен. Перед вводом пароля включите паузу.",
                "On X11, the field type is unknown. Pause before entering passwords.",
            ))
        } else if self.gnome && self.extension {
            state.status.as_ref().filter(|s| !s.panel).map(|_| {
                tr(
                    "Перезапустите службу для подключения GNOME. Перед вводом пароля включите паузу.",
                    "Restart the service to connect GNOME. Pause before entering passwords.",
                )
            })
        } else if self.gnome {
            Some(tr(
                "Без расширения GNOME смена окна может остаться незамеченной. Перед вводом пароля включите паузу.",
                "Without the GNOME extension, window switches may be missed. Pause before entering passwords.",
            ))
        } else {
            Some(tr(
                "Тип поля неизвестен. Перед вводом пароля или PIN-кода включите паузу.",
                "Field type is unknown. Pause before entering passwords or PIN codes.",
            ))
        }
    }
}

pub fn update_menu(_: &State, _: bool) {
    // Linux panels subscribe to the service independently of the settings UI.
}

use dbus::blocking::{stdintf::org_freedesktop_dbus::RequestNameReply, Connection};
use dbus::channel::{MatchingReceiver, Sender};
use dbus::message::MatchRule;
use eframe::egui;
use std::time::Duration;

const APP_ID: &str = "io.github.kbd53.ui";
const APP_PATH: &str = "/io/github/kbd53/ui";

/// Register the default settings window once per desktop session. The tray
/// can present an existing window by launching kbd53-ui again.
pub fn register() -> Result<Option<Connection>, dbus::Error> {
    let bus = Connection::new_session()?;
    if bus.request_name(APP_ID, false, false, true)? == RequestNameReply::PrimaryOwner {
        return Ok(Some(bus));
    }
    let proxy = bus.with_proxy(APP_ID, APP_PATH, Duration::from_secs(2));
    proxy.method_call::<(), _, _, _>(APP_ID, "Present", ())?;
    Ok(None)
}

pub fn listen(bus: Connection, ctx: egui::Context) -> std::io::Result<()> {
    let rule = MatchRule::new_method_call()
        .with_path(APP_PATH)
        .with_interface(APP_ID)
        .with_member("Present");
    bus.start_receive(
        rule,
        Box::new(move |message, connection| {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
            let _ = connection.send(message.method_return());
            true
        }),
    );
    std::thread::Builder::new()
        .name("kbd53-present".into())
        .spawn(
            move || {
                while bus.process(Duration::from_secs(3600)).is_ok() {}
            },
        )?;
    Ok(())
}
