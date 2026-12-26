use std::path::PathBuf;
use std::process::ExitCode;
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

use clap::Parser;
#[cfg(target_os = "linux")]
use kbd53_app::{ipc, pipeline::run_daemon, singleton, Dependencies};
use kbd53_i18n::tr;
#[cfg(target_os = "linux")]
use kbd53_linux::{layout, EvdevReader, UinputInjector};
#[cfg(target_os = "linux")]
use kbd53_platform::PlatformError;
#[cfg(target_os = "linux")]
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(version, about = tr("Исправление слов, набранных в другой раскладке", "Correct words typed in the wrong keyboard layout"))]
struct Args {
    #[arg(long, help = tr("Файл настроек (по умолчанию ~/.config/kbd53/config.toml).", "Configuration file (default ~/.config/kbd53/config.toml)."))]
    config: Option<PathBuf>,
    #[arg(long, help = tr("При входе в сеанс дождаться готовности рабочего стола.", "Wait for the desktop at login."))]
    autostart: bool,
}

fn main() -> ExitCode {
    kbd53_config::init_language();
    if let Err(error) = start(Args::parse()) {
        eprintln!(
            "kbd53d: {error}\n{}",
            tr(
                "Диагностика — kbd53 doctor",
                "Run kbd53 doctor for diagnostics."
            )
        );
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(target_os = "linux")]
fn start(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let _instance = singleton::acquire(&singleton::default_lock_path())?;
    let cfg = kbd53_config::load(args.config.as_deref())?;
    cfg.general.language.apply();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(&cfg.general.log_level)),
        )
        .compact()
        .init();
    let desktop = connect_desktop(args.autostart)?;
    tracing::info!(method = desktop.method, "desktop integration");
    let deps = Dependencies {
        dictionary_dirs: kbd53_app::dictionary::default_dirs(),
        input: Box::new(EvdevReader::open_all()?),
        injector: Box::new(UinputInjector::open()?),
        layout: desktop.layout,
        window: desktop.window,
        config_path: args.config,
        socket_path: ipc::socket_path(&cfg),
        version: env!("CARGO_PKG_VERSION"),
        layout_toggle_keys: desktop.toggle_keys,
    };
    run_daemon(deps, cfg)?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn connect_desktop(autostart: bool) -> Result<layout::Desktop, PlatformError> {
    if !autostart {
        return layout::create();
    }
    // At login the XDG entry can run before Shell has finished enabling
    // extensions. Give the panel a chance to appear before choosing IBus.
    let start = Instant::now();
    loop {
        let desktop = layout::create();
        let ready = match &desktop {
            Ok(d) if d.method == "GNOME shortcut + IBus" => {
                start.elapsed() >= Duration::from_secs(3)
            }
            Ok(d) => d.layout.current().is_ok(),
            Err(PlatformError::Unsupported(_)) => true,
            Err(_) => false,
        };
        if ready || start.elapsed() >= Duration::from_secs(12) {
            return desktop;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

// On macOS keep the menu, event tap and permissions in one app process.
#[cfg(target_os = "macos")]
fn start(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::process::CommandExt;
    let ui = std::env::current_exe()?.with_file_name("kbd53-ui");
    let mut launch = std::process::Command::new(ui);
    if args.autostart {
        launch.arg("--autostart");
    }
    if let Some(path) = args.config {
        launch.arg("--config").arg(path);
    }
    Err(launch.exec().into())
}
