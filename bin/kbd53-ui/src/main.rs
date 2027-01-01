mod check;
mod control;
mod editor;
#[cfg(any(target_os = "macos", test))]
mod quit;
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
use kbd53_i18n::text;

use control::{Action, Client, State};
use editor::Discard;

#[derive(Parser)]
#[command(version, about = text::settings_about())]
struct Args {
    #[arg(long, help = text::settings_config(), value_name = text::cli_file_arg())]
    config: Option<PathBuf>,
    /// Render each settings page without starting the keyboard service.
    #[arg(long, hide = true)]
    check_ui: bool,
    #[cfg(target_os = "macos")]
    #[arg(long, help = text::settings_login())]
    autostart: bool,
}

fn window_options(icon: egui::IconData, activate: bool) -> eframe::NativeOptions {
    let viewport = egui::ViewportBuilder::default()
        .with_title(text::settings_title())
        .with_app_id("io.github.kbd53.ui")
        .with_icon(icon)
        .with_inner_size([800.0, 640.0])
        .with_min_inner_size([456.0, 410.0]);
    eframe::NativeOptions {
        viewport: viewport.with_active(activate),
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(move |builder| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            builder
                .with_activation_policy(ActivationPolicy::Accessory)
                .with_default_menu(false)
                .with_activate_ignoring_other_apps(activate);
        })),
        ..Default::default()
    }
}

fn main() -> eframe::Result {
    #[cfg(target_os = "macos")]
    kbd53_i18n::use_system_languages(&kbd53_macos::desktop::preferred_languages());
    kbd53_config::init_language();
    let args = kbd53_app::cli::parse::<Args>();
    let check = args.check_ui;
    #[cfg(target_os = "macos")]
    if !check && system::running(!args.autostart) {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    let session = if !check && args.config.is_none() {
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
    #[cfg(target_os = "macos")]
    let hide_on_launch = !check && args.autostart && system::Desktop::permissions_granted();
    #[cfg(target_os = "linux")]
    let hide_on_launch = false;
    let activate = !check && !hide_on_launch;
    eframe::run_native(
        "kbd53",
        window_options(icon.clone(), activate),
        Box::new(move |cc| {
            view::configure(&cc.egui_ctx);
            #[cfg(target_os = "linux")]
            if let Some(bus) = session {
                system::listen(bus, cc.egui_ctx.clone())?;
            }
            let client = if check {
                check::disconnected()
            } else {
                Client::new(cc.egui_ctx.clone(), args.config)?
            };
            #[cfg(target_os = "macos")]
            if check {
                system::check_menu(cc)?;
            } else {
                system::install(cc, client.actions.clone())?;
            }
            let logo = cc.egui_ctx.load_texture(
                "kbd53",
                egui::ColorImage::from_rgba_unmultiplied(
                    [icon.width as usize, icon.height as usize],
                    &icon.rgba,
                ),
                egui::TextureOptions::LINEAR,
            );
            let settings = Settings {
                client,
                logo,
                state: State::default(),
                loaded: false,
                busy: false,
                focused: false,
                editing: false,
                layouts_open: false,
                sample: String::new(),
                editor: None,
                system_page: false,
                case_dialog: false,
                stop_dialog: false,
                #[cfg(target_os = "linux")]
                extension_dialog: false,
                message: None,
                deadline: None,
                #[cfg(target_os = "macos")]
                hide_on_launch,
                #[cfg(target_os = "macos")]
                requested: [false; 3],
            };
            if check {
                return Ok(check::run(settings));
            }
            Ok(Box::new(settings))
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
    editing: bool,
    layouts_open: bool,
    sample: String,
    editor: Option<Box<editor::Editor>>,
    system_page: bool,
    case_dialog: bool,
    stop_dialog: bool,
    #[cfg(target_os = "linux")]
    extension_dialog: bool,
    message: Option<String>,
    deadline: Option<Instant>,
    #[cfg(target_os = "macos")]
    hide_on_launch: bool,
    #[cfg(target_os = "macos")]
    requested: [bool; 3],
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
            self.message = Some(text::settings_disconnected().into());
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

    #[cfg(target_os = "macos")]
    fn hide(&mut self, ctx: &egui::Context) {
        view::reset_sample(ctx, &mut self.sample);
        self.editor = None;
        self.system_page = false;
        self.case_dialog = false;
        self.stop_dialog = false;
        self.send(Action::Pick(false));
        system::hide();
    }

    fn handle_close(&mut self, ctx: &egui::Context) {
        if self
            .editor
            .as_deref_mut()
            .is_some_and(|e| !e.confirm_leave(Discard::Close))
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else {
            #[cfg(target_os = "macos")]
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hide(ctx);
            }
        }
    }

    fn receive_updates(&mut self, ctx: &egui::Context) {
        while let Ok(update) = self.client.updates.try_recv() {
            if !self.loaded || self.state.effective_language() != update.state.effective_language()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(text::settings_title().into()));
            }
            self.state = update.state;
            self.loaded = true;
            let mut after_save = None;
            match update.event {
                Some(editor::Event::Open(editor)) => {
                    self.system_page = false;
                    self.editor = Some(editor);
                }
                Some(editor::Event::Layouts(snapshot)) => {
                    if let Some(editor) = &mut self.editor {
                        editor.apply_layouts(*snapshot);
                    }
                }
                Some(editor::Event::ActiveLayout(current)) => {
                    if let Some(editor) = &mut self.editor {
                        editor.set_active(current);
                    }
                }
                Some(editor::Event::Saved) => {
                    after_save = self.editor.take().and_then(|e| e.discard);
                }
                Some(editor::Event::Picked(id)) => {
                    if let Some(editor) = self
                        .editor
                        .as_mut()
                        .filter(|e| e.page == editor::Page::Apps)
                    {
                        editor.pick(id);
                    }
                }
                Some(editor::Event::Reviewed(id, word)) => {
                    if let Some(editor) = &mut self.editor {
                        editor.review = Some((id, word));
                    }
                }
                None => {}
            }
            if let Some(editor) = &mut self.editor {
                let offer = self.state.status.as_ref().and_then(|s| s.offer);
                if editor.review.as_ref().map(|(id, _)| *id) != offer {
                    editor.review = None;
                }
                editor.sync_active_layout(self.state.status.as_ref());
            }
            if update.completed {
                self.busy = false;
            }
            if update.message.is_some() {
                self.message = update.message;
            } else if let Some(next) = after_save {
                self.leave_editor(ctx, next);
            }
        }
    }
}

impl eframe::App for Settings {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.receive_updates(ctx);
        #[cfg(target_os = "macos")]
        if std::mem::take(&mut self.hide_on_launch) && self.message.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide(ctx);
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            self.handle_close(ctx);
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
        #[cfg(target_os = "macos")]
        let notice = self.message.is_some();
        self.page(ctx);
        #[cfg(target_os = "macos")]
        if quit::after_frame(
            self.busy,
            notice || self.message.is_some(),
            self.editor.as_ref().is_some_and(|e| e.dirty()),
        ) {
            if self
                .editor
                .as_mut()
                .is_some_and(|e| !e.confirm_leave(Discard::Quit))
            {
                ctx.request_repaint();
            } else {
                self.leave_editor(ctx, Discard::Quit);
            }
        }
        let editing = focused && self.editor.is_some();
        if self.editing != editing {
            self.editing = editing;
            self.send(Action::Editing(editing));
        }
        let layouts_open = self
            .editor
            .as_ref()
            .is_some_and(|e| e.page == editor::Page::Layouts);
        if self.layouts_open && !layouts_open {
            self.send(Action::LayoutsClosed);
        }
        self.layouts_open = layouts_open;
    }
}
