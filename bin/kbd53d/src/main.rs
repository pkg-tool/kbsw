use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::Parser;
use kbd53_app::{ipc, pipeline::run_daemon, singleton, Dependencies};
use kbd53_linux::{layout, EvdevReader, UinputInjector};
use kbd53_platform::PlatformError;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(version, about = "Исправление слов, набранных в другой раскладке")]
struct Args {
    /// Файл настроек (по умолчанию ~/.config/kbd53/config.toml).
    #[arg(long)]
    config: Option<PathBuf>,
    /// При входе в сеанс дождаться готовности рабочего стола.
    #[arg(long)]
    autostart: bool,
}

fn main() -> ExitCode {
    if let Err(error) = start(Args::parse()) {
        eprintln!("kbd53d: {error}\nДиагностика — kbd53 doctor");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn start(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let _instance = singleton::acquire(&singleton::default_lock_path())?;
    let cfg = kbd53_config::load(args.config.as_deref())?;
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
