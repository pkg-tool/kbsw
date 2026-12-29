use eframe::egui::{self, RichText};
use kbd53_app::sources::{preview, Source};
use kbd53_config::{Rule, RulesConfig};
use kbd53_i18n::text;

use super::super::{
    accessible, button, choose, combo, focus, icon, reveal, secondary, strong, toggle_row, Icon,
};
use super::layouts::layout_title;
use super::{link, note, panel, section, Action, Editor, Ui};
use crate::control::layout_name;

fn offer_rule_note(entries: &[Rule], word: &str) -> Option<String> {
    let spelling = word.to_lowercase();
    let rule = entries
        .iter()
        .find(|r| !r.prefix && r.pattern.to_lowercase() == spelling)?;
    if let Some(target) = &rule.target {
        let name = layout_name(target);
        let message = if rule.enabled {
            text::offer_replace(name)
        } else {
            text::offer_replace_disabled(name)
        };
        Some(message)
    } else if !rule.enabled {
        Some(text::offer_reenable().into())
    } else {
        None
    }
}

fn match_kind(prefix: bool) -> &'static str {
    if prefix {
        text::rule_prefix()
    } else {
        text::rule_exact()
    }
}

fn target_picker(ui: &mut Ui, target: &mut Option<String>, sources: &[Source]) {
    let current = target.as_deref().map_or_else(
        || text::rule_keep().to_owned(),
        |id| text::rule_target(layout_title(id, sources)),
    );
    let control = combo("target")
        .selected_text(current.as_str())
        .width(ui.available_width())
        .wrap();
    let choices =
        std::iter::once((None, text::rule_keep().to_owned())).chain(sources.iter().map(|s| {
            let name = layout_title(&s.id, sources);
            (Some(s.id.clone()), text::rule_target(name))
        }));
    let picker = choose(ui, control, target, choices, 0.);
    accessible(&picker, text::rule_action(), Some(&current));
}

fn rule_summary(ui: &mut Ui, rule: &Rule, sources: &[Source]) {
    let suffix = if rule.prefix { "…" } else { "" };
    let pattern = strong(format!("{}{suffix}", rule.pattern), 14.0);
    let target = rule.target.as_deref().map_or_else(
        || text::rule_protected().to_owned(),
        |id| layout_title(id, sources),
    );
    let width = (ui.available_width() - 168.0).max(0.0);
    ui.allocate_ui_with_layout(
        egui::vec2(width, ui.spacing().interact_size.y),
        egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
        |ui| {
            ui.set_width(width);
            let name = if rule.enabled {
                pattern
            } else {
                pattern.color(secondary(ui))
            };
            ui.add(egui::Label::new(name).wrap());
            icon(ui, Icon::ArrowRight, 15.0, secondary(ui));
            note(ui, target);
        },
    );
}

impl Editor {
    pub(super) fn offer(&self, ui: &mut Ui, id: u64, action: &mut Option<Action>, dirty: bool) {
        panel(ui, |ui| {
            ui.label(strong(text::offer_title(), 15.0));
            if dirty {
                note(ui, text::offer_save());
                return;
            }
            let reviewed = self.review.as_ref().filter(|(current, _)| *current == id);
            if let Some((_, word)) = reviewed {
                ui.label(text::offer_confirm(word));
                if let Some(message) = offer_rule_note(&self.cfg.rules.entries, word) {
                    note(ui, message);
                }
            }
            ui.horizontal_wrapped(|ui| {
                if reviewed.is_some() {
                    if button(ui, text::offer_protect(), true) {
                        *action = Some(Action::Accept(id));
                    }
                } else if button(ui, text::offer_show(), true) {
                    *action = Some(Action::Review(id));
                }
                if link(ui, text::offer_stop()) {
                    *action = Some(Action::Dismiss(id));
                }
            });
        });
        ui.add_space(6.0);
    }

    pub(super) fn rule_error(&self) -> Option<&'static str> {
        let pattern = &self.rule.pattern;
        if pattern.is_empty() || pattern.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Some(text::rule_single_word());
        }
        if self.rule.prefix && pattern.chars().count() < 2 {
            return Some(text::rule_prefix_min());
        }
        let key = pattern.to_lowercase();
        if self.cfg.rules.entries.iter().enumerate().any(|(i, r)| {
            Some(i) != self.editing
                && r.prefix == self.rule.prefix
                && r.pattern.to_lowercase() == key
        }) {
            return Some(text::rule_duplicate());
        }
        None
    }

    pub(crate) fn has_rule_draft(&self) -> bool {
        self.page == crate::editor::Page::Rules
            && (self.editing.is_some() || !self.rule.pattern.is_empty())
    }

    pub(crate) fn rules_with_draft(&self) -> Option<RulesConfig> {
        if !self.has_rule_draft() || self.rule_error().is_some() {
            return None;
        }
        let mut rules = self.cfg.rules.clone();
        if let Some(index) = self.editing {
            if let Some(slot) = rules.entries.get_mut(index) {
                *slot = self.rule.clone();
            }
        } else {
            rules.entries.push(self.rule.clone());
        }
        Some(rules)
    }

    fn reset_rule(&mut self) {
        self.editing = None;
        self.rule = Rule::keep(String::new());
        self.invalidate();
    }

    pub(super) fn commit_rule(&mut self) {
        self.preview_rule_pattern();
        let rule = std::mem::replace(&mut self.rule, Rule::keep(String::new()));
        if let Some(index) = self.editing.take() {
            self.rule_entries_mut()[index] = rule;
        } else {
            self.rule_entries_mut().push(rule);
        }
    }

    fn rule_form(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let control = combo("match")
                .selected_text(match_kind(self.rule.prefix))
                .width(148.0);
            let choices = [(false, text::rule_exact()), (true, text::rule_prefix())];
            let picker = choose(ui, control, &mut self.rule.prefix, choices, 0.);
            accessible(
                &picker,
                text::rule_match(),
                Some(match_kind(self.rule.prefix)),
            );
            let pattern = ui.add(
                egui::TextEdit::singleline(&mut self.rule.pattern)
                    .return_key(None)
                    .id_salt("pattern")
                    .margin(egui::Margin::symmetric(10, 7))
                    .hint_text(RichText::new(text::rule_input()).color(secondary(ui)))
                    .char_limit(256)
                    .desired_width(f32::INFINITY),
            );
            reveal(ui, &pattern);
            accessible(&pattern, text::rule_input(), None);
        });
        let validation = self.validation();
        if let Some(reason) = validation {
            ui.label(RichText::new(reason).color(ui.visuals().warn_fg_color));
        }

        ui.horizontal(|ui| {
            let draft = self.has_rule_draft();
            let actions = if draft { 198.0 } else { 108.0 };
            let width = (ui.available_width() - actions).max(0.0);
            ui.allocate_ui(egui::vec2(width, ui.spacing().interact_size.y), |ui| {
                ui.set_width(width);
                target_picker(ui, &mut self.rule.target, &self.sources);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let action = if self.editing.is_some() {
                    text::rule_update()
                } else {
                    text::rule_add()
                };
                let can_add = draft && validation.is_none();
                if ui
                    .add_enabled_ui(can_add, |ui| button(ui, action, false))
                    .inner
                {
                    self.commit_rule();
                }
                if self.has_rule_draft() && link(ui, text::cancel()) {
                    self.reset_rule();
                }
            });
        });
        if let Some(message) =
            preview::draft_warning(&self.cfg, &self.registry.layouts, &self.rule, self.editing)
        {
            ui.label(RichText::new(message).color(ui.visuals().warn_fg_color));
        }
    }

    pub(super) fn rules_page(&mut self, ui: &mut Ui) {
        panel(ui, |ui| {
            let suggest = &mut self.cfg.rules.suggest_exceptions;
            let subtitle = if *suggest {
                text::offer_retention()
            } else {
                ""
            };
            if toggle_row(ui, text::offer_enable(), subtitle, *suggest, true) {
                *suggest = !*suggest;
            }
        });
        let editing = self.editing.is_some();
        let form_top = ui.next_widget_position();
        section(
            ui,
            if editing {
                text::rule_edit()
            } else {
                text::rule_new()
            },
        );
        let before_rule = self.rule.clone();
        panel(ui, |ui| {
            self.rule_form(ui);
            if self.has_rule_draft() && self.rule_error().is_none() {
                let help = if editing {
                    text::rule_draft_edit(text::save(), text::rule_update())
                } else {
                    text::rule_draft_add(text::rule_add(), text::save())
                };
                note(ui, help);
            } else {
                note(ui, text::rule_explanation());
            }
        });
        if before_rule != self.rule {
            self.invalidate();
        }

        let count = self.cfg.rules.entries.len();
        section(ui, &text::rule_count(count));
        let mut edit = None;
        let mut remove = None;
        panel(ui, |ui| {
            if self.cfg.rules.entries.is_empty() {
                note(ui, text::rules_empty());
            }
            let mut toggle = None;
            let warnings = self.rule_warnings.rows(&self.cfg, &self.registry.layouts);
            for (i, rule) in self.cfg.rules.entries.iter().enumerate() {
                ui.push_id(i, |ui| {
                    if i != 0 {
                        ui.separator();
                    }
                    ui.horizontal(|ui| {
                        let mut enabled = rule.enabled;
                        let checkbox = ui
                            .add_enabled(!editing, egui::Checkbox::new(&mut enabled, ""))
                            .on_hover_text(text::rule_enabled());
                        let name = format!("{} · {}", match_kind(rule.prefix), rule.pattern);
                        focus(ui, &checkbox);
                        accessible(&checkbox, &name, None);
                        if checkbox.changed() {
                            toggle = Some(i);
                        }
                        rule_summary(ui, rule, &self.sources);
                        ui.add_enabled_ui(!editing && self.rule.pattern.is_empty(), |ui| {
                            if link(ui, text::edit()) {
                                edit = Some(i);
                            }
                            if link(ui, text::delete()) {
                                remove = Some(i);
                            }
                        });
                    });
                    if let Some(message) = warnings[i] {
                        ui.label(RichText::new(message).color(ui.visuals().warn_fg_color));
                    }
                });
            }
            if let Some(i) = toggle {
                self.rule_entries_mut()[i].enabled ^= true;
            }
        });
        if let Some(i) = edit {
            self.editing = Some(i);
            self.rule = self.cfg.rules.entries[i].clone();
            self.invalidate();
            ui.scroll_to_rect(
                egui::Rect::from_min_size(form_top, egui::Vec2::ZERO),
                Some(egui::Align::Min),
            );
        }
        if let Some(i) = remove {
            self.rule_entries_mut().remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_warnings_follow_edits_and_language_independently_of_the_draft() {
        crate::control::isolated_language_test(
            "view::options::rules::tests::saved_warnings_follow_edits_and_language_independently_of_the_draft",
            || {
                let mut editor = crate::editor::tests::test_editor(Default::default());
                let rows = |editor: &mut Editor| {
                    editor.rule_warnings.rows(&editor.cfg, &editor.registry.layouts).to_vec()
                };
                editor.rule = Rule {
                    prefix: true,
                    ..Rule::keep("GhB".into())
                };
                editor.commit_rule();
                editor.rule = Rule {
                    target: Some("ru".into()),
                    ..Rule::keep("ghbdtn".into())
                };
                assert_eq!(rows(&mut editor), [None]);
                editor.commit_rule();
                for &language in kbd53_i18n::LANGUAGES {
                    language.apply();
                    assert_eq!(rows(&mut editor), [
                        Some(text::warning_protected_prefix()),
                        Some(text::warning_prefix_priority())
                    ]);
                }
                editor.rule_entries_mut()[0].enabled = false;
                assert_eq!(rows(&mut editor), [None, None]);
                editor.rule_entries_mut()[0].enabled = true;
                assert!(rows(&mut editor)[1].is_some());
                editor.rule_entries_mut().remove(0);
                assert_eq!(rows(&mut editor), [None]);
                editor.editing = Some(0);
                editor.rule = Rule {
                    target: Some("missing".into()),
                    ..Rule::keep("ghbdtn".into())
                };
                assert_eq!(rows(&mut editor), [None]);
                editor.commit_rule();
                assert_eq!(rows(&mut editor), [Some(text::warning_missing_target())]);
            },
        );
    }

    #[test]
    fn offer_note_mentions_disabled_target_and_keep_rules() {
        let mut disabled_target = Rule {
            target: Some("com.apple.keylayout.Russian".into()),
            enabled: false,
            ..Rule::keep("ghbdtn".into())
        };
        let note = offer_rule_note(std::slice::from_ref(&disabled_target), "GHBDTN").unwrap();
        assert!(note.contains("disabled") && note.contains("re-enabled"));
        assert!(note.contains("Russian"));

        disabled_target.enabled = true;
        let note = offer_rule_note(std::slice::from_ref(&disabled_target), "ghbdtn").unwrap();
        assert!(note.contains("replace the correction rule for Russian"));
        assert!(!note.contains("disabled"));

        let mut keep = Rule::keep("ghbdtn".into());
        assert!(offer_rule_note(std::slice::from_ref(&keep), "ghbdtn").is_none());
        keep.enabled = false;
        assert!(offer_rule_note(&[keep], "ghbdtn")
            .unwrap()
            .contains("re-enabled"));
    }
}
