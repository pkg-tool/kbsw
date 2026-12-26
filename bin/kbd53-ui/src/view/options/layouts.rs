use eframe::egui::{self, RichText};
use kbd53_app::sources::Source;
use kbd53_config::LayoutsConfig;
use kbd53_i18n::{tr, tr_format};

use super::{accent, label, link, note, panel, section, Editor, Ui};

fn pairs(sources: &[Source]) -> impl Iterator<Item = (&Source, &Source)> {
    sources
        .iter()
        .enumerate()
        .flat_map(|(i, a)| sources[i + 1..].iter().map(move |b| (a, b)))
}

fn exact(a: &Source, b: &Source) -> [String; 2] {
    [format!("={}", a.id), format!("={}", b.id)]
}

fn pair_name(a: &Source, b: &Source) -> String {
    format!("{} / {}", label(&a.id), label(&b.id))
}

fn allowed(cfg: &LayoutsConfig, a: &Source, b: &Source) -> bool {
    cfg.allows_pair((&a.code, &a.id), (&b.code, &b.id))
}

fn matches_pair(entry: &[String; 2], a: &Source, b: &Source) -> bool {
    LayoutsConfig::matches_pair(entry, (&a.code, &a.id), (&b.code, &b.id))
}

fn split_pairs(cfg: &LayoutsConfig, sources: &[Source]) -> (Vec<[String; 2]>, Vec<[String; 2]>) {
    let selected = pairs(sources)
        .filter(|(a, b)| allowed(cfg, a, b))
        .map(|(a, b)| exact(a, b))
        .collect();
    let retained = cfg
        .pairs
        .iter()
        .filter(|entry| !pairs(sources).any(|(a, b)| matches_pair(entry, a, b)))
        .cloned()
        .collect();
    (selected, retained)
}

fn toggle_pair(cfg: &mut LayoutsConfig, sources: &[Source], pair: [String; 2], checked: bool) {
    let (mut selected, retained) = split_pairs(cfg, sources);
    if checked {
        if !selected.contains(&pair) {
            selected.push(pair);
        }
    } else {
        selected.retain(|p| p != &pair);
    }
    if selected.is_empty() && retained.is_empty() {
        return;
    }
    selected.extend(retained);
    cfg.pairs = selected;
}

fn single_pair(a: &Source, b: &Source) -> LayoutsConfig {
    LayoutsConfig {
        pairs: vec![exact(a, b)],
        manual: vec![a.id.clone(), b.id.clone()],
    }
}

fn effective(cfg: &LayoutsConfig, sources: &[Source]) -> String {
    let list = |items: Vec<String>| {
        if items.is_empty() {
            tr("нет доступных", "none available").to_owned()
        } else {
            items.join(", ")
        }
    };
    let manual = if cfg.manual.is_empty() {
        tr("все раскладки", "all layouts").to_owned()
    } else {
        list(
            sources
                .iter()
                .filter(|s| cfg.manual.contains(&s.id))
                .map(|s| label(&s.id).to_owned())
                .collect(),
        )
    };
    let auto = if cfg.pairs.is_empty() {
        tr("все пары", "all pairs").to_owned()
    } else {
        list(
            pairs(sources)
                .filter(|(a, b)| allowed(cfg, a, b))
                .map(|(a, b)| pair_name(a, b))
                .collect(),
        )
    };
    tr_format!(
        "Вручную — {manual}\nАвтоматически — {auto}",
        "Manual — {manual}\nAutomatic — {auto}"
    )
}

impl Editor {
    pub(super) fn layouts_page(&mut self, ui: &mut Ui) {
        panel(ui, |ui| {
            ui.label(RichText::new(self.registry.method).strong());
            for source in &self.sources {
                ui.horizontal_wrapped(|ui| {
                    let id = &source.id;
                    let text = if source.current {
                        tr_format!("{id} · сейчас", "{id} · active")
                    } else {
                        id.clone()
                    };
                    ui.label(RichText::new(text).color(if source.current {
                        accent(ui)
                    } else {
                        ui.visuals().text_color()
                    }));
                    let status = if source.dictionary {
                        tr("словарь", "dictionary")
                    } else {
                        tr("нет словаря", "no dictionary")
                    };
                    note(ui, format!("{status} · {}", source.language));
                });
            }
            if self.registry.current.is_none() && !self.sources.is_empty() {
                note(
                    ui,
                    tr(
                        "Текущий источник ввода недоступен.",
                        "Current input source is unavailable.",
                    ),
                );
            }
            if let Some(message) = &self.registry.note {
                ui.label(RichText::new(message).color(ui.visuals().warn_fg_color));
            }
        });
        section(ui, tr("Рабочая пара", "Active pair"));
        let before = self.cfg.layouts.clone();
        let cfg = &mut self.cfg.layouts;
        let sources = &self.sources;
        panel(ui, |ui| {
            note(
                ui,
                tr(
                    "Для слова, выделения и авторежима. Порядок и клавиатуры в системе сохранятся.",
                    "For word, selection, and auto mode. System order and keyboards stay unchanged.",
                ),
            );
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_label(cfg == &LayoutsConfig::default(), tr("Все", "All"))
                    .clicked()
                {
                    *cfg = LayoutsConfig::default();
                }
                for (a, b) in pairs(sources) {
                    let pair = single_pair(a, b);
                    if ui.selectable_label(*cfg == pair, pair_name(a, b)).clicked() {
                        *cfg = pair;
                    }
                }
            });
            ui.separator();
            ui.label(effective(cfg, sources));
            if !self.cfg.general.auto {
                note(ui, tr("Авторежим выключен.", "Auto-correct is off."));
            }
            if sources
                .iter()
                .enumerate()
                .any(|(i, a)| sources[..i].iter().any(|b| b.language == a.language))
            {
                note(
                    ui,
                    tr(
                        "Если варианты языка дают разные результаты, авторежим пропустит слово. Выберите точную пару.",
                        "If language variants differ, auto mode skips the word. Choose an exact pair.",
                    ),
                );
            }
            let missing = cfg
                .manual
                .iter()
                .filter(|id| !sources.iter().any(|s| &s.id == *id))
                .chain(cfg.pairs.iter().flatten().filter(|id| {
                    !sources
                        .iter()
                        .any(|s| LayoutsConfig::matches_selector((&s.code, &s.id), id))
                }))
                .map(String::as_str)
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                let list = missing.join(", ");
                ui.label(
                    RichText::new(tr_format!("Недоступны — {list}", "Unavailable — {list}"))
                        .color(ui.visuals().warn_fg_color),
                );
            }
            let advanced = if self.advanced {
                tr("Скрыть дополнительные настройки", "Hide advanced settings")
            } else {
                tr(
                    "Настроить вручную и автоматически отдельно",
                    "Configure manual and auto separately",
                )
            };
            if link(ui, advanced) {
                self.advanced = !self.advanced;
            }
        });
        if self.advanced {
            section(
                ui,
                tr("Вручную · слово и выделение", "Manual · word and selection"),
            );
            panel(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if link(ui, tr("Все", "All")) {
                        cfg.manual.clear();
                    }
                    for source in sources {
                        let mut checked = cfg.manual.is_empty() || cfg.manual.contains(&source.id);
                        let enabled = !checked
                            || if cfg.manual.is_empty() {
                                sources.len() > 1
                            } else {
                                cfg.manual.len() > 1
                            };
                        if ui
                            .add_enabled(
                                enabled,
                                egui::Checkbox::new(&mut checked, label(&source.id)),
                            )
                            .changed()
                        {
                            if checked {
                                cfg.manual.push(source.id.clone());
                            } else {
                                if cfg.manual.is_empty() {
                                    cfg.manual = sources.iter().map(|s| s.id.clone()).collect();
                                }
                                cfg.manual.retain(|id| id != &source.id);
                            }
                        }
                    }
                });
            });
            section(
                ui,
                tr(
                    "Автоматически · пары в обоих направлениях",
                    "Automatic · bidirectional pairs",
                ),
            );
            panel(ui, |ui| {
                note(
                    ui,
                    tr(
                        "Изменение флажков закрепит точные варианты текущих клавиатур; отсутствующие пары сохранятся. «Все» включает и будущие пары.",
                        "Changing checkboxes pins the exact current keyboard variants; unavailable pairs are kept. “All” also includes future pairs.",
                    ),
                );
                ui.horizontal_wrapped(|ui| {
                    if link(ui, tr("Все", "All")) {
                        cfg.pairs.clear();
                    }
                    let (selected, retained) = split_pairs(cfg, sources);
                    for (a, b) in pairs(sources) {
                        let pair = exact(a, b);
                        let mut checked = selected.contains(&pair);
                        let enabled = !checked || selected.len() + retained.len() > 1;
                        if ui
                            .add_enabled(
                                enabled,
                                egui::Checkbox::new(&mut checked, pair_name(a, b)),
                            )
                            .changed()
                        {
                            toggle_pair(cfg, sources, pair, checked);
                        }
                    }
                });
            });
        }
        if before != self.cfg.layouts {
            self.invalidate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source(id: &str) -> Source {
        Source {
            id: id.into(),
            code: id.split('+').next().unwrap().into(),
            current: false,
            language: "ru".into(),
            dictionary: true,
        }
    }
    #[test]
    fn one_pair_is_exact_and_a_missing_variant_never_widens_it() {
        let sources = [source("us"), source("ru"), source("ru+mac")];
        let cfg = single_pair(&sources[0], &sources[1]);
        assert!(allowed(&cfg, &sources[1], &sources[0]));
        assert!(!allowed(&cfg, &sources[0], &sources[2]));
        assert_eq!(cfg.manual, ["us", "ru"]);
        assert!(effective(&cfg, &sources[1..]).contains("нет доступных"));
    }

    #[test]
    fn toggling_pairs_preserves_missing_entries_and_never_lifts_all_restrictions() {
        let sources = [source("us"), source("de"), source("ru")];
        let mut cfg = LayoutsConfig {
            pairs: vec![["us".into(), "fr".into()]],
            manual: Vec::new(),
        };
        let us_ru = exact(&sources[0], &sources[2]);
        toggle_pair(&mut cfg, &sources, us_ru.clone(), true);
        assert_eq!(cfg.pairs, [us_ru.clone(), ["us".into(), "fr".into()]]);

        // Removing the only active pair keeps the unavailable pair restriction.
        toggle_pair(&mut cfg, &sources, us_ru.clone(), false);
        assert_eq!(cfg.pairs, [["us", "fr"]]);

        // When no unavailable pair remains, unchecking the last active pair is refused.
        cfg.pairs = vec![us_ru.clone()];
        toggle_pair(&mut cfg, &sources, us_ru.clone(), false);
        assert_eq!(cfg.pairs, [us_ru]);
    }
}
