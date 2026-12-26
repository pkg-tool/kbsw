#[cfg(target_os = "linux")]
mod extension;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use kbd53_app::ipc;
#[cfg(target_os = "linux")]
use kbd53_app::setup;
use kbd53_i18n::{tr, tr_format};
#[cfg(target_os = "linux")]
use kbd53_linux::XdgAutoLaunch as LoginItem;
#[cfg(target_os = "macos")]
use kbd53_macos::autolaunch::LoginItem;
use kbd53_platform::AutoLaunch;

#[derive(Parser)]
#[command(version, about = tr("Исправление раскладки клавиатуры", "Correct text typed in the wrong keyboard layout"))]
struct Cli {
    #[arg(help = tr("Файл настроек (по умолчанию ~/.config/kbd53/config.toml).", "Service configuration file (default ~/.config/kbd53/config.toml)."))]
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[arg(help = tr("Путь к сокету работающего kbd53d.", "Socket of the running service."))]
    #[arg(long, global = true)]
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
    #[command(about = tr("Раскладка, приложение и состояние свитчера.", "Show the layout, application and service status."))]
    Status,
    #[command(about = tr("Исправить выделение или последнее слово у курсора.", "Correct the selection or the last word at the caret."))]
    Word,
    #[command(about = tr("Сменить регистр выделения без переключения раскладки.", "Change the case of the selection without switching layouts."))]
    Case,
    #[cfg_attr(target_os = "macos", command(about = tr("Клавиша смены регистра выделения — DoubleRightOption, F12, F15 или off.", "Set the case shortcut to DoubleRightOption, F12, F15 or off.")))]
    #[cfg_attr(not(target_os = "macos"), command(about = tr("Клавиша смены регистра выделения — F12, Pause или off.", "Set the case shortcut to F12, Pause or off.")))]
    CaseKey { key: String },
    #[command(about = tr("Перевести набранную фразу в подходящую раскладку.", "Correct a recently typed phrase."))]
    Convert,
    #[command(about = tr("Вернуть последнее исправление до следующего ввода.", "Undo the last correction before you type again."))]
    Undo,
    #[command(about = tr("Клавиша исправления — Pause (F15 на Mac), F12, DoubleShift или off.", "Set the correction shortcut to Pause (F15 on Mac), F12, DoubleShift or off."))]
    Hotkey { key: String },
    #[command(about = tr("Включить или выключить автоисправление. Ручной режим остаётся доступен.", "Turn automatic correction on or off. Manual correction stays available."))]
    Auto { mode: Toggle },
    #[command(about = tr("Переключать раскладки по кругу при повторном исправлении слова.", "Cycle through layouts each time you correct the same word."))]
    Cycle { mode: Toggle },
    #[command(about = tr("Приостановить обработку ввода и забыть набранное.", "Pause input processing and forget recent typing."))]
    Pause,
    #[command(about = tr("Продолжить обработку ввода.", "Resume input processing."))]
    Resume,
    #[command(about = tr("Перечитать настройки и словари.", "Reload settings and dictionaries."))]
    Reload,
    #[command(about = tr("Язык интерфейса и меню (auto, ru или en).", "Set the language for Settings and menus to auto, ru or en."))]
    Language {
        #[arg(value_parser = ["auto", "en", "ru"])]
        language: String,
    },
    #[command(about = tr("Версия работающего kbd53d.", "Show the version of the running service."))]
    Version,
    #[command(about = tr("Список раскладок с номерами.", "List layout IDs and names."))]
    Layouts,
    #[command(about = tr("Переключиться на раскладку с указанным номером.", "Select a layout by its numeric ID."))]
    Switch { id: u32 },
    #[command(about = tr("Остановить kbd53d.", "Stop the service."))]
    Quit,
    #[command(about = tr("Проверить доступ к устройствам, раскладки и словари.", "Check permissions, layouts and dictionaries."))]
    Doctor,
    #[command(about = tr("Открыть настройку доступа к клавиатуре.", "Set up keyboard access."))]
    Configure {
        #[arg(help = tr("Оставить терминал открытым для чтения инструкций.", "Keep the terminal open to read instructions."))]
        #[arg(long)]
        wait: bool,
    },
    #[command(about = tr("Включить расширение kbd53 для GNOME или изменить его состояние.", "Set up or manage the kbd53 GNOME extension."))]
    #[cfg(target_os = "linux")]
    Extension {
        #[arg(help = tr("Проверить, отвечает ли расширение, без установки и изменения настроек.", "Check whether the extension responds without making any changes."))]
        #[arg(long, conflicts_with = "disable")]
        status: bool,
        #[arg(help = tr("Отключить расширение и удалить только установленную kbd53 пользовательскую копию.", "Disable the extension and remove the user copy installed by kbd53."))]
        #[arg(long)]
        disable: bool,
    },
    #[command(about = tr("Управлять запуском kbd53d при входе в сеанс.", "Manage automatic startup at login."))]
    Autostart {
        #[arg(default_value = "status")]
        mode: Startup,
    },
}

fn main() -> ExitCode {
    #[cfg(target_os = "macos")]
    kbd53_i18n::use_system_languages(&kbd53_macos::desktop::preferred_languages());
    // Resolve CLI help before clap renders the subcommands.
    kbd53_config::init_language();
    let cli = Cli::parse();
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
        println!(
            "{}",
            tr(
                "Нажмите Enter, чтобы закрыть окно.",
                "Press Enter to close this window."
            )
        );
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    result
}

fn run(cli: Cli) -> Result<bool, Box<dyn std::error::Error>> {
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
                println!(
                    "{}",
                    tr(
                        "Автозапуск обновлён для текущей установки kbd53.",
                        "Updated login startup for this installation of kbd53."
                    )
                );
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
            println!(
                "{}",
                tr(
                    "Конфигурация kbd53 корректна. Разрешения проверяются в окне приложения.",
                    "The kbd53 configuration is valid. Check permissions in the app."
                )
            );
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
                    println!(
                        "{}",
                        tr_format!(
                            "Не удалось получить раскладки macOS — {error}.",
                            "Could not read the macOS keyboard layouts. {error}"
                        )
                    );
                    false
                }
            };
            let daemon_ok = match ipc::send(&socket, "LAYOUTS") {
                Ok(reply) => {
                    if let Some(names) = reply.strip_prefix("OK ") {
                        println!(
                            "{}",
                            tr_format!(
                                "Служба отвечает ({}). Доступные источники ввода — {names}",
                                "Service online ({}). Available input sources — {names}",
                                socket.display()
                            )
                        );
                        true
                    } else {
                        println!(
                            "{}",
                            tr_format!(
                                "Служба ответила ошибкой ({}): {reply}",
                                "Service error ({}) — {reply}",
                                socket.display()
                            )
                        );
                        false
                    }
                }
                Err(error) => {
                    println!("{}",tr_format!("Служба не отвечает ({}): {error}. Откройте kbd53.app и проверьте разрешения «Универсальный доступ» и «Мониторинг ввода».", "Service unavailable ({}) — {error}. Open kbd53.app and check Accessibility and Input Monitoring permissions.",
                        socket.display()
                    ));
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
        tr_format!(
            "Нет ответа от kbd53d ({}). Откройте kbd53 и запустите службу. {e}",
            "No response from kbd53d ({}). Open kbd53 and start the service. {e}",
            socket.display()
        )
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
        (true, true) => tr(
            "После повторного входа откройте kbd53 в меню приложений и нажмите «Запустить».",
            "After signing back in, open kbd53 in the app launcher and click Start.",
        )
        .into(),
        (true, false) => tr_format!(
            "После повторного входа откройте {} и нажмите «Запустить».",
            "After signing back in, open {} and click Start.",
            ui.display()
        ),
        (false, true) => tr(
            "Откройте kbd53 в меню приложений и нажмите «Запустить».",
            "Open kbd53 in the app launcher and click Start.",
        )
        .into(),
        (false, false) => tr_format!(
            "Откройте {} и нажмите «Запустить».",
            "Open {} and click Start.",
            ui.display()
        ),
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
