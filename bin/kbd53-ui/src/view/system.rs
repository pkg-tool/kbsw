//! Operating system integration and service controls.
use super::*;

impl Settings {
    // All choices include their own native name, so users can switch back
    // even if they do not recognize the rest of the interface.
    pub(super) fn select_language(&mut self, ui: &mut Ui, compact: bool) {
        let current = self.state.saved.language;
        let mut selected = current;
        let system = self.state.system_language();
        let automatic = text::language_system(system.native_name());
        let auto_short = text::language_short_auto(system.native_name());
        let display = match current {
            Language::System if compact => auto_short.as_str(),
            Language::System => &automatic,
            language => language.native_name(),
        };
        let width = if compact { 125. } else { 190. };
        let control = combo(("interface-language", compact))
            .width(width)
            .selected_text(RichText::new(display).size(if compact { 12.5 } else { 14. }));
        let choices = std::iter::once((Language::System, automatic.as_str()))
            .chain(LANGUAGES.iter().map(|&l| (l, l.native_name())));
        let response =
            choose(ui, control, &mut selected, choices, 202.).on_hover_text(text::ui_language());
        response.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::ComboBox,
                ui.is_enabled(),
                text::interface_language(),
            )
        });
        accessible(&response, text::ui_language(), Some(display));
        if selected != current {
            self.send(Action::Language(selected));
        }
    }

    pub(super) fn system_page(&mut self, ui: &mut Ui) {
        ui.label(strong(text::nav_system(), 24.));
        ui.add_space(12.);
        scroll(
            ui,
            egui::ScrollArea::vertical()
                .id_salt("system")
                .auto_shrink(false),
            |ui| {
                panel(ui, |ui| {
                    row(ui, text::ui_language(), text::ui_language_help(), |ui| {
                        ui.add_enabled_ui(self.loaded && !self.busy, |ui| {
                            self.select_language(ui, false)
                        });
                        false
                    });
                });
                section(ui, text::startup_section());
                panel(ui, |ui| self.integration(ui));
                section(ui, text::service_heading());
                panel(ui, |ui| {
                    ui.add_enabled_ui(!self.busy, |ui| {
                        if row(ui, text::diagnostics(), text::run_checks(), |ui| {
                            button(ui, text::open(), false)
                        }) {
                            self.send(Action::Doctor);
                        }
                        if self.state.status.is_some() {
                            ui.separator();
                            if row(ui, text::stop_service_row(), text::stop_help(), |ui| {
                                let ink = ui.visuals().error_fg_color;
                                let stop = ui.add(
                                    egui::Button::new(strong(text::stop_action(), 13.).color(ink))
                                        .min_size(vec2(86., 34.)),
                                );
                                focus(ui, &stop);
                                stop.clicked()
                            }) {
                                self.stop_dialog = true;
                            }
                        }
                    });
                });
                ui.add_space(20.);
            },
        );
    }

    pub(super) fn confirm_stop(&mut self, ctx: &egui::Context) {
        let result = modal(ctx, "stop-service").show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 86.).min(380.));
            ui.heading(text::stop_confirm());
            ui.add_space(6.);
            ui.label(text::stop_help());
            ui.add_space(12.);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, text::stop_service(), false) && self.state.status.is_some() {
                    self.send(Action::Stop);
                    self.system_page = false;
                    return true;
                }
                dismiss_button(ui, text::cancel(), true)
            })
            .inner
        });
        if result.inner || result.should_close() || self.state.status.is_none() {
            self.stop_dialog = false;
        }
    }
    pub(super) fn restart_button(&self, ui: &mut Ui) -> bool {
        let running = self.state.status.as_ref().is_some_and(|s| !s.paused);
        let response = ui.add_enabled_ui(running && !self.busy, |ui| {
            button(ui, text::restart(), true)
        });
        if !running {
            response
                .response
                .on_disabled_hover_text(text::resume_before_restart());
        }
        response.inner
    }

    #[cfg(target_os = "linux")]
    pub(super) fn extension_row(&mut self, ui: &mut Ui) {
        let detail = if self.state.desktop.extension_reason.is_some() {
            text::enable_for_restart()
        } else {
            text::extension_summary()
        };
        if row(ui, text::gnome_extension(), detail, |ui| {
            ui.add_enabled_ui(!self.busy, |ui| button(ui, text::enable_prompt(), false))
                .inner
        }) {
            self.extension_dialog = true;
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn show_extension(&mut self, ctx: &egui::Context) {
        let modal = modal(ctx, "gnome-extension").show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 88.0).min(454.0));
            ui.heading(text::gnome_extension());
            ui.add_space(8.0);
            scroll(
                ui,
                egui::ScrollArea::vertical()
                    .max_height((ctx.screen_rect().height() - 162.).max(128.)),
                |ui| {
                    if let Some(reason) = self.state.desktop.extension_reason {
                        ui.label(reason.instructions(self.state.status.is_some()));
                        ui.add_space(6.0);
                    }
                    ui.label(text::extension_explanation());
                    ui.add_space(6.0);
                    ui.label(text::extension_privacy());
                    ui.add_space(6.0);
                    ui.label(text::extension_consent());
                },
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if button(ui, text::enable(), true) {
                    self.extension_dialog = false;
                    self.send(Action::Extension);
                }
                if dismiss_button(ui, text::cancel(), false) {
                    self.extension_dialog = false;
                }
            });
        });
        if modal.should_close() {
            self.extension_dialog = false;
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn setup_access(&mut self, ui: &mut Ui) {
        if row(
            ui,
            text::keyboard_access(),
            if self.state.desktop.gnome {
                text::terminal_extension()
            } else {
                text::terminal_permissions()
            },
            |ui| button(ui, text::set_up(), false),
        ) {
            self.send(Action::Configure);
        }
    }

    pub(super) fn integration(&mut self, ui: &mut Ui) {
        let title = text::launch_at_login();
        let startup = self.state.startup;
        let detail = if self.loaded && startup.is_none() {
            text::autostart_check()
        } else {
            text::launch_background()
        };
        if toggle_row(
            ui,
            title,
            detail,
            startup == Some(true),
            !self.busy && startup.is_some(),
        ) {
            self.send(Action::Startup);
        }
        #[cfg(target_os = "linux")]
        {
            if self.state.desktop.gnome && !self.state.desktop.extension {
                ui.separator();
                self.extension_row(ui);
            }
            if self.state.desktop.gnome && self.state.desktop.extension {
                ui.separator();
                let connected = self.state.status.as_ref().is_some_and(|s| s.panel);
                let caption = if connected {
                    text::extension_tray()
                } else {
                    text::extension_next_start()
                };
                let reconnect = !connected
                    && self
                        .state
                        .status
                        .as_ref()
                        .is_some_and(|s| !s.layouts_changed);
                if row(ui, text::gnome_extension(), caption, |ui| {
                    if reconnect {
                        return self.restart_button(ui);
                    }
                    chip(ui, text::rule_enabled(), true);
                    false
                }) {
                    self.send(Action::Restart);
                }
            }
            // Stopping the service does not indicate missing permissions. Keep
            // the setup action available here without probing the user's keys.
            if self.loaded && self.state.status.is_none() && !self.state.starting {
                ui.separator();
                self.setup_access(ui);
            }
        }
        #[cfg(target_os = "macos")]
        {
            use crate::system::Permission;
            let access = &self.state.desktop;
            for (enabled, permission, title, text) in [
                (
                    access.listen,
                    Permission::Listen,
                    text::input_monitoring(),
                    text::detect_keys(),
                ),
                (
                    access.accessibility,
                    Permission::Accessibility,
                    text::accessibility(),
                    text::replace_check(),
                ),
                (
                    !access.accessibility || access.post,
                    Permission::Post,
                    text::send_corrections(),
                    text::replace_active(),
                ),
            ] {
                let requested = &mut self.requested[permission as usize];
                if !enabled {
                    ui.separator();
                    let label = if *requested {
                        text::open()
                    } else {
                        text::allow()
                    };
                    if row(ui, title, text, |ui| button(ui, label, false)) {
                        crate::system::request(permission, *requested);
                        *requested = true;
                    }
                } else {
                    *requested = false;
                }
            }
            if !access.ready() && self.loaded {
                ui.separator();
                let quit = ui.link(text::quit_app());
                focus(ui, &quit);
                if quit.clicked() {
                    self.send(Action::Quit);
                }
            }
        }
    }
}
