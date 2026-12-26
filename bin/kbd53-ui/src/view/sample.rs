//! Live input on the main page uses the same service as the user's editor.
use eframe::egui::{self, Align, Layout, Margin, RichText, Ui};
use kbd53_config::{AppMode, Hotkey};
use kbd53_i18n::{tr, tr_format};

use super::{accent, key_name, secondary};
use crate::control::Status;

fn inactive_hint(status: Option<&Status>, focused: bool) -> Option<&'static str> {
    let Some(status) = status else {
        return Some(tr("Запустите kbd53", "Start kbd53"));
    };
    if status.paused {
        Some(tr("Нажмите «Продолжить»", "Click Resume to test"))
    } else if status.restricted && !focused {
        Some(tr("Нажмите в это поле", "Click the field to test"))
    } else if status.restricted {
        Some(tr("Исправления недоступны", "Corrections unavailable"))
    } else if status.mode == AppMode::Off {
        Some(tr("Здесь отключено", "Disabled here"))
    } else {
        None
    }
}

fn hint(status: &Status) -> String {
    let example = match status.code.as_str() {
        "ru" | "ru+mac" | "com.apple.keylayout.Russian" | "com.apple.keylayout.RussianWin" => {
            "руддщ"
        }
        "us" | "gb" | "com.apple.keylayout.ABC" | "com.apple.keylayout.US" => "ghbdtn",
        _ => tr("слово", "a word"),
    };
    if status.auto && status.mode == AppMode::Global {
        return tr_format!(
            "Наберите {example} и пробел",
            "Type {example} and press Space"
        );
    }
    if !status.word_available {
        return tr(
            "Смените клавишу исправления",
            "Choose another word shortcut",
        )
        .into();
    }
    let name = match status.hotkey {
        Hotkey::Off if status.mode == AppMode::Manual => {
            return tr("Выберите клавишу исправления", "Choose a word shortcut").into()
        }
        Hotkey::Off => {
            return tr(
                "Включите автоисправление или выберите клавишу",
                "Enable auto-correct or choose a key",
            )
            .into()
        }
        Hotkey::DoubleShift => tr("2× левый Shift", "Left Shift twice"),
        key => key_name(key),
    };
    tr_format!(
        "Наберите {example} и нажмите {name}",
        "Type {example} and press {name}"
    )
}

fn undo_hint(status: &Status) -> Option<String> {
    if !status.can_undo || !status.allows_fixes() || !status.word_available {
        return None;
    }
    let undo = match status.hotkey {
        Hotkey::Off => return None,
        Hotkey::DoubleShift => tr("2× правый Shift", "2× Right Shift").to_owned(),
        key => format!("Shift+{}", key_name(key)),
    };
    Some(tr_format!("Отменить — {undo}", "Undo — {undo}"))
}

pub(super) fn show(
    ui: &mut Ui,
    text: &mut String,
    status: Option<&Status>,
    focused: bool,
) -> egui::Response {
    let id = ui.make_persistent_id("input-test");
    let mut clear = false;
    let active = focused && ui.memory(|m| m.has_focus(id));
    let note = inactive_hint(status, active);
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Проверка ввода", "Input test")).size(15.0));
        if text.is_empty() {
            return;
        }
        // A pointer press hides the undo hint. Allocate Clear first so
        // it keeps the same widget ID until the button is released.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            clear = ui
                .link(
                    RichText::new(tr("Очистить", "Clear"))
                        .size(13.0)
                        .color(accent(ui)),
                )
                .clicked();
            if let Some(label) = note {
                ui.label(RichText::new(label).size(13.0).color(secondary(ui)));
            } else if active {
                if let Some(label) = status.and_then(undo_hint) {
                    ui.label(RichText::new(label).size(13.0).color(secondary(ui)));
                }
            }
        });
    });
    if clear {
        text.clear();
        egui::text_edit::TextEditState::default().store(ui.ctx(), id);
    }
    let empty = text.is_empty();
    let mut field = egui::TextEdit::singleline(text)
        .id(id)
        .font(egui::FontId::proportional(15.0))
        .margin(Margin::symmetric(10, 8))
        .desired_width(f32::INFINITY)
        .char_limit(512);
    if empty {
        let label = note.map(str::to_owned).or_else(|| status.map(hint));
        field = field.hint_text(RichText::new(label.unwrap_or_default()).color(secondary(ui)));
    }
    // macOS may not report an editable focus until the user clicks here.
    // Let the field receive focus even if corrections are currently blocked.
    let response = ui.add_enabled(status.is_some_and(|s| !s.paused), field);
    if clear && response.enabled() {
        response.request_focus();
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Context, Event, PointerButton, RawInput, Rect};

    fn status() -> Status {
        Status::parse(r#"OK paused=false layout=Some("ru+mac") app=None events=12 auto=true corrections=1 hotkey=DoubleShift can_undo=true"#).unwrap()
    }

    #[test]
    fn hints_follow_the_active_keyboard_and_both_shortcuts() {
        let mut s = status();
        assert!(hint(&s).contains("руддщ"));
        assert!(undo_hint(&s)
            .unwrap()
            .contains(tr("правый Shift", "Right Shift")));
        s.code = "com.apple.keylayout.ABC".into();
        s.auto = false;
        assert!(hint(&s).contains("ghbdtn"));
        assert!(hint(&s).contains(tr("левый Shift", "Left Shift")));
        s.hotkey = Hotkey::F12;
        assert!(undo_hint(&s).unwrap().contains("Shift+F12"));
        s.can_undo = false;
        assert!(undo_hint(&s).is_none());
        s.can_undo = true;
        s.hotkey = Hotkey::Off;
        assert!(undo_hint(&s).is_none());
        assert_eq!(hint(&s), "Включите автоисправление или выберите клавишу");
        s.hotkey = Hotkey::Pause;
        s.paused = true;
        assert!(undo_hint(&s).is_none());
    }

    #[test]
    fn manual_only_and_key_conflicts_never_suggest_a_missing_shortcut() {
        let mut s = status();
        s.mode = AppMode::Manual;
        s.hotkey = Hotkey::F12;
        assert!(hint(&s).contains("F12"));
        s.case_available = false;
        assert!(undo_hint(&s).unwrap().contains("Shift+F12"));
        s.word_available = false;
        assert_eq!(hint(&s), "Смените клавишу исправления");
        assert!(undo_hint(&s).is_none());
        s.word_available = true;
        s.hotkey = Hotkey::Off;
        assert_eq!(hint(&s), "Выберите клавишу исправления");
        s.mode = AppMode::Off;
        assert_eq!(inactive_hint(Some(&s), true), Some("Здесь отключено"));
    }

    #[test]
    fn uncertain_focus_allows_typing_and_pause_preserves_the_sample() {
        let ctx = Context::default();
        let mut s = status();
        s.restricted = true;
        assert!(undo_hint(&s).is_none());
        assert_eq!(inactive_hint(Some(&s), false), Some("Нажмите в это поле"));
        assert_eq!(
            inactive_hint(Some(&s), true),
            Some("Исправления недоступны")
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
        assert_eq!(inactive_hint(Some(&s), false), Some("Нажмите «Продолжить»"));
        draw(&mut text, &s, vec![]);
        s.paused = false;
        draw(&mut text, &s, vec![]);
        assert_eq!(text, "ghbdtn");
    }

    #[test]
    fn clear_survives_an_undo_hint_disappearing_during_the_click() {
        let ctx = Context::default();
        let mut s = status();
        let mut text = "привет ".to_owned();
        let mut first = true;
        let mut draw = |text: &mut String, status: &Status, events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(444., 96.))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let field = show(ui, text, Some(status), true);
                    if first {
                        field.request_focus();
                        first = false;
                    }
                });
            });
        };
        let pos = pos2(423., 17.);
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
