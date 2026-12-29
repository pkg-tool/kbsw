//! Keyboard behavior shared by settings pickers and the word shortcut menu.
use super::{egui, focus, reveal, Ui};
use egui::{Key, Modifiers, Response, WidgetText};

/// Moving focus never commits a choice. Only rows that can be chosen take
/// part in the arrow-key order.
pub(super) fn browse(ui: &Ui, trigger: &Response, rows: &[Response], selected: usize) {
    if rows.is_empty() {
        return;
    }
    let count = rows.len();
    let focused = rows.iter().position(Response::has_focus);
    // Tab can leave the list at either end. Return to the visible trigger
    // instead of activating a setting behind the popup.
    if ui.input(|input| input.key_pressed(Key::Tab)) {
        let previous = ui.memory(|m| rows.iter().position(|r| m.had_focus_last_frame(r.id)));
        if let Some(index) = previous {
            let next = if ui.input(|i| i.modifiers.shift) {
                index.checked_sub(1)
            } else {
                Some(index + 1)
            };
            if let Some(row) = next.and_then(|i| rows.get(i)) {
                row.request_focus();
            } else {
                ui.memory_mut(|m| m.close_popup());
                trigger.request_focus();
            }
            return;
        }
    }
    // Pointer clicks read the input state. Do this before borrowing it mutably.
    let opened = trigger.clicked();
    let next = ui.input_mut(|input| {
        let index = focused.unwrap_or(selected);
        if opened {
            Some(selected)
        } else if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
            Some((index + 1) % count)
        } else if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
            Some((index + count - 1) % count)
        } else if input.consume_key(Modifiers::NONE, Key::Home) {
            Some(0)
        } else if input.consume_key(Modifiers::NONE, Key::End) {
            Some(count - 1)
        } else {
            None
        }
    });
    if let Some(index) = next {
        rows[index].request_focus();
    }
    if let Some(index) = next.or(focused) {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                rows[index].id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            )
        });
    } else if ui.input(|i| i.key_pressed(Key::Tab)) {
        ui.memory_mut(|m| m.close_popup());
    }
}

/// Show the native egui combo and return its trigger. A keyboard selection
/// must close the popup just like a pointer click, even on the current item.
pub(super) fn choose<T: PartialEq, S: Into<WidgetText>>(
    ui: &mut Ui,
    control: egui::ComboBox,
    current: &mut T,
    choices: impl IntoIterator<Item = (T, S)>,
    min_width: f32,
) -> Response {
    let mut picked = None;
    let picker = control.show_ui(ui, |ui| {
        ui.set_min_width(min_width);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        let mut selected = 0;
        let mut rows = Vec::new();
        for (value, label) in choices {
            let active = *current == value;
            if active {
                selected = rows.len();
            }
            let row = ui.selectable_label(active, label);
            reveal(ui, &row);
            if row.clicked() {
                picked = Some(value);
            }
            rows.push(row);
        }
        (rows, selected)
    });
    let mut response = picker.response;
    if let Some((rows, selected)) = picker.inner {
        if ui.input(|i| i.key_pressed(Key::Escape)) || !response.enabled() {
            ui.memory_mut(|m| m.close_popup());
            response.request_focus();
        } else if let Some(value) = picked {
            *current = value;
            response.mark_changed();
            ui.memory_mut(|m| m.close_popup());
            response.request_focus();
        } else {
            browse(ui, &response, &rows, selected);
        }
    }
    focus(ui, &response);
    response
}
