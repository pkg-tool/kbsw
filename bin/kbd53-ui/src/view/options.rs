//! Secondary pages share the same controls on Linux and macOS.
mod apps;
#[cfg(test)]
mod editor_tests;
mod layouts;
mod rules;

use super::{
    accent, button, dismiss_button, focus, modal, panel, secondary, section, strong, Action, Align,
    Layout, Page, RichText, Settings, Ui,
};
use crate::editor::{Discard, Editor};
use eframe::egui;
use kbd53_i18n::text;

fn note(ui: &mut Ui, message: impl Into<String>) {
    ui.label(
        RichText::new(message.into())
            .size(13.0)
            .color(secondary(ui)),
    );
}

fn link(ui: &mut Ui, text: &str) -> bool {
    let response = ui.link(RichText::new(text).size(13.0).color(accent(ui)));
    focus(ui, &response);
    response.clicked()
}

fn label(id: &str) -> &str {
    id.strip_prefix("com.apple.keylayout.").unwrap_or(id)
}

impl Settings {
    pub(super) fn options(&mut self, ui: &mut Ui) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let mut action = None;
        let pending = self
            .state
            .status
            .as_ref()
            .and_then(|s| s.offer)
            .filter(|_| editor.cfg.rules.suggest_exceptions);
        let picking = self.state.picking;

        let dirty = editor.dirty();
        let shortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S);
        let mut save_clicked = false;
        let mut reload_clicked = false;
        // Keep the action row visible while scrolling long lists and previews.
        ui.horizontal(|ui| {
            ui.label(strong(editor.page.title(), 24.));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let allowed = !self.busy && !picking && dirty && editor.validation().is_none();
                let save = ui.add_enabled_ui(allowed, |ui| button(ui, text::save(), allowed));
                save.response
                    .on_hover_text(ui.ctx().format_shortcut(&shortcut));
                save_clicked = save.inner;
                ui.add_space(6.);
                reload_clicked = ui
                    .add_enabled_ui(!self.busy && !picking, |ui| link(ui, text::reload()))
                    .inner;
            });
        });
        ui.add_space(10.);
        super::scroll(
            ui,
            egui::ScrollArea::vertical()
                .id_salt(editor.page)
                .auto_shrink(false),
            |ui| {
                if self.busy {
                    ui.disable();
                }
                ui.spacing_mut().item_spacing.y = 6.;
                match editor.page {
                    Page::Layouts => editor.layouts_page(ui),
                    Page::Apps => editor.apps_page(ui, &self.state, &mut action),
                    Page::Rules => {
                        if let Some(id) = pending {
                            editor.offer(ui, id, &mut action, dirty);
                        }
                        editor.rules_page(ui);
                    }
                }
                editor.sample_panel(ui);
                ui.add_space(22.);
            },
        );
        // A final edit may arrive in the same frame as the button or shortcut.
        // Recheck the draft after drawing the inputs before saving or reloading.
        if action.is_none()
            && !self.busy
            && !picking
            && self.message.is_none()
            && editor.discard.is_none()
            && ui.memory(|m| m.top_modal_layer().is_none() && !m.any_popup_open())
        {
            if reload_clicked {
                if editor.confirm_leave(Discard::Reload) {
                    action = Some(Action::Open(editor.page));
                }
            } else if (save_clicked || ui.input_mut(|input| input.consume_shortcut(&shortcut)))
                && editor.dirty()
                && editor.validation().is_none()
            {
                action = Some(Action::Save(editor.save()));
            }
        }
        if let Some(action) = action {
            self.send(action);
        }
    }

    pub(super) fn confirm_edits(&mut self, ctx: &egui::Context) {
        if self.editor.as_ref().is_some_and(|e| e.discard.is_some()) {
            self.cancel_picker();
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Some(next) = editor.discard else { return };
        let reload = next == Discard::Reload;
        let mut leave = false;
        let mut save = false;
        let result = modal(ctx, "pending-edits").show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 80.).min(408.));
            ui.heading(text::unsaved_title());
            ui.add_space(6.);
            if reload {
                ui.label(text::discard_reload());
            } else {
                ui.label(text::discard_confirm(editor.page.title()));
            }
            let error = editor.validation().filter(|_| !reload);
            let valid = error.is_none() && !self.state.picking;
            if let Some(message) = error {
                ui.label(
                    RichText::new(message)
                        .size(13.)
                        .color(ui.visuals().warn_fg_color),
                );
            }
            ui.add_space(12.);
            if self.busy {
                ui.disable();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if reload {
                    leave = button(ui, text::reload(), true);
                } else {
                    save = ui
                        .add_enabled_ui(valid, |ui| button(ui, text::save(), true))
                        .inner;
                    leave = button(ui, text::discard(), false);
                }
                dismiss_button(ui, text::stay(), false)
            })
            .inner
        });
        if save {
            // A successful save continues to the original destination. If it
            // fails the worker keeps this editor and its draft intact.
            let change = editor.save();
            self.send(Action::Save(change));
        } else if !self.busy && (leave || result.inner || result.should_close()) {
            editor.discard = None;
            if leave {
                self.leave_editor(ctx, next);
            }
        }
    }
}

impl Editor {
    fn validation(&self) -> Option<&'static str> {
        match self.page {
            Page::Layouts if self.cfg.layouts.manual.len() == 1 => Some(text::manual_min_layouts()),
            Page::Rules if self.has_rule_draft() => self.rule_error(),
            _ => None,
        }
    }

    fn sample_panel(&mut self, ui: &mut Ui) {
        if self.sources.is_empty() {
            return;
        }
        section(ui, text::preview());
        panel(ui, |ui| {
            ui.horizontal(|ui| {
                let current = self.registry.layouts.iter().find(|l| l.id == self.source);
                let display =
                    current.map(|l| layouts::layout_title(&l.display_name, &self.sources));
                let control = super::combo("sample-source")
                    .selected_text(display.as_deref().unwrap_or(text::source()))
                    .width(154.)
                    .wrap();
                let choices = self
                    .registry
                    .layouts
                    .iter()
                    .map(|l| (l.id, layouts::layout_title(&l.display_name, &self.sources)));
                let picker = super::choose(ui, control, &mut self.source, choices, 0.);
                super::accessible(&picker, text::source(), display.as_deref());
                let word = ui.add(
                    egui::TextEdit::singleline(&mut self.sample)
                        .return_key(None)
                        .margin(egui::Margin::symmetric(10, 7))
                        .hint_text(RichText::new(text::preview_word()).color(secondary(ui)))
                        .char_limit(64)
                        .desired_width(f32::INFINITY),
                );
                super::reveal(ui, &word);
                super::accessible(&word, text::preview_word(), None);
                if picker.changed() || word.changed() {
                    self.sample_changed(word.changed());
                }
            });
            ui.add_space(4.0);
            ui.label(RichText::new(self.preview()).size(14.));
            note(ui, text::preview_help());
        });
    }
}
