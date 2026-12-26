use eframe::egui::{self, RichText};
use kbd53_app::sources::preview;
use kbd53_config::{Rule, RulesConfig};
use kbd53_i18n::{tr, tr_format};

use super::{label, link, note, panel, section, Action, Editor, Ui};

fn offer_rule_note(entries: &[Rule], word: &str) -> Option<String> {
    let spelling = word.to_lowercase();
    let rule = entries
        .iter()
        .find(|r| !r.prefix && r.pattern.to_lowercase() == spelling)?;
    if let Some(target) = &rule.target {
        let name = label(target);
        let message = if rule.enabled {
            tr_format!(
                "Это заменит правило исправления в {name}.",
                "This will replace the correction rule for {name}."
            )
        } else {
            tr_format!(
                "Существующее отключённое правило исправления в {name} заменится исключением и снова включится.",
                "The disabled correction rule for {name} will become an exception and be re-enabled."
            )
        };
        Some(message)
    } else if !rule.enabled {
        Some(
            tr(
                "Существующее исключение снова включится.",
                "The existing exception will be re-enabled.",
            )
            .into(),
        )
    } else {
        None
    }
}

impl Editor {
    pub(super) fn offer(&self, ui: &mut Ui, id: u64, action: &mut Option<Action>, dirty: bool) {
        panel(ui, |ui| {
            ui.label(
                RichText::new(tr(
                    "Вы дважды отменили одно исправление",
                    "You undid the same fix twice",
                ))
                .strong(),
            );
            if dirty {
                note(
                    ui,
                    tr(
                        "Чтобы посмотреть предложение, сначала сохраните изменения.",
                        "Save changes first to view the suggestion.",
                    ),
                );
                return;
            }
            if let Some((_, word)) = self.review.as_ref().filter(|(current, _)| *current == id) {
                ui.label(tr_format!(
                    "Оставлять «{word}» как есть во всех раскладках?",
                    "Keep “{word}” unchanged in all layouts?"
                ));
                if let Some(message) = offer_rule_note(&self.cfg.rules.entries, word) {
                    note(ui, message);
                }
                if link(ui, tr("Защитить это слово", "Protect this word")) {
                    *action = Some(Action::Accept(id));
                }
            } else if link(ui, tr("Посмотреть слово", "View word")) {
                *action = Some(Action::Review(id));
            }
            if link(ui, tr("Больше не предлагать", "Don't suggest again")) {
                *action = Some(Action::Dismiss(id));
            }
        });
        ui.add_space(6.0);
    }

    pub(super) fn rule_error(&self) -> Option<&'static str> {
        let pattern = &self.rule.pattern;
        if pattern.is_empty() || pattern.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Some(tr(
                "Введите одно слово без пробелов.",
                "Enter a single word without spaces.",
            ));
        }
        if self.rule.prefix && pattern.chars().count() < 2 {
            return Some(tr(
                "Укажите хотя бы два символа в начале слова.",
                "Enter at least two characters for a prefix.",
            ));
        }
        let key = pattern.to_lowercase();
        if self.cfg.rules.entries.iter().enumerate().any(|(i, r)| {
            Some(i) != self.editing
                && r.prefix == self.rule.prefix
                && r.pattern.to_lowercase() == key
        }) {
            return Some(tr(
                "Такое правило уже есть. Отредактируйте его в списке.",
                "This rule already exists. Edit it in the list.",
            ));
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
        if let Some(index) = self.editing {
            self.cfg.rules.entries[index] = self.rule.clone();
        } else {
            self.cfg.rules.entries.push(self.rule.clone());
        }
        self.sample.clone_from(&self.rule.pattern);
        self.reset_rule();
    }

    pub(super) fn rules_page(&mut self, ui: &mut Ui) {
        panel(ui, |ui| {
            note(
                ui,
                tr(
                    "Правила действуют в авторежиме во всех раскладках, без учёта регистра. Ручная команда остаётся доступной.",
                    "Rules apply in auto mode across all layouts, case-insensitively. Manual fix stays available.",
                ),
            );
            ui.checkbox(
                &mut self.cfg.rules.suggest_exceptions,
                tr(
                    "Предлагать исключение после двух отмен",
                    "Suggest an exception after two undos",
                ),
            );
            if self.cfg.rules.suggest_exceptions {
                note(
                    ui,
                    tr(
                        "Предложение хранится в памяти пять минут. Слово попадёт в файл только после вашего согласия.",
                        "Suggestions stay in memory for five minutes and are saved only if you accept.",
                    ),
                );
            }
        });
        let editing = self.editing.is_some();
        section(
            ui,
            if editing {
                tr("Изменить правило", "Edit rule")
            } else {
                tr("Новое правило", "New rule")
            },
        );
        let before_rule = self.rule.clone();
        panel(ui, |ui| {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("match")
                    .selected_text(if self.rule.prefix {
                        tr("Начинается с", "Starts with")
                    } else {
                        tr("Точное слово", "Exact word")
                    })
                    .width(132.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.rule.prefix,
                            false,
                            tr("Точное слово", "Exact word"),
                        );
                        ui.selectable_value(
                            &mut self.rule.prefix,
                            true,
                            tr("Начинается с", "Starts with"),
                        );
                    });
                ui.add(
                    egui::TextEdit::singleline(&mut self.rule.pattern)
                        .id_salt("pattern")
                        .hint_text(tr("Как набрано", "As typed"))
                        .char_limit(256)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.horizontal_wrapped(|ui| {
                let current = self.rule.target.as_ref().map_or_else(
                    || tr("Оставить как есть", "Keep unchanged").to_owned(),
                    |id| {
                        let name = label(id);
                        tr_format!("Исправить в {name}", "Fix to {name}")
                    },
                );
                egui::ComboBox::from_id_salt("target")
                    .selected_text(current)
                    .width(174.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.rule.target,
                            None,
                            tr("Оставить как есть", "Keep unchanged"),
                        );
                        for source in &self.sources {
                            let name = label(&source.id);
                            ui.selectable_value(
                                &mut self.rule.target,
                                Some(source.id.clone()),
                                tr_format!("Исправить в {name}", "Fix to {name}"),
                            );
                        }
                    });
                let can_add = self.rule_error().is_none();
                if ui
                    .add_enabled(
                        can_add,
                        egui::Button::new(if editing {
                            tr("Изменить", "Update")
                        } else {
                            tr("Добавить", "Add")
                        }),
                    )
                    .clicked()
                {
                    self.commit_rule();
                }
                if (editing || !self.rule.pattern.is_empty()) && link(ui, tr("Отмена", "Cancel"))
                {
                    self.reset_rule();
                }
            });
            if let Some(message) =
                preview::draft_warning(&self.cfg, &self.registry.layouts, &self.rule, self.editing)
            {
                note(ui, message);
            }
        });
        if before_rule != self.rule {
            self.invalidate();
        }
        let count = self.cfg.rules.entries.len();
        section(
            ui,
            &tr_format!("Список правил · {count}", "Rules · {count}"),
        );
        let mut edit = None;
        let mut remove = None;
        let mut changed = false;
        panel(ui, |ui| {
            if self.cfg.rules.entries.is_empty() {
                note(
                    ui,
                    tr(
                        "Пока нет правил. Добавьте слово, которое не нужно исправлять.",
                        "No rules yet. Add a word to leave unchanged.",
                    ),
                );
            }
            let mut toggle = None;
            for (i, rule) in self.cfg.rules.entries.iter().enumerate() {
                ui.push_id(i, |ui| {
                    let suffix = if rule.prefix { "…" } else { "" };
                    let target = rule
                        .target
                        .as_ref()
                        .map_or(tr("оставить", "keep"), |s| label(s));
                    ui.horizontal_wrapped(|ui| {
                        let mut enabled = rule.enabled;
                        if ui
                            .add_enabled(!editing, egui::Checkbox::new(&mut enabled, ""))
                            .on_hover_text(tr("Включено", "Enabled"))
                            .changed()
                        {
                            toggle = Some(i);
                        }
                        ui.label(format!("{}{suffix} — {target}", rule.pattern));
                        ui.add_enabled_ui(!editing && self.rule.pattern.is_empty(), |ui| {
                            if link(ui, tr("Изменить", "Edit")) {
                                edit = Some(i);
                            }
                            if link(ui, tr("Удалить", "Delete")) {
                                remove = Some(i);
                            }
                        });
                    });
                    if let Some(message) = preview::warning(&self.cfg, &self.registry.layouts, rule)
                    {
                        ui.label(RichText::new(message).color(ui.visuals().warn_fg_color));
                    }
                });
            }
            if let Some(i) = toggle {
                self.cfg.rules.entries[i].enabled ^= true;
                changed = true;
            }
        });
        if let Some(i) = edit {
            self.editing = Some(i);
            self.rule = self.cfg.rules.entries[i].clone();
            self.invalidate();
            ui.scroll_to_cursor(Some(egui::Align::Max));
        }
        if let Some(i) = remove {
            self.cfg.rules.entries.remove(i);
            changed = true;
        }
        if changed {
            self.invalidate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offer_note_mentions_disabled_target_and_keep_rules() {
        let mut disabled_target = Rule {
            target: Some("com.apple.keylayout.Russian".into()),
            enabled: false,
            ..Rule::keep("ghbdtn".into())
        };
        let note = offer_rule_note(std::slice::from_ref(&disabled_target), "GHBDTN").unwrap();
        assert!(note.contains("отключённое") && note.contains("снова включится"));
        assert!(note.contains("Russian"));

        disabled_target.enabled = true;
        let note = offer_rule_note(std::slice::from_ref(&disabled_target), "ghbdtn").unwrap();
        assert!(note.contains("заменит правило исправления в Russian"));
        assert!(!note.contains("отключённое"));

        let mut keep = Rule::keep("ghbdtn".into());
        assert!(offer_rule_note(std::slice::from_ref(&keep), "ghbdtn").is_none());
        keep.enabled = false;
        assert!(offer_rule_note(&[keep], "ghbdtn")
            .unwrap()
            .contains("снова включится"));
    }
}
