#[cfg(target_os = "linux")]
mod extension;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use kbd53_app::ipc;
#[cfg(target_os = "linux")]
use kbd53_app::setup;
use kbd53_i18n::text;
#[cfg(target_os = "linux")]
use kbd53_linux::XdgAutoLaunch as LoginItem;
#[cfg(target_os = "macos")]
use kbd53_macos::autolaunch::LoginItem;
use kbd53_platform::AutoLaunch;

#[derive(Parser)]
#[command(version, about = text::cli_about())]
struct Cli {
    #[arg(help = text::cli_config())]
    #[arg(long, global = true, value_name = text::cli_file_arg())]
    config: Option<PathBuf>,
    #[arg(help = text::cli_socket())]
    #[arg(long, global = true, value_name = text::cli_path_arg())]
    socket: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum Toggle {
    On,
    Off,
}

#[derive(Clone, Copy, ValueEnum)]
enum Startup {
    On,
    Off,
    Status,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(about = text::cli_status())]
    Status,
    #[command(about = text::cli_word())]
    Word,
    #[command(about = text::cli_case())]
    Case,
    #[cfg_attr(target_os = "macos", command(about = text::cli_case_mac()))]
    #[cfg_attr(not(target_os = "macos"), command(about = text::cli_case_linux()))]
    CaseKey {
        #[arg(value_name = text::cli_key_arg())]
        key: String,
    },
    #[command(about = text::cli_phrase())]
    Convert,
    #[command(about = text::cli_undo())]
    Undo,
    #[command(about = text::cli_hotkey())]
    Hotkey {
        #[arg(value_name = text::cli_key_arg())]
        key: String,
    },
    #[command(about = text::cli_auto())]
    Auto {
        #[arg(value_name = text::cli_mode_arg())]
        mode: Toggle,
    },
    #[command(about = text::cli_short_words())]
    ShortWords {
        #[arg(value_name = text::cli_mode_arg())]
        mode: Toggle,
    },
    #[command(about = text::cli_cycle())]
    Cycle {
        #[arg(value_name = text::cli_mode_arg())]
        mode: Toggle,
    },
    #[command(about = text::cli_pause())]
    Pause,
    #[command(about = text::cli_resume())]
    Resume,
    #[command(about = text::cli_reload())]
    Reload,
    #[command(about = text::cli_language())]
    Language {
        #[arg(value_name = text::cli_language_arg(), ignore_case = true)]
        #[arg(value_parser = clap::builder::PossibleValuesParser::new(kbd53_i18n::CODES.iter().copied()))]
        language: String,
    },
    #[command(about = text::cli_version())]
    Version,
    #[command(about = text::cli_layouts())]
    Layouts,
    #[command(about = text::cli_switch())]
    Switch {
        #[arg(value_parser = layout_id)]
        id: u32,
    },
    #[command(about = text::cli_quit())]
    Quit,
    #[command(about = text::cli_doctor())]
    Doctor,
    #[command(about = text::cli_configure())]
    Configure {
        #[arg(help = text::cli_wait())]
        #[arg(long)]
        wait: bool,
    },
    #[command(about = text::cli_extension())]
    #[cfg(target_os = "linux")]
    Extension {
        #[arg(help = text::cli_extension_check())]
        #[arg(long, conflicts_with = "disable")]
        status: bool,
        #[arg(help = text::cli_extension_disable())]
        #[arg(long)]
        disable: bool,
    },
    #[command(about = text::cli_autostart())]
    Autostart {
        #[arg(default_value = "status", value_name = text::cli_mode_arg())]
        mode: Startup,
    },
}

fn layout_id(value: &str) -> Result<u32, String> {
    value.parse().map_err(|_| text::cli_id_range(u32::MAX))
}

fn main() -> ExitCode {
    #[cfg(target_os = "macos")]
    kbd53_i18n::use_system_languages(&kbd53_macos::desktop::preferred_languages());
    // Resolve CLI help before clap renders the subcommands.
    kbd53_config::init_language();
    let cli = kbd53_app::cli::parse::<Cli>();
    let wait = matches!(cli.cmd, Cmd::Configure { wait: true });
    let result = match run(cli) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("kbd53: {error}");
            ExitCode::FAILURE
        }
    };
    if wait {
        println!("{}", text::cli_close());
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    result
}

fn run(cli: Cli) -> Result<bool, Box<dyn std::error::Error>> {
    let changing_language = matches!(cli.cmd, Cmd::Language { .. });
    let line = match cli.cmd {
        #[cfg(target_os = "linux")]
        Cmd::Doctor => return Ok(setup::doctor(&kbd53_config::load(cli.config.as_deref())?)),
        #[cfg(target_os = "linux")]
        Cmd::Configure { .. } => {
            let mut relogin = setup::configure_permissions()?;
            if extension::is_gnome() {
                relogin |= extension::enable()?;
            }
            if LoginItem::new()?.refresh()? {
                println!("{}", text::startup_updated());
            }
            let ui = std::env::current_exe()?.with_file_name("kbd53-ui");
            println!("{}", configure_next_step(&ui, relogin));
            return Ok(true);
        }
        #[cfg(target_os = "linux")]
        Cmd::Extension { status, disable } => {
            if status {
                extension::status();
            } else if disable {
                extension::disable()?;
            } else {
                extension::enable()?;
            }
            return Ok(true);
        }
        #[cfg(target_os = "macos")]
        Cmd::Configure { .. } => {
            use std::os::unix::process::CommandExt;
            let binary = std::env::current_exe()?.with_file_name("kbd53-ui");
            let mut action = std::process::Command::new(binary);
            if let Some(path) = cli.config {
                action.arg("--config").arg(path);
            }
            return Err(action.exec().into());
        }
        #[cfg(target_os = "macos")]
        Cmd::Doctor => {
            let config = kbd53_config::load(cli.config.as_deref())?;
            let socket = cli.socket.unwrap_or_else(|| ipc::socket_path(&config));
            println!("{}", text::mac_configuration_valid());
            // TIS enumeration runs synchronously on the CLI main thread and
            // does not require Input Monitoring or Accessibility permissions.
            let tis_ok = match kbd53_macos::desktop::source_info() {
                Ok(info) => {
                    let sources =
                        kbd53_app::sources::describe(&info.layouts, info.current, &config);
                    println!("{}", kbd53_app::sources::summary(&sources, &config));
                    if let Some(message) = info.setup_hint {
                        println!("{message}");
                    }
                    info.setup_hint.is_none() && info.current.is_some()
                }
                Err(error) => {
                    println!("{}", text::mac_layouts_unavailable(&error));
                    false
                }
            };
            let daemon_ok = match ipc::send(&socket, "LAYOUTS") {
                Ok(reply) => {
                    if let Some(names) = reply.strip_prefix("OK ") {
                        println!("{}", text::mac_service_online(names, socket.display()));
                        true
                    } else {
                        println!("{}", text::mac_service_error(&reply, socket.display()));
                        false
                    }
                }
                Err(error) => {
                    println!(
                        "{}",
                        text::mac_service_unavailable(&error, socket.display())
                    );
                    false
                }
            };
            return Ok(tis_ok && daemon_ok);
        }
        Cmd::Autostart { mode } => {
            let launcher = LoginItem::new()?.with_config(cli.config.as_deref())?;
            match mode {
                Startup::On => launcher.enable()?,
                Startup::Off => launcher.disable()?,
                Startup::Status => {}
            }
            println!("OK {}", if launcher.is_enabled()? { "on" } else { "off" });
            return Ok(true);
        }
        Cmd::Status => "STATUS".into(),
        Cmd::Word => "WORD".into(),
        Cmd::Case => "CASE".into(),
        Cmd::CaseKey { key } => format!("CASEKEY {key}"),
        Cmd::Hotkey { key } => format!("HOTKEY {key}"),
        Cmd::Convert => "CONVERT".into(),
        Cmd::Undo => "UNDO".into(),
        Cmd::Auto { mode: Toggle::On } => "AUTO ON".into(),
        Cmd::Auto { mode: Toggle::Off } => "AUTO OFF".into(),
        Cmd::ShortWords { mode: Toggle::On } => "SHORT-WORDS ON".into(),
        Cmd::ShortWords { mode: Toggle::Off } => "SHORT-WORDS OFF".into(),
        Cmd::Cycle { mode: Toggle::On } => "CYCLE ON".into(),
        Cmd::Cycle { mode: Toggle::Off } => "CYCLE OFF".into(),
        Cmd::Pause => "PAUSE".into(),
        Cmd::Resume => "RESUME".into(),
        Cmd::Reload => "RELOAD".into(),
        Cmd::Language { language } => format!("LANGUAGE {language}"),
        Cmd::Version => "VERSION".into(),
        Cmd::Layouts => "LAYOUTS".into(),
        Cmd::Switch { id } => format!("SWITCH {id}"),
        Cmd::Quit => "QUIT".into(),
    };
    let socket = match cli.socket {
        Some(path) => path,
        None => ipc::socket_path(&kbd53_config::load(cli.config.as_deref())?),
    };
    let result = ipc::send(&socket, &line).map_err(|e| {
        if changing_language {
            text::cli_language_offline(e, socket.display())
        } else {
            text::cli_no_response(e, socket.display())
        }
    })?;
    if result.starts_with("OK ") {
        println!("{result}");
        Ok(true)
    } else {
        eprintln!("{result}");
        Ok(false)
    }
}

#[cfg(target_os = "linux")]
fn configure_next_step(ui: &std::path::Path, relogin: bool) -> String {
    let packaged = ui == std::path::Path::new("/usr/bin/kbd53-ui");
    match (relogin, packaged) {
        (true, true) => text::start_after_login().into(),
        (true, false) => text::start_portable_after_login(ui.display()),
        (false, true) => text::start_from_launcher().into(),
        (false, false) => text::start_portable(ui.display()),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::configure_next_step;
    use std::path::Path;

    #[test]
    fn configure_next_step_requires_relogin_only_when_pending() {
        let deb = Path::new("/usr/bin/kbd53-ui");
        let portable = Path::new("/opt/kbd53/bin/kbd53-ui");

        kbd53_i18n::Language::English.apply();
        assert_eq!(
            configure_next_step(deb, true),
            "After signing back in, open kbd53 in the app launcher and click Start."
        );
        assert_eq!(
            configure_next_step(portable, true),
            "After signing back in, open /opt/kbd53/bin/kbd53-ui and click Start."
        );
        assert_eq!(
            configure_next_step(deb, false),
            "Open kbd53 in the app launcher and click Start."
        );
        assert_eq!(
            configure_next_step(portable, false),
            "Open /opt/kbd53/bin/kbd53-ui and click Start."
        );

        kbd53_i18n::Language::Russian.apply();
        assert!(configure_next_step(deb, true).starts_with("После повторного входа"));
        assert!(configure_next_step(portable, true).contains("/opt/kbd53/bin/kbd53-ui"));
        assert!(configure_next_step(deb, false).starts_with("Откройте kbd53"));
    }
}
