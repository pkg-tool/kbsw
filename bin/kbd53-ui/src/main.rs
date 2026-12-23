mod control;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;
mod view;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use clap::Parser;
use eframe::egui;
use kbd53_config::Hotkey;

use control::{Action, Client, State};

#[derive(Parser)]
#[command(version, about = "Настройки переключателя раскладки kbd53")]
struct Args {
    /// Файл настроек службы.
    #[arg(long)]
    config: Option<PathBuf>,
    /// При входе в систему оставить меню в строке состояния.
    #[cfg(target_os = "macos")]
    #[arg(long)]
    autostart: bool,
}

fn main() -> eframe::Result {
    let args = Args::parse();
    #[cfg(target_os = "macos")]
    if system::running(!args.autostart) {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    let session = if args.config.is_none() {
        match system::register() {
            Ok(Some(bus)) => Some(bus),
            Ok(None) => return Ok(()),
            Err(_) => None, // X11 without a session bus still has a working UI.
        }
    } else {
        None
    };
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../../packaging/kbd53.png"))
        .expect("bundled application icon");
    let viewport = egui::ViewportBuilder::default()
        .with_title("kbd53")
        .with_app_id("io.github.kbd53.ui")
        .with_icon(icon.clone())
        .with_inner_size([516.0, 632.0])
        .with_min_inner_size([456.0, 410.0]);
    #[cfg(target_os = "macos")]
    let hide_on_launch = args.autostart && system::Desktop::permissions_granted();
    #[cfg(target_os = "macos")]
    let viewport = viewport.with_active(!hide_on_launch);
    let options = eframe::NativeOptions {
        viewport,
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(move |builder| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            builder
                .with_activation_policy(ActivationPolicy::Accessory)
                .with_default_menu(false)
                .with_activate_ignoring_other_apps(!hide_on_launch);
        })),
        ..Default::default()
    };
    eframe::run_native(
        "kbd53",
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "linux")]
            if let Some(bus) = session {
                system::listen(bus, cc.egui_ctx.clone())?;
            }
            let client = Client::new(cc.egui_ctx.clone(), args.config)?;
            #[cfg(target_os = "macos")]
            system::install(cc, client.actions.clone())?;
            let logo = cc.egui_ctx.load_texture(
                "kbd53",
                egui::ColorImage::from_rgba_unmultiplied(
                    [icon.width as usize, icon.height as usize],
                    &icon.rgba,
                ),
                egui::TextureOptions::LINEAR,
            );
            Ok(Box::new(Settings {
                client,
                logo,
                state: State::default(),
                loaded: false,
                busy: false,
                focused: false,
                sample: String::new(),
                message: None,
                deadline: None,
                #[cfg(target_os = "macos")]
                hide_on_launch,
                #[cfg(target_os = "macos")]
                requested: [false; 2],
            }))
        }),
    )
}

struct Settings {
    client: Client,
    logo: egui::TextureHandle,
    state: State,
    loaded: bool,
    busy: bool,
    focused: bool,
    sample: String,
    message: Option<String>,
    deadline: Option<Instant>,
    #[cfg(target_os = "macos")]
    hide_on_launch: bool,
    #[cfg(target_os = "macos")]
    requested: [bool; 2],
}

impl Settings {
    fn send(&mut self, action: Action) {
        if action.changes_state() {
            if self.busy {
                return;
            }
            self.busy = true;
        }
        if self.client.actions.send(action).is_err() {
            self.message = Some("Потеряно соединение с настройками. Перезапустите kbd53.".into());
            self.busy = false;
        }
    }

    fn key(&self) -> Hotkey {
        self.state
            .status
            .as_ref()
            .map(|s| s.hotkey)
            .unwrap_or(self.state.saved.hotkey)
    }
}

impl eframe::App for Settings {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        while let Ok(update) = self.client.updates.try_recv() {
            self.state = update.state;
            self.loaded = true;
            if update.completed {
                self.busy = false;
            }
            if update.message.is_some() {
                self.message = update.message;
            }
        }
        #[cfg(target_os = "macos")]
        if (std::mem::take(&mut self.hide_on_launch) && self.message.is_none())
            || ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.sample.clear();
            system::hide();
        }
        let focused = ctx.input(|i| i.focused);
        if self.loaded && focused && !self.focused {
            self.send(Action::Refresh);
        }
        self.focused = focused;
        if let Some(when) = self.deadline {
            if when <= Instant::now() {
                self.deadline = None;
                self.send(Action::Status);
            } else {
                ctx.request_repaint_after(when.saturating_duration_since(Instant::now()));
            }
        }
        self.page(ctx);
    }
}
