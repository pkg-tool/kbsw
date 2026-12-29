//! Live input on the main page uses the same service as the user's editor.
pub(super) mod keycaps;
use eframe::egui::{
    self, vec2, Align, Frame, Layout, Margin, Rect, RichText, Sense, Ui, WidgetInfo, WidgetType,
};
use kbd53_config::{AppMode, Hotkey};
use kbd53_i18n::text;

use super::{
    accent, accessible, focus, icon, key_name, reveal, secondary, strong, success, themed,
    undo_key, Icon,
};
use crate::control::Status;

fn inactive_hint(status: Option<&Status>, focused: bool) -> Option<&'static str> {
    let Some(status) = status else {
        return Some(text::sample_start());
    };
    if status.paused {
        Some(text::sample_resume())
    } else if status.layouts_changed {
        Some(text::status_restart())
    } else if status.restricted && !focused {
        Some(text::sample_focus())
    } else if status.restricted {
        Some(text::sample_unavailable())
    } else if status.mode == AppMode::Off {
        Some(text::status_disabled())
    } else {
        None
    }
}

fn hint(status: &Status, typing: bool) -> String {
    let example = status
        .example
        .map_or_else(text::sample_any_word, |(word, _)| word);
    if status.auto && status.mode == AppMode::Global {
        return if typing {
            text::sample_press_space().into()
        } else {
            text::sample_space(example)
        };
    }
    if !status.word_available {
        return text::hint_word_key().into();
    }
    let name = match status.hotkey {
        Hotkey::Off | Hotkey::DoubleRightOption if status.mode == AppMode::Manual => {
            return text::sample_pick_shortcut().into()
        }
        Hotkey::Off | Hotkey::DoubleRightOption => return text::sample_enable().into(),
        Hotkey::DoubleShift if typing => return text::sample_press_shift().into(),
        Hotkey::DoubleShift => text::sample_shift(),
        key => key_name(key),
    };
    if typing {
        text::sample_press_key(name)
    } else {
        text::sample_key(example, name)
    }
}

fn undo_hint(status: &Status) -> Option<String> {
    if !status.can_undo || !status.allows_fixes() || !status.word_available {
        return None;
    }
    let undo = undo_key(status.hotkey)?;
    Some(text::sample_undo(&undo))
}

fn field_id() -> egui::Id {
    egui::Id::new("input-test")
}

pub(crate) fn reset(ctx: &egui::Context, text: &mut String) {
    text.clear();
    let id = field_id();
    // Discard the widget's undo buffer as well as the visible text.
    egui::text_edit::TextEditState::default().store(ctx, id);
    ctx.memory_mut(|m| m.surrender_focus(id));
}

pub(super) fn show(
    ui: &mut Ui,
    text: &mut String,
    status: Option<&Status>,
    focused: bool,
) -> egui::Response {
    let id = field_id();
    let active = focused && ui.memory(|m| m.has_focus(id));
    let note = inactive_hint(status, active);
    let enabled = status.is_some_and(|s| !s.paused && !s.layouts_changed);
    // A changed layout alone is not evidence that a correction succeeded.
    let undo = if active && !text.is_empty() {
        status.and_then(undo_hint)
    } else {
        None
    };
    let confirmed = undo.is_some();
    let description = undo.or_else(|| note.map(str::to_owned)).or_else(|| {
        status.and_then(|s| {
            let at_boundary = s.auto
                && s.mode == AppMode::Global
                && text
                    .chars()
                    .next_back()
                    .is_some_and(|c| !c.is_alphanumeric());
            (!at_boundary).then(|| hint(s, !text.is_empty()))
        })
    });
    // A real conversion can change the active layout mid-test. Keep the
    // illustration steady until the field is empty. Only fixed strings are cached.
    let pair = ui.data_mut(|data| {
        let key = id.with("example");
        if text.is_empty() {
            data.insert_temp(key, status.and_then(|s| s.example));
        }
        data.get_temp::<Option<(&'static str, &'static str)>>(key)
            .flatten()
    });
    let background = ui.painter().add(egui::Shape::Noop);
    let frame = Frame::new()
        .inner_margin(Margin::symmetric(18, 15))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 18.;
            ui.set_width(ui.available_width());
            let banner =
                Rect::from_min_size(ui.next_widget_position(), vec2(ui.available_width(), 55.));
            let with_keys = banner.width() >= 350.;
            let room = if with_keys {
                banner.width() - 138.
            } else {
                banner.width()
            };
            ui.allocate_ui_with_layout(banner.size(), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_height(banner.height());
                ui.vertical(|ui| {
                    ui.set_width(room);
                    ui.spacing_mut().item_spacing.y = 5.;
                    let message = if text.is_empty() {
                        None
                    } else if status.is_some_and(|s| s.paused) {
                        Some(text::status_paused())
                    } else {
                        description.as_deref()
                    };
                    let caption = |ui: &mut Ui, label: &str| {
                        if confirmed {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.;
                                icon(ui, Icon::Check, 15., success(ui));
                                ui.label(strong(label, 13.).color(success(ui)));
                            });
                        } else {
                            ui.label(strong(label, 13.).color(secondary(ui)));
                        }
                    };
                    if let Some((from, to)) = pair {
                        caption(ui, message.unwrap_or(text::sample_title()));
                        let size = if room < 275. { 19. } else { 23. };
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 11.;
                            ui.label(strong(from, size));
                            icon(ui, Icon::ArrowRight, 20., secondary(ui));
                            ui.label(strong(to, size).color(if enabled {
                                accent(ui)
                            } else {
                                secondary(ui)
                            }));
                        });
                    } else {
                        ui.label(strong(text::sample_title(), 19.));
                        if let Some(message) = message {
                            caption(ui, message);
                        }
                    }
                });
            });
            if with_keys {
                keycaps::draw(
                    ui,
                    Rect::from_center_size(banner.right_center() - vec2(67., 1.), vec2(134., 55.)),
                    pair,
                    enabled,
                    confirmed,
                );
            }
            ui.add_space(8.);
            let empty = text.is_empty();
            let mut field = egui::TextEdit::singleline(text)
                .return_key(None)
                .id(id)
                .font(egui::FontId::proportional(15.))
                .margin(Margin {
                    left: 12,
                    right: if empty { 12 } else { 39 },
                    top: 10,
                    bottom: 10,
                })
                .desired_width(f32::INFINITY)
                .char_limit(512);
            if empty && enabled {
                field = field.hint_text(
                    RichText::new(description.as_deref().unwrap_or_default())
                        .size(14.)
                        .color(secondary(ui)),
                );
            }
            // On macOS an editable focus may only become known after a click.
            ui.visuals_mut().extreme_bg_color = themed(ui, 0x151d2d, 0xffffff);
            if confirmed {
                ui.visuals_mut().selection.stroke.color = success(ui);
            }
            let response = ui.add_enabled(enabled, field);
            accessible(&response, text::sample_title(), None);
            if let Some(help) = description {
                ui.ctx()
                    .accesskit_node_builder(id, |node| node.set_description(help.as_str()));
                if empty && !enabled {
                    // Keep the instruction legible even with the field disabled.
                    ui.painter().text(
                        response.rect.left_center(),
                        egui::Align2::LEFT_CENTER,
                        help,
                        egui::FontId::proportional(14.),
                        secondary(ui),
                    );
                }
            }
            if !empty {
                // egui 0.31 returns the inner text rectangle, excluding all margins.
                let rect = Rect::from_center_size(
                    response.rect.right_center() + vec2(19., 0.),
                    vec2(28., 28.),
                );
                let clear = ui
                    .interact(rect, id.with("clear"), Sense::click())
                    .on_hover_text(text::sample_clear());
                clear.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), text::sample_clear())
                });
                focus(ui, &clear);
                if clear.hovered() {
                    ui.painter()
                        .rect_filled(rect, 7, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                Icon::Close.draw(ui.painter(), rect.center(), 18., secondary(ui));
                if clear.clicked() {
                    reset(ui.ctx(), text);
                    if enabled {
                        response.request_focus();
                    }
                }
            }
            reveal(ui, &response);
            response
        });
    ui.painter().set(
        background,
        keycaps::surface(ui, frame.response.rect, enabled),
    );
    frame.inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Context, Event, PointerButton, RawInput, Rect};

    fn status() -> Status {
        Status::parse(r#"OK paused=false layout=Some("ru+mac") app=None events=12 auto=true corrections=1 hotkey=DoubleShift can_undo=true example=en"#).unwrap()
    }

    #[test]
    fn hints_follow_the_active_keyboard_and_both_shortcuts() {
        let mut s = status();
        assert!(hint(&s, false).contains("руддщ"));
        assert_eq!(hint(&s, true), "Press Space to check");
        assert_eq!(undo_hint(&s).as_deref(), Some("Undo — 2× Right Shift"));
        s.code = "com.apple.keylayout.ABC".into();
        s.example = kbd53_app::sources::preview::example("ru");
        s.auto = false;
        assert!(hint(&s, false).contains("ghbdtn"));
        assert_eq!(hint(&s, false), "Type ghbdtn and press Left Shift twice");
        assert_eq!(hint(&s, true), "Press Left Shift twice");
        s.hotkey = Hotkey::F12;
        assert!(undo_hint(&s).unwrap().contains("Shift+F12"));
        s.can_undo = false;
        assert!(undo_hint(&s).is_none());
        s.can_undo = true;
        s.hotkey = Hotkey::Off;
        assert!(undo_hint(&s).is_none());
        assert_eq!(hint(&s, false), "Enable auto-correct or choose a key");
        s.hotkey = Hotkey::Pause;
        s.paused = true;
        assert!(undo_hint(&s).is_none());
    }

    #[test]
    fn manual_only_and_key_conflicts_never_suggest_a_missing_shortcut() {
        let mut s = status();
        s.mode = AppMode::Manual;
        s.hotkey = Hotkey::F12;
        assert!(hint(&s, false).contains("F12"));
        assert_eq!(hint(&s, true), "Press the F12 key");
        s.case_available = false;
        assert!(undo_hint(&s).unwrap().contains("Shift+F12"));
        s.word_available = false;
        assert_eq!(hint(&s, false), "Choose another word shortcut");
        assert_eq!(hint(&s, true), "Choose another word shortcut");
        assert!(undo_hint(&s).is_none());
        s.word_available = true;
        s.hotkey = Hotkey::Off;
        assert_eq!(hint(&s, false), "Choose a word shortcut");
        s.mode = AppMode::Off;
        assert_eq!(inactive_hint(Some(&s), true), Some("Disabled here"));
    }

    #[test]
    fn uncertain_focus_allows_typing_and_pause_preserves_the_sample() {
        let ctx = Context::default();
        crate::view::configure(&ctx);
        let mut s = status();
        s.restricted = true;
        assert!(undo_hint(&s).is_none());
        assert_eq!(
            inactive_hint(Some(&s), false),
            Some("Click the field to test")
        );
        assert_eq!(
            inactive_hint(Some(&s), true),
            Some("Corrections unavailable")
        );
        let mut text = String::new();
        let draw = |text: &mut String, s: &Status, events| {
            let input = RawInput {
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let field = show(ui, text, Some(s), true);
                    assert_eq!(field.enabled(), !s.paused);
                    if field.enabled() {
                        field.request_focus();
                    }
                });
            });
        };
        draw(&mut text, &s, vec![]);
        draw(&mut text, &s, vec![Event::Text("ghbdtn".into())]);
        assert_eq!(text, "ghbdtn");
        s.restricted = false;
        s.paused = true;
        assert_eq!(inactive_hint(Some(&s), false), Some("Click Resume to test"));
        draw(&mut text, &s, vec![]);
        s.paused = false;
        draw(&mut text, &s, vec![]);
        assert_eq!(text, "ghbdtn");
    }

    #[test]
    fn clear_survives_an_undo_hint_disappearing_during_the_click() {
        let ctx = Context::default();
        crate::view::configure(&ctx);
        let mut s = status();
        let mut text = "привет ".to_owned();
        let mut first = true;
        let clear_pos = std::cell::Cell::new(egui::Pos2::ZERO);
        let mut draw = |text: &mut String, status: &Status, events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(444., 180.))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let field = show(ui, text, Some(status), true);
                    clear_pos.set(field.rect.right_center() + vec2(19., 0.));
                    if first {
                        field.request_focus();
                        first = false;
                    }
                });
            });
        };
        draw(&mut text, &s, vec![]);
        let pos = clear_pos.get();
        let button = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Default::default(),
        };
        draw(&mut text, &s, vec![]);
        draw(&mut text, &s, vec![Event::PointerMoved(pos)]);
        draw(&mut text, &s, vec![button(true)]);
        s.can_undo = false;
        draw(&mut text, &s, vec![]);
        draw(&mut text, &s, vec![button(false)]);
        assert!(text.is_empty());
        draw(&mut text, &s, vec![Event::Text("руддщ".into())]);
        assert_eq!(text, "руддщ");
    }
}
