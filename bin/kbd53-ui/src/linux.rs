use std::env;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use kbd53_i18n::{io_error, text};
use kbd53_linux::layout::gnome;

use crate::control::State;

#[derive(Default)]
pub struct Service(Option<Child>);

fn sibling(name: &str) -> Result<PathBuf, String> {
    env::current_exe()
        .map(|p| p.with_file_name(name))
        .map_err(|e| text::program_location(io_error(&e)))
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
            return Err(text::service_already_running().into());
        }
        self.0 = Some(
            program("kbd53d", config.as_deref())?
                .spawn()
                .map_err(|e| text::program_start(io_error(&e), "kbd53d"))?,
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
                Some(Err(io_error(&error)))
            }
        }
    }
}

pub fn command(args: &[&str], config: Option<&Path>) -> Result<String, String> {
    let output = program("kbd53", config)?
        .args(args)
        .output()
        .map_err(|e| text::program_start(io_error(&e), "kbd53"))?;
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

fn configure_command(
    terminal: &str,
    option: &str,
    config: Option<&Path>,
) -> Result<Command, String> {
    // A terminal can open in a different working directory. Keep the profile
    // as one OS argument, including spaces and non-UTF-8 path components.
    let path = config
        .map(std::path::absolute)
        .transpose()
        .map_err(|e| io_error(&e))?;
    let cli = program("kbd53", path.as_deref())?;
    let mut command = Command::new(terminal);
    command
        .arg(option)
        .arg(cli.get_program())
        .args(cli.get_args())
        .args(["configure", "--wait"]);
    Ok(command)
}

pub fn configure(config: Option<&Path>) -> Result<(), String> {
    for (terminal, option) in [
        ("x-terminal-emulator", "-e"),
        ("gnome-terminal", "--"),
        ("konsole", "-e"),
        ("xterm", "-e"),
    ] {
        if let Ok(mut child) = configure_command(terminal, option, config)?.spawn() {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }
    }
    Err(text::setup_terminal().into())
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
            Self::CheckLayout => text::extension_required_version(),
            Self::MultipleSources => text::extension_required_count(),
        }
    }

    pub fn instructions(self, running: bool) -> String {
        let next = if running {
            text::extension_before_restart()
        } else {
            text::extension_before_start()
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
            Some(text::extension_add_layouts())
        } else if let Some(reason) = self.extension_reason {
            Some(reason.message())
        } else if self.x11 {
            Some(text::password_x11())
        } else if self.gnome && self.extension {
            state
                .status
                .as_ref()
                .filter(|s| !s.panel)
                .map(|_| text::password_restart())
        } else if self.gnome {
            Some(text::password_no_extension())
        } else {
            Some(text::password_unknown())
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

// Wayland can expose a desktop preference to the title bar without passing
// it to winit. Use the existing session thread. A missing portal is harmless.
fn watch_appearance(bus: &Connection, ctx: egui::Context) {
    use dbus::arg::{prop_cast, PropMap, Variant};
    use std::collections::HashMap;
    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const SETTINGS: &str = "org.freedesktop.portal.Settings";
    const APPEARANCE: &str = "org.freedesktop.appearance";
    const SCHEME: &str = "color-scheme";

    let rule = MatchRule::new_signal(SETTINGS, "SettingChanged")
        .with_path(PATH)
        .with_sender(PORTAL);
    let listener = ctx.clone();
    let _ = bus.add_match(
        rule,
        move |(namespace, name, value): (String, String, Variant<u32>), _, _| {
            if namespace == APPEARANCE && name == SCHEME {
                update_theme(&listener, value.0);
            }
            true
        },
    );
    let portal = bus.with_proxy(PORTAL, PATH, Duration::from_millis(300));
    // ReadAll works with both versions of the Settings portal.
    if let Ok((settings,)) = portal.method_call::<(HashMap<String, PropMap>,), _, _, _>(
        SETTINGS,
        "ReadAll",
        (vec![APPEARANCE],),
    ) {
        if let Some(value) = settings
            .get(APPEARANCE)
            .and_then(|p| prop_cast::<u32>(p, SCHEME))
        {
            update_theme(&ctx, *value);
        }
    }
}

fn update_theme(ctx: &egui::Context, scheme: u32) {
    ctx.set_theme(match scheme {
        1 => egui::ThemePreference::Dark,
        2 => egui::ThemePreference::Light,
        _ => egui::ThemePreference::System,
    });
    ctx.request_repaint();
}

pub fn match_title_bar(ctx: &egui::Context) {
    let theme = ctx.theme();
    let key = egui::Id::new("title-bar-theme");
    let changed = ctx.data_mut(|d| {
        if d.get_temp(key) == Some(theme) {
            return false;
        }
        d.insert_temp(key, theme);
        true
    });
    if changed {
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(match theme {
            egui::Theme::Light => egui::SystemTheme::Light,
            egui::Theme::Dark => egui::SystemTheme::Dark,
        }));
    }
}

pub fn listen(bus: Connection, ctx: egui::Context) -> std::io::Result<()> {
    let appearance = ctx.clone();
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
        .spawn(move || {
            watch_appearance(&bus, appearance);
            while bus.process(Duration::from_secs(3600)).is_ok() {}
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn terminal_keeps_the_selected_config_in_one_argument() {
        let profile = Path::new(OsStr::from_bytes(b"test profiles/a b \xff.toml"));
        let path = std::env::current_dir().unwrap().join(profile);
        let cli = sibling("kbd53").unwrap();
        let command = configure_command("gnome-terminal", "--", Some(profile)).unwrap();
        assert_eq!(command.get_program(), "gnome-terminal");
        assert!(command.get_args().eq([
            OsStr::new("--"),
            cli.as_os_str(),
            OsStr::new("--config"),
            path.as_os_str(),
            OsStr::new("configure"),
            OsStr::new("--wait"),
        ]));
        let default = configure_command("xterm", "-e", None).unwrap();
        assert!(default.get_args().eq([
            OsStr::new("-e"),
            cli.as_os_str(),
            OsStr::new("configure"),
            OsStr::new("--wait"),
        ]));
    }
}
