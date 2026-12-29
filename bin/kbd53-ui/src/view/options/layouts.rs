use eframe::egui::{self, RichText};
use kbd53_app::sources::Source;
use kbd53_config::LayoutsConfig;
use kbd53_i18n::text;

use super::super::{accessible, chip, focus, icon, secondary, strong, Icon};
use super::{label, link, note, panel, section, Editor, Ui};
use crate::control::layout_name;

fn pairs(sources: &[Source]) -> impl Iterator<Item = (&Source, &Source)> {
    sources
        .iter()
        .enumerate()
        .flat_map(|(i, a)| sources[i + 1..].iter().map(move |b| (a, b)))
}

fn exact(a: &Source, b: &Source) -> [String; 2] {
    [format!("={}", a.id), format!("={}", b.id)]
}

pub(super) fn layout_title(id: &str, sources: &[Source]) -> String {
    kbd53_app::sources::layout_title(id, sources.iter().map(|s| s.id.as_str()))
}

// A language code is useful only when it identifies a single active variant.
fn pair_tag(source: &Source, sources: &[Source]) -> String {
    if source.language.len() == 2
        && !sources
            .iter()
            .any(|s| s.id != source.id && s.language == source.language)
    {
        source.language.to_ascii_uppercase()
    } else {
        label(&source.id).to_owned()
    }
}

fn pair_name(a: &Source, b: &Source, sources: &[Source]) -> String {
    format!("{} / {}", pair_tag(a, sources), pair_tag(b, sources))
}

fn pair_description(a: &Source, b: &Source, sources: &[Source]) -> String {
    format!(
        "{} / {}",
        layout_title(&a.id, sources),
        layout_title(&b.id, sources)
    )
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
            text::layouts_none().to_owned()
        } else {
            items.join(", ")
        }
    };
    let manual = if cfg.manual.is_empty() {
        text::layouts_all().to_owned()
    } else {
        list(
            sources
                .iter()
                .filter(|s| cfg.manual.contains(&s.id))
                .map(|s| layout_title(&s.id, sources))
                .collect(),
        )
    };
    let auto = if cfg.pairs.is_empty() {
        text::layouts_all_pairs().to_owned()
    } else {
        list(
            pairs(sources)
                .filter(|(a, b)| allowed(cfg, a, b))
                .map(|(a, b)| pair_name(a, b, sources))
                .collect(),
        )
    };
    text::layouts_summary(auto, &manual)
}

fn source_row(ui: &mut Ui, source: &Source) {
    // Keep the exact variant visible alongside its familiar, translated name.
    // Two macOS input sources can share a language and still map keys differently.
    let name = layout_name(&source.id);
    let id = label(&source.id);
    let (status, color) = if source.dictionary {
        (text::layout_dictionary(), secondary(ui))
    } else {
        (text::layout_no_dictionary(), ui.visuals().warn_fg_color)
    };
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let detail = format!("{status} · {}", source.language.to_uppercase());
            let size = egui::vec2(ui.available_width() * 0.42, ui.spacing().interact_size.y);
            ui.allocate_ui(size, |ui| {
                ui.add(egui::Label::new(RichText::new(detail).size(13.0).color(color)).wrap());
            });
            icon(ui, Icon::Book, 15.0, color);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                |ui| {
                    ui.add(egui::Label::new(strong(name, 14.0)).wrap())
                        .on_hover_text(&source.id);
                    if id != name {
                        note(ui, id);
                    }
                    if source.current {
                        chip(ui, text::layout_active(), true);
                    }
                },
            );
        });
    });
}

fn all_choice(ui: &mut Ui, selected: bool, group: &str) -> bool {
    let response = ui.selectable_label(selected, text::pair_all());
    focus(ui, &response);
    accessible(&response, &format!("{group} · {}", text::pair_all()), None);
    response.clicked()
}

fn presets(ui: &mut Ui, cfg: &mut LayoutsConfig, sources: &[Source]) {
    ui.horizontal_wrapped(|ui| {
        if all_choice(ui, cfg == &LayoutsConfig::default(), text::pair_title()) {
            *cfg = LayoutsConfig::default();
        }
        for (a, b) in pairs(sources) {
            let pair = single_pair(a, b);
            let description = pair_description(a, b, sources);
            let choice = ui
                .selectable_label(*cfg == pair, pair_name(a, b, sources))
                .on_hover_text(&description);
            focus(ui, &choice);
            accessible(&choice, &description, None);
            if choice.clicked() {
                *cfg = pair;
            }
        }
    });
}

fn manual_choices(ui: &mut Ui, cfg: &mut LayoutsConfig, sources: &[Source]) {
    ui.horizontal_wrapped(|ui| {
        if all_choice(ui, cfg.manual.is_empty(), text::pair_manual()) {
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
            let title = layout_title(&source.id, sources);
            let checkbox = ui
                .add_enabled(enabled, egui::Checkbox::new(&mut checked, title.as_str()))
                .on_hover_text(&source.id);
            let name = format!("{} · {title}", text::pair_manual());
            focus(ui, &checkbox);
            accessible(&checkbox, &name, None);
            if checkbox.changed() {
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
}

fn auto_choices(ui: &mut Ui, cfg: &mut LayoutsConfig, sources: &[Source]) {
    ui.horizontal_wrapped(|ui| {
        if all_choice(ui, cfg.pairs.is_empty(), text::pair_auto()) {
            cfg.pairs.clear();
        }
        let (selected, retained) = split_pairs(cfg, sources);
        for (a, b) in pairs(sources) {
            let pair = exact(a, b);
            let mut checked = selected.contains(&pair);
            let enabled = !checked || selected.len() + retained.len() > 1;
            let description = pair_description(a, b, sources);
            let checkbox = ui
                .add_enabled(
                    enabled,
                    egui::Checkbox::new(&mut checked, pair_name(a, b, sources)),
                )
                .on_hover_text(&description);
            let name = format!("{} · {description}", text::pair_auto());
            focus(ui, &checkbox);
            accessible(&checkbox, &name, None);
            if checkbox.changed() {
                toggle_pair(cfg, sources, pair, checked);
            }
        }
    });
}

impl Editor {
    pub(super) fn layouts_page(&mut self, ui: &mut Ui) {
        panel(ui, |ui| {
            let sources = &self.sources;
            ui.horizontal_wrapped(|ui| {
                ui.label(strong(text::layouts_system(), 15.0));
                if !self.registry.method.is_empty() {
                    note(ui, self.registry.method);
                }
            });
            for source in sources {
                source_row(ui, source);
            }
            if self.registry.current.is_none() && !sources.is_empty() {
                note(ui, text::source_unavailable());
            }
            if let Some(message) = self.registry.note() {
                ui.label(RichText::new(message).color(ui.visuals().warn_fg_color));
            }
        });

        section(ui, text::pair_title());
        let before = self.cfg.layouts.clone();
        panel(ui, |ui| {
            let sources = &self.sources;
            let cfg = &mut self.cfg.layouts;
            presets(ui, cfg, sources);
            note(ui, text::pair_help());
            ui.separator();
            ui.label(effective(cfg, sources));
            if !self.cfg.general.auto {
                note(ui, text::pair_auto_off());
            }
            if sources
                .iter()
                .enumerate()
                .any(|(i, a)| sources[..i].iter().any(|b| b.language == a.language))
            {
                note(ui, text::pair_variants());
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
                ui.label(
                    RichText::new(text::pair_missing(missing.join(", ")))
                        .color(ui.visuals().warn_fg_color),
                );
            }
            let advanced = if self.advanced {
                text::pair_less()
            } else {
                text::pair_more()
            };
            if link(ui, advanced) {
                self.advanced = !self.advanced;
            }
            // Keep the reason for a disabled Save action visible even if the
            // user collapses the manual settings with only one layout selected.
            if !self.advanced {
                if let Some(reason) = self.validation() {
                    ui.label(RichText::new(reason).color(ui.visuals().warn_fg_color));
                }
            }
        });
        if self.advanced {
            section(ui, text::pair_manual());
            panel(ui, |ui| {
                manual_choices(ui, &mut self.cfg.layouts, &self.sources);
                if let Some(reason) = self.validation() {
                    ui.label(RichText::new(reason).color(ui.visuals().warn_fg_color));
                }
            });
            section(ui, text::pair_auto());
            panel(ui, |ui| {
                auto_choices(ui, &mut self.cfg.layouts, &self.sources);
                note(ui, text::pair_advanced_help());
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
    fn pair_labels_distinguish_variants_of_the_same_language() {
        let mut sources = [source("us"), source("ru"), source("ru+mac")];
        sources[0].language = "en".into();
        let [us, ru, mac] = &sources;
        assert_eq!(pair_name(us, ru, &sources[..2]), "EN / RU");
        assert_eq!(pair_name(us, ru, &sources), "EN / ru");
        assert_eq!(pair_name(us, mac, &sources), "EN / ru+mac");
    }

    #[test]
    fn one_pair_is_exact_and_a_missing_variant_never_widens_it() {
        let sources = [source("us"), source("ru"), source("ru+mac")];
        let cfg = single_pair(&sources[0], &sources[1]);
        assert!(allowed(&cfg, &sources[1], &sources[0]));
        assert!(!allowed(&cfg, &sources[0], &sources[2]));
        assert_eq!(cfg.manual, ["us", "ru"]);
        assert!(effective(&cfg, &sources[1..]).contains("none available"));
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
