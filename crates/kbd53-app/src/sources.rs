//! Shared layout and dictionary diagnostics for CLI and settings views.

pub mod preview;

use std::collections::HashMap;

use kbd53_config::{Config, RulesConfig};
use kbd53_core::detector::{RuleAction, TargetError, WordRules};
use kbd53_core::{Layout, LayoutId};
use kbd53_i18n::{tr, tr_format};

use crate::dictionary;

/// Resolve persistent IDs only against the current desktop snapshot. A
/// missing or duplicate target vetoes automatic fallback to another layout.
#[must_use]
pub fn word_rules(config: &RulesConfig, layouts: &[Layout]) -> WordRules {
    let mut rules = WordRules::default();
    for rule in config.entries.iter().filter(|r| r.enabled) {
        let action = rule.target.as_deref().map_or(RuleAction::Keep, |id| {
            target_layout(layouts, id)
                .map(|layout| RuleAction::Use(layout.id))
                .unwrap_or_else(RuleAction::Unavailable)
        });
        rules.insert(&rule.pattern, rule.prefix, action);
    }
    rules
}

fn target_layout<'a>(layouts: &'a [Layout], id: &str) -> Result<&'a Layout, TargetError> {
    let mut matches = layouts.iter().filter(|layout| layout.display_name == id);
    let first = matches.next().ok_or(TargetError::Missing)?;
    if matches.next().is_some() {
        return Err(TargetError::Ambiguous);
    }
    Ok(first)
}

/// Diagnostic snapshot of one usable keyboard layout without keymap contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// Full desktop source identifier (`Layout::display_name`).
    pub id: String,
    /// Base XKB/language code (`Layout::code`).
    pub code: String,
    /// Dictionary language code (`Layout::language`).
    pub language: String,
    /// Whether the language is enabled in `rules.dictionaries` and found on disk.
    pub dictionary: bool,
    /// Whether this source is currently active.
    pub current: bool,
}

/// Build diagnostic entries for the desktop's ordered layout list.
#[must_use]
pub fn describe(layouts: &[Layout], current: Option<LayoutId>, cfg: &Config) -> Vec<Source> {
    let dirs = dictionary::default_dirs();
    describe_with(layouts, current, |lang| {
        cfg.rules.dictionaries.iter().any(|item| item == lang)
            && dictionary::source_summary(lang, &dirs).is_some()
    })
}

fn describe_with<'a>(
    layouts: &'a [Layout],
    current: Option<LayoutId>,
    mut has_dictionary: impl FnMut(&'a str) -> bool,
) -> Vec<Source> {
    let mut cache: HashMap<&'a str, bool> = HashMap::new();
    layouts
        .iter()
        .map(|layout| {
            let dictionary = *cache
                .entry(layout.language.as_str())
                .or_insert_with(|| has_dictionary(&layout.language));
            Source {
                id: layout.display_name.clone(),
                code: layout.code.clone(),
                language: layout.language.clone(),
                dictionary,
                current: current == Some(layout.id),
            }
        })
        .collect()
}

fn push_unique<'a>(out: &mut Vec<&'a str>, value: &'a str) {
    if !out.contains(&value) {
        out.push(value);
    }
}

/// Format a compact overview of layouts, pairs, variants and gaps.
/// Rule entries are never inspected or included in the returned text.
#[must_use]
pub fn summary(sources: &[Source], cfg: &Config) -> String {
    let mut lines = Vec::new();
    if sources.is_empty() {
        lines.push(
            tr(
                "Пригодные раскладки не найдены.",
                "No usable layouts found.",
            )
            .into(),
        );
    } else {
        match sources.iter().find(|s| s.current) {
            Some(active) => lines.push(tr_format!(
                "Текущая раскладка: {}.",
                "Current layout: {}.",
                active.id
            )),
            None => lines.push(
                tr(
                    "Текущая раскладка не определена.",
                    "Current layout unknown.",
                )
                .into(),
            ),
        }
        let ordered = sources
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(tr_format!(
            "Порядок ({}): {ordered}.",
            "Layout order ({}): {ordered}.",
            sources.len()
        ));

        let without_dict = sources
            .iter()
            .filter(|s| !s.dictionary)
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>();
        if !without_dict.is_empty() {
            lines.push(tr_format!(
                "Нет словаря для: {} (проверьте rules.dictionaries).",
                "Missing dictionaries: {} (check rules.dictionaries).",
                without_dict.join(", ")
            ));
        }

        let mut variant_groups: Vec<(&str, Vec<&str>)> = Vec::new();
        for source in sources {
            if let Some((_, group)) = variant_groups
                .iter_mut()
                .find(|(lang, _)| *lang == source.language)
            {
                group.push(&source.id);
            } else {
                variant_groups.push((&source.language, vec![&source.id]));
            }
        }
        let conflicts = variant_groups
            .into_iter()
            .filter(|(_, group)| group.len() > 1)
            .map(|(lang, group)| format!("{lang} ({})", group.join(", ")))
            .collect::<Vec<_>>();
        if !conflicts.is_empty() {
            lines.push(tr_format!(
                "Несколько вариантов одного языка: {}. Если буквы или знаки различаются, автоисправление пропускает слово. Укажите точный вариант (=id) в layouts.pairs.",
                "Layout variants: {}. Auto-correction skips words when letters or punctuation differ. Choose an exact variant (=id) in layouts.pairs.",
                conflicts.join(", ")
            ));
        }
    }

    if cfg.layouts.manual.is_empty() {
        lines.push(
            tr(
                "Ручное исправление: все раскладки.",
                "Manual correction: all layouts.",
            )
            .into(),
        );
    } else {
        let active_manual = sources
            .iter()
            .filter(|s| cfg.layouts.manual.iter().any(|id| id == &s.id))
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>();
        let shown = if active_manual.is_empty() {
            tr("нет доступных", "none available").to_owned()
        } else {
            active_manual.join(", ")
        };
        if active_manual.len() < 2 {
            lines.push(tr_format!(
                "Ручное исправление: {shown} (нужно минимум две доступные раскладки).",
                "Manual correction: {shown} (requires at least two available layouts)."
            ));
        } else {
            lines.push(tr_format!(
                "Ручное исправление: {shown}.",
                "Manual correction: {shown}."
            ));
        }
        let mut missing_manual = Vec::new();
        for id in &cfg.layouts.manual {
            if !sources.iter().any(|s| &s.id == id) {
                push_unique(&mut missing_manual, id);
            }
        }
        if !missing_manual.is_empty() {
            lines.push(tr_format!(
                "Отсутствуют в layouts.manual: {}.",
                "Unavailable layouts in layouts.manual: {}.",
                missing_manual.join(", ")
            ));
        }
    }

    if cfg.layouts.pairs.is_empty() {
        lines.push(tr("Автоисправление: все пары.", "Auto-correction: all pairs.").into());
    } else {
        let mut effective_pairs = Vec::new();
        for (i, from) in sources.iter().enumerate() {
            for to in &sources[i + 1..] {
                if cfg
                    .layouts
                    .allows_pair((&from.code, &from.id), (&to.code, &to.id))
                {
                    effective_pairs.push(format!("{} ↔ {}", from.id, to.id));
                }
            }
        }
        if effective_pairs.is_empty() {
            lines.push(
                tr(
                    "Автоисправление (пары): нет доступных пар.",
                    "Auto-correction pairs: none available.",
                )
                .into(),
            );
        } else {
            lines.push(tr_format!(
                "Автоисправление (пары): {}.",
                "Auto-correction pairs: {}.",
                effective_pairs.join(", ")
            ));
        }
        let mut missing_pairs = Vec::new();
        for [a, b] in &cfg.layouts.pairs {
            for selector in [a, b] {
                if !sources.iter().any(|s| {
                    kbd53_config::LayoutsConfig::matches_selector((&s.code, &s.id), selector)
                }) {
                    push_unique(&mut missing_pairs, selector);
                }
            }
        }
        if !missing_pairs.is_empty() {
            lines.push(tr_format!(
                "Отсутствуют в layouts.pairs: {}.",
                "Unavailable layouts in layouts.pairs: {}.",
                missing_pairs.join(", ")
            ));
        }
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use kbd53_config::schema::Rule;
    use kbd53_core::LayoutMap;

    fn layout(id: u32, code: &str, language: &str, display_name: &str) -> Layout {
        Layout {
            id: LayoutId(id),
            code: code.to_owned(),
            language: language.to_owned(),
            display_name: display_name.to_owned(),
            map: LayoutMap::new(),
        }
    }

    #[test]
    fn declared_dictionaries_control_coverage_even_when_both_ship_with_the_app() {
        let layouts = [layout(0, "us", "en", "us"), layout(1, "ru", "ru", "ru+mac")];
        let mut cfg = Config::default();
        cfg.rules.dictionaries = vec!["en".into()];
        let status = describe(&layouts, Some(LayoutId(0)), &cfg);
        assert_eq!(status.len(), 2);
        assert!(status[0].dictionary);
        assert!(!status[1].dictionary);
    }

    #[test]
    fn a_base_name_pair_may_connect_two_distinct_variants_but_never_itself() {
        let layouts = [layout(0, "ru", "ru", "ru"), layout(1, "ru", "ru", "ru+mac")];
        let mut cfg = Config::default();
        cfg.layouts.pairs = vec![["ru".into(), "ru".into()]];
        let status = describe_with(&layouts, None, |_| true);
        assert!(summary(&status, &cfg).ends_with("Автоисправление (пары): ru ↔ ru+mac."));
    }

    #[test]
    fn describe_caches_dictionary_checks_per_language() {
        let layouts = [
            layout(0, "us", "en", "us"),
            layout(1, "ru", "ru", "ru"),
            layout(2, "ru", "ru", "ru+mac"),
        ];
        let mut checked = Vec::new();
        let sources = describe_with(&layouts, Some(LayoutId(2)), |lang| {
            checked.push(lang);
            lang == "ru"
        });
        assert_eq!(checked, ["en", "ru"]);
        assert_eq!(
            sources,
            [
                Source {
                    id: "us".into(),
                    code: "us".into(),
                    language: "en".into(),
                    dictionary: false,
                    current: false,
                },
                Source {
                    id: "ru".into(),
                    code: "ru".into(),
                    language: "ru".into(),
                    dictionary: true,
                    current: false,
                },
                Source {
                    id: "ru+mac".into(),
                    code: "ru".into(),
                    language: "ru".into(),
                    dictionary: true,
                    current: true,
                },
            ]
        );
    }

    #[test]
    fn summary_is_compact_for_two_clean_layouts() {
        let sources = [
            Source {
                id: "us".into(),
                code: "us".into(),
                language: "en".into(),
                dictionary: true,
                current: true,
            },
            Source {
                id: "ru".into(),
                code: "ru".into(),
                language: "ru".into(),
                dictionary: true,
                current: false,
            },
        ];
        assert_eq!(
            summary(&sources, &Config::default()),
            "Текущая раскладка: us.\n\
             Порядок (2): us, ru.\n\
             Ручное исправление: все раскладки.\n\
             Автоисправление: все пары."
        );
    }

    #[test]
    fn summary_reports_variants_missing_dicts_manual_subset_and_pairs() {
        let sources = [
            Source {
                id: "us".into(),
                code: "us".into(),
                language: "en".into(),
                dictionary: true,
                current: true,
            },
            Source {
                id: "de".into(),
                code: "de".into(),
                language: "de".into(),
                dictionary: false,
                current: false,
            },
            Source {
                id: "ru".into(),
                code: "ru".into(),
                language: "ru".into(),
                dictionary: true,
                current: false,
            },
            Source {
                id: "ru+mac".into(),
                code: "ru".into(),
                language: "ru".into(),
                dictionary: true,
                current: false,
            },
        ];
        let mut cfg = Config::default();
        cfg.layouts.manual = vec!["ru+mac".into(), "us".into(), "fr".into()];
        cfg.layouts.pairs = vec![["us".into(), "=ru+mac".into()], ["us".into(), "fr".into()]];
        cfg.rules.entries.push(Rule::keep("supersecretword".into()));

        let text = summary(&sources, &cfg);
        assert!(text.contains("Порядок (4): us, de, ru, ru+mac."));
        assert!(text.contains("Нет словаря для: de"));
        assert!(text.contains("Несколько вариантов одного языка: ru (ru, ru+mac)"));
        assert!(text.contains("Ручное исправление: us, ru+mac."));
        assert!(text.contains("Отсутствуют в layouts.manual: fr."));
        assert!(text.contains("Автоисправление (пары): us ↔ ru+mac."));
        assert!(text.contains("Отсутствуют в layouts.pairs: fr."));
        assert!(!text.contains("supersecretword"));
    }

    #[test]
    fn summary_shows_base_name_expansion_and_missing_effective_sets() {
        let sources = [
            Source {
                id: "us".into(),
                code: "us".into(),
                language: "en".into(),
                dictionary: true,
                current: false,
            },
            Source {
                id: "ru".into(),
                code: "ru".into(),
                language: "ru".into(),
                dictionary: true,
                current: false,
            },
            Source {
                id: "ru+mac".into(),
                code: "ru".into(),
                language: "ru".into(),
                dictionary: true,
                current: false,
            },
        ];
        let mut cfg = Config::default();
        cfg.layouts.pairs = vec![["us".into(), "ru".into()]];
        let expanded = summary(&sources, &cfg);
        assert!(expanded.contains("Текущая раскладка не определена."));
        assert!(expanded.contains("Автоисправление (пары): us ↔ ru, us ↔ ru+mac."));

        cfg.layouts.manual = vec!["us".into(), "fr".into()];
        cfg.layouts.pairs = vec![["us".into(), "=de".into()]];
        let broken = summary(&sources, &cfg);
        assert!(broken.contains("нужно минимум две доступные раскладки"));
        assert!(broken.contains("Автоисправление (пары): нет доступных пар."));
        assert!(broken.contains("Отсутствуют в layouts.pairs: =de."));
        assert!(summary(&[], &cfg).contains("Пригодные раскладки не найдены."));
    }
}
