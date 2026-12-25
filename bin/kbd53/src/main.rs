#[cfg(target_os = "linux")]
mod extension;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use kbd53_app::ipc;
#[cfg(target_os = "linux")]
use kbd53_app::setup;
#[cfg(target_os = "linux")]
use kbd53_linux::XdgAutoLaunch as LoginItem;
#[cfg(target_os = "macos")]
use kbd53_macos::autolaunch::LoginItem;
use kbd53_platform::AutoLaunch;

#[derive(Parser)]
#[command(version, about = "Исправление раскладки клавиатуры")]
struct Cli {
    /// Файл настроек (по умолчанию ~/.config/kbd53/config.toml).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Путь к сокету работающего kbd53d.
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
    /// Раскладка, приложение и состояние свитчера.
    Status,
    /// Исправить выделение или последнее слово у курсора.
    Word,
    /// Перевести набранную фразу в подходящую раскладку.
    Convert,
    /// Вернуть последнее исправление до следующего ввода.
    Undo,
    /// Клавиша исправления — Pause (F15 на Mac), F12, DoubleShift или off.
    Hotkey { key: String },
    /// Включить или выключить автоисправление. Ручной режим остаётся доступен.
    Auto { mode: Toggle },
    /// Переключать раскладки по кругу при повторном исправлении слова.
    Cycle { mode: Toggle },
    /// Приостановить обработку ввода и забыть набранное.
    Pause,
    /// Продолжить обработку ввода.
    Resume,
    /// Перечитать настройки и словари.
    Reload,
    /// Версия работающего kbd53d.
    Version,
    /// Список раскладок с номерами.
    Layouts,
    /// Переключиться на раскладку с указанным номером.
    Switch { id: u32 },
    /// Остановить kbd53d.
    Quit,
    /// Проверить доступ к устройствам, раскладки и словари.
    Doctor,
    /// Открыть настройку доступа к клавиатуре.
    Configure {
        /// Оставить терминал открытым для чтения инструкций.
        #[arg(long)]
        wait: bool,
    },
    /// Включить расширение kbd53 для GNOME или изменить его состояние.
    #[cfg(target_os = "linux")]
    Extension {
        /// Проверить, отвечает ли расширение, без установки и изменения настроек.
        #[arg(long, conflicts_with = "disable")]
        status: bool,
        /// Отключить расширение и удалить только установленную kbd53 пользовательскую копию.
        #[arg(long)]
        disable: bool,
    },
    /// Управлять запуском kbd53d при входе в сеанс.
    Autostart {
        #[arg(default_value = "status")]
        mode: Startup,
    },
}

fn main() -> ExitCode {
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
        println!("Нажмите Enter, чтобы закрыть окно.");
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
            setup::configure_permissions()?;
            if extension::is_gnome() {
                extension::enable()?;
            }
            if LoginItem::new()?.refresh()? {
                println!("Автозапуск обновлён для текущей установки kbd53.");
            }
            let ui = std::env::current_exe()?.with_file_name("kbd53-ui");
            if ui == std::path::Path::new("/usr/bin/kbd53-ui") {
                println!("Откройте kbd53 в меню приложений и нажмите «Запустить».");
            } else {
                println!("Откройте {} и нажмите «Запустить».", ui.display());
            }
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
            println!("Конфигурация kbd53 корректна. Разрешения проверяются в окне приложения.");
            if let Ok(layouts) = ipc::send(&socket, "LAYOUTS") {
                if let Some(names) = layouts.strip_prefix("OK ") {
                    println!("Доступные источники ввода — {names}");
                    return Ok(true);
                }
            }
            println!("Служба не отвечает. Откройте kbd53.app и проверьте разрешения «Универсальный доступ» и «Мониторинг ввода».");
            return Ok(false);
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
        format!(
            "Нет ответа от kbd53d ({}). Откройте kbd53 и запустите службу. {e}",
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
