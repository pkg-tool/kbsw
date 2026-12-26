//! Secondary pages share the same controls on Linux and macOS.
mod apps;
mod layouts;
mod rules;

use super::{
    accent, button, panel, secondary, section, Action, Align, Layout, Page, RichText, Settings, Ui,
};
use crate::editor::{Discard, Editor};
use eframe::egui;
use kbd53_i18n::tr;

fn note(ui: &mut Ui, message: impl Into<String>) {
    ui.label(
        RichText::new(message.into())
            .size(13.0)
            .color(secondary(ui)),
    );
}

fn link(ui: &mut Ui, text: &str) -> bool {
    ui.link(RichText::new(text).size(14.0).color(accent(ui)))
        .clicked()
}

fn label(id: &str) -> &str {
    id.strip_prefix("com.apple.keylayout.").unwrap_or(id)
}

impl Settings {
    pub(super) fn options(&mut self, ui: &mut Ui) {
        ui.style_mut()
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(14.5));
        ui.style_mut()
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
        ui.spacing_mut().item_spacing.y = 6.0;
        let Some(editor) = &mut self.editor else {
            return;
        };
        let mut back = false;
        let mut close = false;
        let mut action = None;
        let pending = self.state.status.as_ref().and_then(|s| s.offer);
        let picking = self.state.picking;
        let ids = self.state.status.as_ref().and_then(|s| s.app_ids);
        let memory = self
            .state
            .status
            .as_ref()
            .map(|s| s.memory)
            .unwrap_or_default();
        #[cfg(target_os = "linux")]
        let x11 = self.state.desktop.x11;
        #[cfg(not(target_os = "linux"))]
        let x11 = false;
        ui.add_enabled_ui(!self.busy, |ui| {
            let (title, salt) = match editor.page {
                Page::Layouts => (tr("Раскладки", "Layouts"), "layouts"),
                Page::Rules => (tr("Правила", "Rules"), "rules"),
                Page::Apps => (tr("Приложения", "Apps"), "apps"),
            };
            let dirty = editor.dirty();
            ui.horizontal(|ui| {
                if link(ui, tr("Назад", "Back")) {
                    if dirty {
                        editor.discard = Some(Discard::Back);
                    } else {
                        back = true;
                    }
                }
                ui.add_space(6.0);
                ui.label(RichText::new(title).size(20.0).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let allowed = !picking && dirty && editor.validation().is_none();
                    if ui
                        .add_enabled_ui(allowed, |ui| button(ui, tr("Сохранить", "Save"), true))
                        .inner
                    {
                        editor.discard = None;
                        action = Some(Action::Save(editor.save()));
                    }
                    if !picking && link(ui, tr("Обновить", "Reload")) {
                        if dirty {
                            editor.discard = Some(Discard::Reload);
                        } else {
                            action = Some(Action::Open(editor.page));
                        }
                    }
                });
            });
            if let Some(pending_discard) = editor.discard {
                let (prompt, confirm) = match pending_discard {
                    Discard::Back | Discard::Close => (
                        tr(
                            "Отменить несохранённые изменения?",
                            "Discard unsaved changes?",
                        ),
                        tr("Отменить", "Discard"),
                    ),
                    Discard::Reload => (
                        tr(
                            "Отменить несохранённые изменения и обновить?",
                            "Discard unsaved changes and reload?",
                        ),
                        tr("Обновить", "Reload"),
                    ),
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(prompt);
                    if link(ui, confirm) {
                        editor.discard = None;
                        match pending_discard {
                            Discard::Back => back = true,
                            Discard::Reload => action = Some(Action::Open(editor.page)),
                            Discard::Close => close = true,
                        }
                    }
                    if link(ui, tr("Остаться", "Stay")) {
                        editor.discard = None;
                    }
                });
            }
            if let Some(reason) = editor.validation() {
                ui.label(RichText::new(reason).color(ui.visuals().warn_fg_color));
            }
            ui.add_space(5.0);
            egui::ScrollArea::vertical()
                .id_salt(salt)
                .auto_shrink(false)
                .show(ui, |ui| {
                    match editor.page {
                        Page::Layouts => editor.layouts_page(ui),
                        Page::Apps => editor.apps_page(ui, ids, memory, picking, x11, &mut action),
                        Page::Rules => {
                            if let Some(id) = pending {
                                editor.offer(ui, id, &mut action, dirty);
                            }
                            editor.rules_page(ui);
                        }
                    }
                    editor.sample_panel(ui);
                    ui.add_space(12.0);
                });
        });
        if close {
            #[cfg(target_os = "macos")]
            self.hide();
            #[cfg(target_os = "linux")]
            {
                self.editor = None;
                if picking {
                    self.send(Action::Pick(false));
                }
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else if back {
            self.editor = None;
            if picking {
                self.send(Action::Pick(false));
            }
        } else if let Some(action) = action {
            self.send(action);
        }
    }
}

impl Editor {
    fn validation(&self) -> Option<&'static str> {
        match self.page {
            Page::Layouts if self.cfg.layouts.manual.len() == 1 => Some(tr(
                "Выберите хотя бы две раскладки для ручного исправления.",
                "Select at least two layouts for manual fixes.",
            )),
            Page::Rules if self.has_rule_draft() => self.rule_error(),
            _ => None,
        }
    }

    fn sample_panel(&mut self, ui: &mut Ui) {
        if self.sources.is_empty() {
            return;
        }
        section(ui, tr("Предпросмотр", "Preview"));
        panel(ui, |ui| {
            let mut changed = false;
            ui.horizontal(|ui| {
                let current = self.registry.layouts.iter().find(|l| l.id == self.source);
                egui::ComboBox::from_id_salt("sample-source")
                    .selected_text(
                        current
                            .map_or(tr("Источник", "Source"), |l| label(&l.display_name)),
                    )
                    .width(118.0)
                    .show_ui(ui, |ui| {
                        for l in &self.registry.layouts {
                            changed |= ui
                                .selectable_value(&mut self.source, l.id, label(&l.display_name))
                                .clicked();
                        }
                    });
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.sample)
                            .hint_text(tr("Пример слова", "Sample word"))
                            .char_limit(64)
                            .desired_width(f32::INFINITY),
                    )
                    .changed();
            });
            if changed {
                self.invalidate();
            }
            ui.add_space(4.0);
            ui.label(self.preview());
            note(
                ui,
                tr(
                    "Только пример. Текст в приложениях и раскладка не изменятся.",
                    "Example only. App text and active layout will not change.",
                ),
            );
        });
    }
}
