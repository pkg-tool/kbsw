//! Settings window, shared by the standalone Linux app and macOS menu bar.
mod icons;
#[cfg(test)]
mod localization_tests;
mod navigation;
mod options;
mod picker;
mod sample;
mod shortcuts;
mod style;
mod system;

use eframe::egui::{
    self, vec2, Align, Align2, Color32, CursorIcon, Frame, Layout, Margin, RichText, Sense, Stroke,
    Ui, WidgetInfo, WidgetType,
};
use kbd53_config::Hotkey;
use kbd53_i18n::{text, Language, LANGUAGES};

use super::{Action, Duration, Instant, Settings};
use crate::control::{case_keys, case_shortcut_hint, Status, WORD_KEYS};
use crate::editor::Page;
use icons::{icon, Icon};
use picker::choose;
#[cfg(target_os = "macos")]
pub(crate) use sample::reset as reset_sample;
#[cfg(test)]
use shortcuts::{case_buttons, case_note};
pub(crate) use style::configure;
use style::*;

pub(super) fn key_name(key: Hotkey) -> &'static str {
    match key {
        Hotkey::Pause if cfg!(target_os = "macos") => "F15",
        Hotkey::Pause => "Pause",
        Hotkey::DoubleShift => text::double_shift(),
        Hotkey::DoubleRightOption => text::double_right_option(),
        Hotkey::F12 => "F12",
        Hotkey::Off => text::off(),
    }
}

fn undo_key(word: Hotkey) -> Option<String> {
    match word {
        Hotkey::Off | Hotkey::DoubleRightOption => None,
        Hotkey::DoubleShift => Some(text::double_right_shift().to_owned()),
        Hotkey::Pause | Hotkey::F12 => Some(text::panel_shift_shortcut(key_name(word))),
    }
}

fn session_status(count: u64, layout: &str) -> String {
    match (kbd53_i18n::current().code(), count % 10, count % 100) {
        ("ru", 1, n) if n != 11 => text::session_one(count, layout),
        ("ru", 2..=4, n) if !(12..=14).contains(&n) => text::session_few(count, layout),
        _ if count == 1 => text::session_one(count, layout),
        _ => text::session_corrections(count, layout),
    }
}

impl Settings {
    pub fn page(&mut self, ctx: &egui::Context) {
        ctx.accesskit_node_builder(egui::accesskit_root_id(), |window| {
            window.set_label(text::settings_title());
        });
        restore_focus(ctx, self.busy);
        #[cfg(target_os = "linux")]
        crate::system::match_title_bar(ctx);
        egui::CentralPanel::default()
            .frame(Frame::new().fill(ctx.style().visuals.panel_fill))
            .show(ctx, |ui| {
                let ui = &mut self.navigation(ui);
                if self.editor.is_some() {
                    self.options(ui);
                } else if self.system_page {
                    self.system_page(ui);
                } else {
                    self.correction_page(ui);
                }
            });
        if let Some(message) = &self.message {
            let result = modal(ctx, "notice").show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 88.).min(480.));
                ui.heading("kbd53");
                ui.add_space(8.);
                scroll(
                    ui,
                    egui::ScrollArea::vertical().max_height(ctx.screen_rect().height() - 158.),
                    |ui| {
                        ui.label(message);
                    },
                );
                ui.add_space(12.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    dismiss_button(ui, text::close(), true)
                })
                .inner
            });
            if result.inner || result.should_close() {
                self.message = None;
            }
        } else if self.case_dialog {
            self.show_case_keys(ctx);
        } else if self.stop_dialog {
            self.confirm_stop(ctx);
        } else if self.editor.is_some() {
            self.confirm_edits(ctx);
        } else {
            #[cfg(target_os = "linux")]
            if self.extension_dialog {
                self.show_extension(ctx);
            }
        }
    }

    fn correction_page(&mut self, ui: &mut Ui) {
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 18.;
            self.header(ui);
        });
        ui.add_space(14.);
        scroll(
            ui,
            egui::ScrollArea::vertical()
                .id_salt("correction")
                .auto_shrink(false),
            |ui| {
                self.attention(ui);
                #[cfg(target_os = "macos")]
                if !self.state.desktop.ready() {
                    section(ui, text::permissions_startup());
                    panel(ui, |ui| self.integration(ui));
                    ui.add_space(12.);
                }
                let was_empty = self.sample.is_empty();
                let field = sample::show(
                    ui,
                    &mut self.sample,
                    self.state.status.as_ref(),
                    self.focused,
                );
                if self.focused
                    && field.has_focus()
                    && self.sample.is_empty()
                    && (!was_empty || field.gained_focus() || field.clicked())
                {
                    self.send(Action::SampleEmpty);
                }
                if field.changed() || field.gained_focus() {
                    self.deadline = Some(Instant::now() + Duration::from_millis(250));
                    ui.ctx().request_repaint_after(Duration::from_millis(260));
                }
                self.preferences(ui);
                ui.add_space(8.);
            },
        );
    }

    fn header(&mut self, ui: &mut Ui) {
        let status = self.state.status.as_ref();
        let waiting = !self.loaded || self.state.starting;
        #[cfg(target_os = "linux")]
        let enable_extension = status.is_none() && self.state.desktop.extension_reason.is_some();
        let (title, action) = match status {
            _ if !self.loaded => (text::connecting(), text::start()),
            _ if self.state.starting => (text::starting(), text::start()),
            #[cfg(target_os = "linux")]
            None if enable_extension => (text::gnome_extension(), text::enable_prompt()),
            None => (text::stopped(), text::start()),
            Some(s) if s.paused => (s.mode_title(), text::resume()),
            Some(s) => (s.mode_title(), text::pause()),
        };
        let detail = status
            .map(|s| {
                s.hint()
                    .map(str::to_owned)
                    .unwrap_or_else(|| session_status(s.corrections, s.layout()))
            })
            .unwrap_or_else(|| {
                #[cfg(target_os = "linux")]
                if enable_extension {
                    return text::extension_required().into();
                }
                text::cross_app_fix().into()
            });
        let running = status.is_some_and(|s| !s.paused);
        let healthy = status.is_some_and(Status::allows_fixes);
        #[cfg(target_os = "macos")]
        let waiting = waiting || (status.is_none() && !self.state.desktop.ready());
        #[cfg(target_os = "linux")]
        let waiting = waiting || (status.is_none() && self.state.desktop.missing_layouts);
        let clicked = ui
            .horizontal(|ui| {
                ui.label(strong(text::correction(), 25.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(!self.busy && !waiting, |ui| {
                        power_button(ui, action, running)
                    })
                    .inner
                })
                .inner
            })
            .inner;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.;
            let color = if healthy {
                success(ui)
            } else if waiting || !self.loaded {
                secondary(ui)
            } else {
                ui.visuals().warn_fg_color
            };
            let (dot, _) = ui.allocate_exact_size(vec2(9., 14.), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.6, color);
            ui.label(strong(title, 13.).color(color));
            ui.add(
                egui::Label::new(
                    RichText::new(format!("·   {detail}"))
                        .size(13.)
                        .color(secondary(ui)),
                )
                .wrap(),
            );
        });
        if clicked {
            #[cfg(target_os = "linux")]
            if enable_extension {
                self.extension_dialog = true;
                return;
            }
            self.send(Action::Power);
        }
    }

    fn attention(&mut self, ui: &mut Ui) {
        if self.loaded {
            if self
                .state
                .status
                .as_ref()
                .is_some_and(|s| s.layouts_changed)
            {
                panel(ui, |ui| {
                    #[cfg(target_os = "linux")]
                    if self.state.desktop.extension_reason.is_some() {
                        self.extension_row(ui);
                        return;
                    }
                    if row(ui, text::layouts_changed(), text::restart_layouts(), |ui| {
                        self.restart_button(ui)
                    }) {
                        self.send(Action::Restart);
                    }
                });
                ui.add_space(10.);
            }
            if let Some(text) = self.state.desktop.warning(&self.state) {
                let bg = themed(ui, 0x382d21, 0xffefd5);
                let fg = ui.visuals().warn_fg_color;
                Frame::new()
                    .inner_margin(Margin::symmetric(12, 8))
                    .fill(bg)
                    .corner_radius(9)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(text).size(13.0).color(fg));
                    });
                ui.add_space(10.);
            }
        }
    }

    fn preferences(&mut self, ui: &mut Ui) {
        let status = self.state.status.as_ref();
        let running = status.is_some();
        let auto = status.map_or(self.state.saved.auto, |s| s.auto);
        let short_words = status.map_or(Some(self.state.saved.short_words), |s| s.short_words);
        let short_words_on = short_words.unwrap_or_default();
        let cycle = status.map_or(Some(self.state.saved.cycle_word), |s| s.cycle);
        let word_conflict = status.is_some_and(|s| !s.word_available);
        let hint = if word_conflict || self.key() == Hotkey::Off {
            text::cycle_needs_key()
        } else if running && cycle.is_none() {
            text::service_upgrade_restart()
        } else {
            text::cycle_description()
        };
        preference_group(ui, text::typing_group(), |ui| {
            if toggle_row(
                ui,
                text::auto_correct(),
                text::auto_boundary(),
                auto,
                running && !self.busy,
            ) {
                self.send(Action::Auto);
            }
            ui.separator();
            if toggle_row(
                ui,
                text::short_words(),
                if short_words.is_some() {
                    text::short_words_hint()
                } else {
                    text::service_upgrade_restart()
                },
                short_words_on,
                running && !self.busy && short_words.is_some(),
            ) {
                self.send(Action::ShortWords(!short_words_on));
            }
            ui.separator();
            if toggle_row(
                ui,
                text::cycle_layouts(),
                hint,
                cycle == Some(true),
                running && !self.busy && cycle.is_some(),
            ) {
                self.send(Action::Cycle);
            }
        });
        preference_group(ui, text::shortcuts_group(), |ui| self.shortcuts(ui));
    }
}

fn preference_group(ui: &mut Ui, title: &str, contents: impl FnOnce(&mut Ui)) {
    ui.spacing_mut().item_spacing.y = 3.;
    section(ui, title);
    panel(ui, |ui| {
        // The separators provide enough room between the full-height rows.
        ui.spacing_mut().item_spacing.y = 0.;
        contents(ui);
    });
}

fn power_button(ui: &mut Ui, label: &str, running: bool) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), heading_font(13.), Color32::WHITE);
    let (rect, response) =
        ui.allocate_exact_size(vec2((galley.size().x + 51.).max(96.), 35.), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    let visual = ui.style().interact(&response);
    let (bg, fg, border, glyph) = if running {
        (
            visual.weak_bg_fill,
            ui.visuals().text_color(),
            visual.bg_stroke,
            Icon::Pause,
        )
    } else {
        (
            if response.hovered() {
                rgb(0x2048bc)
            } else {
                BLUE
            },
            Color32::WHITE,
            Stroke::NONE,
            Icon::Play,
        )
    };
    ui.painter()
        .rect(rect, 9, bg, border, egui::StrokeKind::Inside);
    let center = rect.center();
    glyph.draw(
        ui.painter(),
        center - vec2(galley.size().x / 2. + 4., 0.),
        16.,
        fg,
    );
    ui.painter().galley_with_override_text_color(
        center + vec2(11., 0.) - galley.size() / 2.,
        galley,
        fg,
    );
    focus(ui, &response);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn required_gnome_extension_opens_confirmation_instead_of_starting() {
        use crate::system::ExtensionReason;
        use egui::{pos2, Event, PointerButton, RawInput, Rect};

        for (reason, running) in [
            (ExtensionReason::CheckLayout, false),
            (ExtensionReason::MultipleSources, false),
            (ExtensionReason::MultipleSources, true),
        ] {
            let ctx = egui::Context::default();
            configure(&ctx);
            let (actions, requests) = std::sync::mpsc::channel();
            let mut settings = Settings {
                client: crate::Client {
                    actions,
                    ..crate::check::disconnected()
                },
                logo: ctx.load_texture("logo", egui::ColorImage::example(), Default::default()),
                state: Default::default(),
                loaded: true,
                busy: false,
                focused: false,
                editing: false,
                layouts_open: false,
                sample: String::new(),
                editor: None,
                system_page: false,
                case_dialog: false,
                stop_dialog: false,
                extension_dialog: false,
                message: None,
                deadline: None,
            };
            settings.state.desktop.gnome = true;
            settings.state.desktop.extension_reason = Some(reason);
            if running {
                settings.state.status = Status::parse(
                    "OK paused=false layout=None app=None events=12 auto=true corrections=1 hotkey=DoubleShift hint=layouts-changed",
                );
            }
            assert_eq!(
                settings.state.desktop.warning(&settings.state),
                Some(reason.message())
            );

            // Both the top action and its confirmation must be visible at
            // minimum window size, without scrolling down to Integration.
            let screen = Rect::from_min_size(pos2(0., 0.), vec2(456., 410.));
            let mut draw = |screen_rect, events| {
                let input = RawInput {
                    screen_rect: Some(screen_rect),
                    events,
                    ..Default::default()
                };
                ctx.run(input, |ctx| settings.page(ctx))
            };
            let prompt = text::enable_prompt();
            let full_page = draw(Rect::from_min_size(screen.min, vec2(456., 1600.)), vec![]);
            let count = full_page.shapes.iter().filter(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == prompt)
            }).count();
            assert_eq!(
                count, 1,
                "the header and Integration must not duplicate the action"
            );
            for label in [prompt, text::enable()] {
                let output = draw(screen, vec![]);
                if label != prompt {
                    let instructions = reason.instructions(running);
                    assert!(output.shapes.iter().any(|shape| {
                        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == instructions)
                    }));
                }
                let pos = output
                    .shapes
                    .iter()
                    .find_map(|shape| {
                        if let egui::Shape::Text(text) = &shape.shape {
                            let bounds = text.visual_bounding_rect();
                            if text.galley.text() == label && screen.contains_rect(bounds) {
                                return Some(bounds.center());
                            }
                        }
                        None
                    })
                    .expect("visible extension button");
                assert!(requests.try_recv().is_err());
                let click = |pressed| Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Default::default(),
                };
                draw(screen, vec![Event::PointerMoved(pos), click(true)]);
                draw(screen, vec![click(false)]);
            }
            assert!(matches!(requests.try_recv(), Ok(Action::Extension)));
            assert!(requests.try_recv().is_err());
        }
    }

    #[test]
    fn case_note_only_suggests_option_for_an_unavailable_mac_case_key() {
        let line = "OK paused=false layout=None app=None events=12 auto=true corrections=1 hotkey=DoubleShift case_key=F15 case_available=false";
        let mut status = Status::parse(line).unwrap();
        assert!(case_note(&status, true).contains("2× Right Option"));
        status.case_key = Some(Hotkey::F12);
        assert!(case_note(&status, true).contains("2× Right Option"));
        assert!(!case_note(&status, false).contains("Option"));
        status.case_key = Some(Hotkey::DoubleRightOption);
        status.case_available = true;
        assert!(case_note(&status, true).contains("2× Right Shift"));
        status.hotkey = Hotkey::Pause;
        assert!(!case_note(&status, true).contains("Option"));
        status.word_available = false;
        assert!(!case_note(&status, true).contains("Shift"));
    }

    #[test]
    fn mac_case_buttons_fit_one_row_and_select_the_option_gesture() {
        crate::control::isolated_language_test(
            "view::tests::mac_case_buttons_fit_one_row_and_select_the_option_gesture",
            || {
                for &language in LANGUAGES {
                    language.apply();
                    check_mac_case_buttons();
                }
            },
        );
    }

    fn check_mac_case_buttons() {
        use egui::{pos2, Event, PointerButton, RawInput, Rect};

        let ctx = egui::Context::default();
        configure(&ctx);
        let width = 456. - 88.; // Minimum window width less the modal margins.
        let draw = |events| {
            let mut choice = None;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(width, 70.))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| {
                        ui.spacing_mut().button_padding = vec2(12., 5.);
                        let row = ui.scope(|ui| {
                            case_buttons(ui, Some(Hotkey::Pause), Hotkey::DoubleShift, true, true)
                        });
                        choice = row.inner;
                        let size = row.response.rect.size();
                        assert!(size.x <= width && size.y <= 35., "button row {size:?}");
                    });
            });
            choice
        };
        let pos = pos2(55., 17.);
        let click = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Default::default(),
        };
        draw(vec![]);
        draw(vec![Event::PointerMoved(pos), click(true)]);
        assert_eq!(draw(vec![click(false)]), Some(Hotkey::DoubleRightOption));
    }

    #[test]
    fn status_messages_leave_room_for_pause_at_minimum_window_width() {
        // The narrowest window still needs both margins, the logo, two
        // item gaps and the power button on the same row.
        let available = 456. - 40. - 48. - 16. - 102.;
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            for flags in [
                "mode=global hint=restricted",
                "mode=global hint=excluded",
                "mode=global hint=ambiguous",
                "mode=global hint=case-layout",
                "mode=global hint=shorter-selection",
                "mode=global hint=word-unavailable",
                "mode=global hint=case-unavailable",
                "mode=global hint=case-unavailable case_key=F15",
                "mode=off hint=app-off",
                "mode=off hint=unknown-off",
                "mode=manual hint=app-manual",
                "mode=manual hint=unknown-manual",
            ] {
                let status = Status::parse(&format!(
                    "OK paused=false layout=None app=None events=12 auto=true corrections=1 hotkey=F12 {flags}"
                ))
                .unwrap();
                for (text, size) in [(status.mode_title(), 21.), (status.hint().unwrap(), 13.)] {
                    let width = ctx.fonts(|fonts| {
                        let font = egui::FontId::proportional(size);
                        fonts.layout_no_wrap(text.into(), font, Color32::WHITE).size().x
                    });
                    assert!(width <= available, "{text} occupies {width} points");
                }
            }
        });
    }
}
