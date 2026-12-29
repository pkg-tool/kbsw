//! Shortcut notation distinguishes a sequence (2×) from a chord (+).
use super::*;
use egui::{FontId, Rect, Response};

#[derive(Clone, Copy)]
enum Binding {
    Word(Hotkey),
    Undo(Hotkey),
    Case(Hotkey),
}

impl Binding {
    fn pieces(self) -> (&'static str, &'static str) {
        match self {
            Self::Undo(Hotkey::DoubleShift) => ("2×", text::right_shift()),
            Self::Undo(key @ (Hotkey::F12 | Hotkey::Pause)) => (text::shift_key(), key_name(key)),
            Self::Word(Hotkey::DoubleShift) => ("2×", text::left_shift()),
            Self::Case(Hotkey::DoubleRightOption) => ("2×", text::right_option()),
            Self::Word(key) | Self::Case(key) => ("", key_name(key)),
            _ => ("", text::off()),
        }
    }

    fn key(self) -> Hotkey {
        match self {
            Self::Undo(key) | Self::Word(key) | Self::Case(key) => key,
        }
    }

    /// The whole value is a single Tab stop, including both halves of a chord.
    fn show(self, ui: &mut Ui, label: &str, picker: bool, conflict: bool) -> Response {
        let (prefix, name) = self.pieces();
        let ink = if conflict {
            ui.visuals().warn_fg_color
        } else {
            ui.visuals().text_color()
        };
        let caption = secondary(ui);
        let painter = ui.painter().clone();
        let width = |s: &str| {
            painter
                .layout_no_wrap(s.to_owned(), heading_font(12.), ink)
                .size()
                .x
                .ceil()
                + 15.
        };
        let prefix_width = match prefix {
            "" => 0.,
            "2×" => 24.,
            _ => width(prefix) + 18.,
        };
        let suffix = if matches!(self, Self::Undo(_)) {
            0.
        } else {
            23.
        };
        let size = vec2(prefix_width + width(name) + suffix + 10., 34.);
        let (rect, response) = ui.allocate_exact_size(
            size,
            if picker {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let action = if picker {
            WidgetType::ComboBox
        } else {
            WidgetType::Label
        };
        let value = match prefix {
            "" => name.to_owned(),
            "2×" => format!("2× {name}"),
            _ => format!("{prefix} + {name}"),
        };
        response.widget_info(|| {
            WidgetInfo::labeled(action, ui.is_enabled(), format!("{label} {value}"))
        });
        accessible(&response, label, Some(&value));
        if picker && response.hovered() {
            ui.painter()
                .rect_filled(rect, 7, ui.visuals().faint_bg_color);
        }
        let cap = |text: &str, x: f32| {
            let frame = Rect::from_center_size(
                egui::pos2(x + width(text) / 2., rect.center().y - 1.),
                vec2(width(text), 23.),
            );
            let border = themed(ui, 0x535b6e, 0xc1c9da);
            let surface = themed(ui, 0x343946, 0xf5f7fb);
            ui.painter()
                .rect_filled(frame.translate(vec2(0., 2.)), 6, border);
            ui.painter().rect(
                frame,
                6,
                surface,
                Stroke::new(1., border),
                egui::StrokeKind::Inside,
            );
            ui.painter().text(
                frame.center(),
                Align2::CENTER_CENTER,
                text,
                heading_font(12.),
                ink,
            );
        };
        let x = rect.left() + 5.;
        match prefix {
            "" => {}
            "2×" => {
                ui.painter().text(
                    rect.left_center() + vec2(4., 0.),
                    Align2::LEFT_CENTER,
                    prefix,
                    heading_font(13.),
                    caption,
                );
            }
            other => {
                cap(other, x);
                ui.painter().text(
                    rect.left_center() + vec2(prefix_width - 4., 0.),
                    Align2::CENTER_CENTER,
                    "+",
                    FontId::proportional(14.),
                    caption,
                );
            }
        }
        if self.key() == Hotkey::Off {
            ui.painter().text(
                rect.left_center() + vec2(12., 0.),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(13.),
                caption,
            );
        } else {
            cap(name, x + prefix_width);
        }
        if suffix > 0. {
            let arrow = if matches!(self, Self::Case(_)) {
                Icon::Next
            } else {
                Icon::Down
            };
            arrow.draw(
                ui.painter(),
                rect.right_center() - vec2(11., 0.),
                13.,
                caption,
            );
        }
        if picker {
            focus(ui, &response);
            response.on_hover_cursor(CursorIcon::PointingHand)
        } else {
            response
        }
    }
}

fn shortcut_row(ui: &mut Ui, glyph: Icon, title: &str, control: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 37.),
        Layout::right_to_left(Align::Center),
        |ui| {
            control(ui);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 24.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    icon(ui, glyph, 17., secondary(ui));
                    ui.add(egui::Label::new(title).wrap());
                },
            );
        },
    );
}

fn word_menu(
    ui: &mut Ui,
    response: &Response,
    current: Hotkey,
    case: Option<Hotkey>,
) -> Option<Hotkey> {
    use egui::Key;
    let id = response.id.with("word-menu");
    let clicked = response.clicked();
    if clicked {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    if !ui.memory(|m| m.is_popup_open(id)) {
        return None;
    }
    if !response.enabled() || ui.input(|i| i.key_pressed(Key::Escape)) {
        ui.memory_mut(|m| m.close_popup());
        response.request_focus();
        return None;
    }
    // Four rows and, if a key is reserved, up to two lines of explanation.
    const MENU_HEIGHT: f32 = 202.;
    const MENU_WIDTH: f32 = 220.;
    let position = if response.rect.bottom() + MENU_HEIGHT > ui.ctx().screen_rect().bottom() {
        egui::AboveOrBelow::Above
    } else {
        egui::AboveOrBelow::Below
    };
    let mut anchor = response.clone();
    anchor.rect.min.x = anchor.rect.right() - MENU_WIDTH;
    let mut choice = None;
    egui::popup::popup_above_or_below_widget(
        ui,
        id,
        &anchor,
        position,
        egui::popup::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            let mut items = Vec::with_capacity(WORD_KEYS.len());
            let mut current_index = 0;
            for key in WORD_KEYS {
                let free = key == Hotkey::Off || Some(key) != case;
                let name = if key == Hotkey::DoubleShift {
                    format!("2× {}", text::left_shift())
                } else {
                    key_name(key).to_owned()
                };
                let selected = current == key;
                let r = ui
                    .add_enabled_ui(free, |ui| {
                        let (rect, r) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
                        r.widget_info(|| {
                            WidgetInfo::selected(
                                WidgetType::SelectableLabel,
                                ui.is_enabled(),
                                selected,
                                &name,
                            )
                        });
                        if selected || r.hovered() || r.has_focus() {
                            let bg = if selected {
                                ui.visuals().selection.bg_fill
                            } else {
                                ui.visuals().faint_bg_color
                            };
                            ui.painter().rect_filled(rect, 7, bg);
                        }
                        if r.has_focus() {
                            ui.painter().rect_stroke(
                                rect,
                                7,
                                Stroke::new(1.25, accent(ui)),
                                egui::StrokeKind::Inside,
                            );
                        }
                        let fg = if selected {
                            accent(ui)
                        } else {
                            ui.visuals().text_color()
                        };
                        ui.painter().text(
                            rect.left_center() + vec2(11., 0.),
                            Align2::LEFT_CENTER,
                            name,
                            FontId::proportional(14.),
                            fg,
                        );
                        if selected {
                            Icon::Check.draw(
                                ui.painter(),
                                rect.right_center() - vec2(16., 0.),
                                15.,
                                fg,
                            );
                        }
                        r.on_hover_cursor(CursorIcon::PointingHand)
                    })
                    .inner;
                if free {
                    if r.clicked() {
                        ui.memory_mut(|m| m.close_popup());
                        response.request_focus();
                        if !selected {
                            choice = Some(key);
                        }
                        return;
                    }
                    if selected {
                        current_index = items.len();
                    }
                    items.push(r);
                } else {
                    r.on_disabled_hover_text(text::key_used_for_case());
                }
            }
            if let Some(key @ (Hotkey::Pause | Hotkey::F12)) = case {
                ui.label(
                    RichText::new(text::case_bound(key_name(key)))
                        .size(12.)
                        .color(secondary(ui)),
                );
            }
            picker::browse(ui, response, &items, current_index);
        },
    );
    choice
}

impl Settings {
    pub(super) fn shortcuts(&mut self, ui: &mut Ui) {
        let status = self.state.status.as_ref();
        let available = status.is_some() && !self.busy;
        let key = self.key();
        let case = status.and_then(|s| s.case_key).or_else(|| {
            if status.is_none() {
                Some(self.state.saved.case_hotkey)
            } else {
                None
            }
        });
        let word_conflict = status.is_some_and(|s| !s.word_available);
        let case_conflict = status.is_some_and(|s| !s.case_available);
        let mut choice = None;
        let title = text::word_selection_fix();
        shortcut_row(ui, Icon::Arrows, title, |ui| {
            let response = ui
                .add_enabled_ui(available, |ui| {
                    Binding::Word(key).show(ui, title, true, word_conflict)
                })
                .inner;
            let response = response.on_hover_text(text::shortcut_target());
            choice = word_menu(ui, &response, key, case);
        });
        if word_conflict {
            ui.label(
                RichText::new(text::key_unavailable())
                    .size(13.)
                    .color(ui.visuals().warn_fg_color),
            );
        }
        ui.separator();
        let title = text::undo_label();
        shortcut_row(ui, Icon::Undo, title, |ui| {
            if key == Hotkey::Off || word_conflict {
                ui.label(RichText::new(text::off()).color(secondary(ui)));
            } else {
                Binding::Undo(key).show(ui, title, false, false);
            }
        });
        ui.separator();
        let title = text::case_label();
        shortcut_row(ui, Icon::Letter, title, |ui| {
            let control = ui
                .add_enabled_ui(available, |ui| {
                    Binding::Case(case.unwrap_or(Hotkey::Off)).show(ui, title, true, case_conflict)
                })
                .inner;
            if control.clicked() {
                self.case_dialog = true;
            }
        });
        if case_conflict {
            ui.label(
                RichText::new(case_shortcut_hint(cfg!(target_os = "macos")))
                    .size(13.)
                    .color(ui.visuals().warn_fg_color),
            );
        }
        if let Some(key) = choice {
            self.send(Action::Hotkey(key));
        }
    }

    pub(super) fn show_case_keys(&mut self, ctx: &egui::Context) {
        let current = self.state.status.as_ref().and_then(|s| s.case_key);
        let word = self.key();
        let modal = modal(ctx, "case-keys").show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 88.0).min(410.0));
            ui.heading(text::case_title());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(strong(text::case_example(), 19.).color(secondary(ui)));
                icon(ui, Icon::ArrowRight, 18., secondary(ui));
                ui.label(strong(text::case_example().to_uppercase(), 19.).color(accent(ui)));
            });
            ui.add_space(5.);
            scroll(
                ui,
                egui::ScrollArea::vertical()
                    .max_height((ctx.screen_rect().height() - 224.).max(142.)),
                |ui| {
                    ui.label(text::case_explanation());
                    ui.add_space(6.0);
                    #[cfg(target_os = "linux")]
                    let available = self.state.desktop.x11
                        || self.state.status.as_ref().is_some_and(|s| s.panel);
                    #[cfg(target_os = "macos")]
                    let available = true;
                    if !available {
                        ui.label(text::case_wayland());
                    }
                    if current.is_none() {
                        ui.label(text::case_upgrade());
                    }
                    let choice = ui
                        .add_enabled_ui(!self.busy && current.is_some(), |ui| {
                            case_buttons(ui, current, word, available, cfg!(target_os = "macos"))
                        })
                        .inner;
                    if let Some(key) = choice {
                        self.send(Action::CaseKey(key));
                    }
                    ui.add_space(6.0);
                    if available
                        && current.is_some()
                        && case_keys(cfg!(target_os = "macos")).contains(&word)
                        && word != Hotkey::Off
                    {
                        ui.label(
                            RichText::new(text::word_bound(key_name(word)))
                                .size(13.)
                                .color(secondary(ui)),
                        );
                    }
                    if let Some(status) = self.state.status.as_ref() {
                        ui.label(case_note(status, cfg!(target_os = "macos")));
                    }
                    #[cfg(target_os = "macos")]
                    if current.is_some() {
                        ui.label(text::case_dictation());
                    }
                },
            );
            ui.add_space(10.);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                dismiss_button(ui, text::close(), false)
            })
            .inner
        });
        if modal.inner || modal.should_close() {
            self.case_dialog = false;
        }
    }
}
pub(super) fn case_note(status: &Status, macos: bool) -> String {
    if !status.case_available {
        let next = case_shortcut_hint(macos);
        return text::shortcut_busy(next);
    }
    if let Some(undo) = undo_key(status.hotkey).filter(|_| status.word_available) {
        return text::case_undo(&undo);
    }
    text::case_need_shortcut().into()
}

pub(super) fn case_buttons(
    ui: &mut Ui,
    current: Option<Hotkey>,
    word: Hotkey,
    available: bool,
    macos: bool,
) -> Option<Hotkey> {
    let mut selected = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().button_padding.x = 7.;
        let width = if macos { 55.0 } else { 98.0 };
        for &key in case_keys(macos) {
            let enabled = key == Hotkey::Off || (available && key != word);
            if ui
                .add_enabled_ui(enabled, |ui| {
                    button_with_width(ui, key_name(key), current == Some(key), width)
                })
                .inner
                && current != Some(key)
            {
                selected = Some(key);
            }
        }
    });
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_legend_distinguishes_sides_chords_and_sequences() {
        assert_eq!(
            Binding::Word(Hotkey::DoubleShift).pieces(),
            ("2×", text::left_shift())
        );
        assert_eq!(
            Binding::Undo(Hotkey::DoubleShift).pieces(),
            ("2×", text::right_shift())
        );
        assert_eq!(
            Binding::Case(Hotkey::DoubleRightOption).pieces(),
            ("2×", text::right_option())
        );
        for hotkey in [Hotkey::Pause, Hotkey::F12] {
            assert_eq!(Binding::Word(hotkey).pieces(), ("", key_name(hotkey)));
            assert_eq!(
                Binding::Undo(hotkey).pieces(),
                (text::shift_key(), key_name(hotkey))
            );
            assert_eq!(Binding::Case(hotkey).pieces(), ("", key_name(hotkey)));
        }
        assert_eq!(Binding::Undo(Hotkey::Off).pieces(), ("", text::off()));
    }
}
