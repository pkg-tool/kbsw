//! Preview one word using only the settings worker's layout and dictionary snapshot.

use std::time::Instant;

use kbd53_config::{Config, Rule};
use kbd53_core::buffer::Terminator;
use kbd53_core::detector::{RuleAction, TargetError};
use kbd53_core::rules::{cycle_word_text, cycle_word_units, previous_word_plan, Dictionaries};
use kbd53_core::{
    Decision, Detector, EventKind, KeyEvent, Layout, LayoutId, ModState, ReplacementUnit, Word,
};
use kbd53_i18n::{tr, tr_format};

use crate::pipeline::{auto_layouts, build_buffer};

/// Return text for the settings window only. It may contain user input.
#[must_use]
pub fn describe(
    cfg: &Config,
    layouts: &[Layout],
    dicts: &Dictionaries,
    source: LayoutId,
    sample: &str,
) -> String {
    let one_word = tr(
        "Введите одно слово до 64 символов.",
        "Enter one word of up to 64 characters.",
    );
    let sample = sample.strip_suffix(' ').unwrap_or(sample);
    if sample.chars().take(65).count() > 64
        || sample.chars().any(|c| c.is_whitespace() || c.is_control())
        || !sample.chars().any(char::is_alphanumeric)
    {
        return one_word.into();
    }
    let Some(from) = layouts.iter().find(|l| l.id == source) else {
        return tr(
            "Выберите доступную исходную раскладку.",
            "Choose an available source layout.",
        )
        .into();
    };
    let encode = |ch| {
        from.map
            .encode(ch)
            .map(|(code, shift)| ReplacementUnit::new(code, shift, ch))
    };
    let Some(keys) = sample.chars().map(encode).collect::<Option<Vec<_>>>() else {
        return tr_format!(
            "Это слово нельзя набрать в раскладке {}.",
            "You can’t type this word with the {} layout.",
            from.display_name
        );
    };
    let automatic = match completed(cfg, layouts, from, &keys) {
        Some((_, word)) if word.terminator == Terminator::MaxLength => {
            tr("слово длиннее лимита", "word too long").into()
        }
        Some((end, _)) if keys[end..].iter().any(|k| k.original.is_alphanumeric()) => {
            return one_word.into()
        }
        Some(completed) => automatic(cfg, layouts, dicts, from, &keys, completed),
        None => tr("без изменений", "unchanged").into(),
    };
    let manual = manual(cfg, layouts, dicts, source, &keys)
        .unwrap_or_else(|| tr("нет подходящей пары", "no compatible pair").into());
    tr_format!(
        "Вручную — {manual}\nАвтоматически — {automatic}",
        "Manual — {manual}\nAutomatic — {automatic}"
    )
}

fn can_type(target: &Layout, text: &str) -> bool {
    text.chars().all(|ch| target.map.encode(ch).is_some())
}

// When the spellings agree, write_change skips validation and retyping.
fn unchanged(keys: &[ReplacementUnit], remove: usize, text: &str) -> bool {
    keys[keys.len() - remove..]
        .iter()
        .map(|k| k.original)
        .eq(text.chars())
}

fn render(keys: &[ReplacementUnit], remove: usize, target: &Layout, text: &str) -> String {
    let prefix: String = keys[..keys.len() - remove]
        .iter()
        .map(|k| k.original)
        .collect();
    format!("{prefix}{text} ({})", target.display_name)
}

fn manual(
    cfg: &Config,
    layouts: &[Layout],
    dicts: &Dictionaries,
    source: LayoutId,
    keys: &[ReplacementUnit],
) -> Option<String> {
    let ids = &cfg.layouts.manual;
    let enabled = layouts
        .iter()
        .filter(|l| ids.is_empty() || ids.contains(&l.display_name));
    if cfg.general.cycle_word {
        let index = enabled.clone().position(|l| l.id == source)?;
        let run = cycle_word_units(keys, source, enabled.clone(), dicts)?;
        for target in enabled.clone().skip(index + 1).chain(enabled.take(index)) {
            let text = cycle_word_text(run, source, target, dicts);
            if can_type(target, &text) {
                return Some(render(keys, run.len(), target, &text));
            }
        }
        return None;
    }
    let plan = previous_word_plan(keys, source, enabled, dicts)?;
    let target = layouts.iter().find(|l| l.id == plan.target)?;
    (unchanged(keys, plan.backspaces, &plan.text) || can_type(target, &plan.text))
        .then(|| render(keys, plan.backspaces, target, &plan.text))
}

// Use the daemon's key roles, including punctuation keys that may be letters
// in another allowed layout. Only a mapped space can complete a bare word.
fn completed(
    cfg: &Config,
    layouts: &[Layout],
    from: &Layout,
    keys: &[ReplacementUnit],
) -> Option<(usize, Word)> {
    let mut buffer = build_buffer(cfg, layouts, from.id);
    let now = Instant::now();
    let space = from
        .map
        .encode(' ')
        .map(|(code, shift)| ReplacementUnit::new(code, shift, ' '));
    for (i, key) in keys.iter().chain(&space).enumerate() {
        let event = KeyEvent {
            raw_code: key.raw_code,
            layout: from.id,
            kind: EventKind::Press,
            modifiers: if key.shift {
                ModState::SHIFT
            } else {
                ModState::empty()
            },
            text: Some(key.original),
            timestamp: now,
        };
        if let Some(word) = buffer.push(&event) {
            return Some((i, word));
        }
    }
    None
}

fn automatic(
    cfg: &Config,
    layouts: &[Layout],
    dicts: &Dictionaries,
    from: &Layout,
    keys: &[ReplacementUnit],
    (end, word): (usize, Word),
) -> String {
    let rules = super::word_rules(&cfg.rules, layouts);
    let candidates = || auto_layouts(cfg, layouts, from).filter(|l| l.id != from.id);
    let rule = rules
        .resolve_at_boundary(&word.text)
        .map(|action| match action {
            RuleAction::Keep => tr("оставить как есть", "keep as typed"),
            RuleAction::Unavailable(TargetError::Missing) => {
                tr("целевая раскладка недоступна", "target layout unavailable")
            }
            RuleAction::Unavailable(TargetError::Ambiguous) => tr(
                "у нескольких раскладок одинаковый идентификатор",
                "multiple layouts share this ID",
            ),
            RuleAction::Use(id) if id == from.id => {
                tr("раскладка уже выбрана", "layout already active")
            }
            RuleAction::Use(id) => candidates()
                .find(|l| l.id == id)
                .map_or(tr("пара запрещена", "pair excluded"), |l| {
                    l.display_name.as_str()
                }),
        });
    let outcome = |text: &str| match rule {
        Some(label) => tr_format!("{text}\nПравило — {label}", "{text}\nRule — {label}"),
        None => text.to_owned(),
    };
    if !cfg.general.auto {
        return outcome(tr("выключено", "off"));
    }
    if rule.is_none() && candidates().next().is_none() {
        return tr("нет разрешённой пары", "no allowed pair").into();
    }
    if rule.is_none() && !candidates().any(|l| dicts.has_layout(l.id)) {
        return tr(
            "нет словаря для замены",
            "no dictionary for the target layouts",
        )
        .into();
    }
    let detector = Detector::new(dicts.clone(), cfg.detection.min_word_len).with_rules(rules);
    let Decision::Switch {
        to,
        mut retype,
        backspaces,
        ..
    } = detector.decide_in(&word, candidates())
    else {
        return outcome(tr("без изменений", "unchanged"));
    };
    let Some(target) = candidates().find(|l| l.id == to) else {
        return outcome(tr(
            "целевая раскладка недоступна",
            "target layout unavailable",
        ));
    };
    if !cfg.detection.allow_retype {
        return outcome(&tr_format!(
            "только смена раскладки на {}",
            "switch to {} without editing",
            target.display_name
        ));
    }
    let Some(separator) = word.separator_in(target) else {
        return outcome(tr("без изменений", "unchanged"));
    };
    let changed = !unchanged(&keys[..end], backspaces, &retype)
        || separator != keys.get(end).map_or(' ', |k| k.original);
    if end < keys.len() || separator != ' ' {
        retype.push(separator);
    }
    if changed && !can_type(target, &retype) {
        return outcome(tr(
            "в целевой раскладке нет нужных символов",
            "target layout lacks required characters",
        ));
    }
    // The automatic edit ends at its first separator. Subsequent punctuation
    // belongs to the sample, but is not part of the text sent to the injector.
    if end < keys.len() {
        retype.extend(keys[end + 1..].iter().map(|k| k.original));
    }
    let mut text = render(&keys[..end], backspaces, target, &retype);
    if cfg.detection.return_layout_after_retype && changed {
        text.push_str(&tr_format!(
            ", возврат к {}",
            ", then return to {}",
            from.display_name
        ));
    }
    outcome(&text)
}

fn rules_overlap(draft: &Rule, existing: &Rule) -> bool {
    if !existing.enabled || draft.target.is_some() == existing.target.is_some() {
        return false;
    }
    let a = draft.pattern.to_lowercase();
    let b = existing.pattern.to_lowercase();
    (draft.prefix && b.starts_with(&a)) || (existing.prefix && a.starts_with(&b))
}

/// Explain conflicts in the saved list without echoing user patterns.
#[must_use]
pub fn warning(cfg: &Config, layouts: &[Layout], rule: &Rule) -> Option<String> {
    draft_warning(cfg, layouts, rule, None)
}

/// Exclude the old version of the row that this draft would replace.
#[must_use]
pub fn draft_warning(
    cfg: &Config,
    layouts: &[Layout],
    rule: &Rule,
    editing: Option<usize>,
) -> Option<String> {
    if !rule.enabled || rule.pattern.is_empty() {
        return None;
    }
    let conflict = cfg
        .rules
        .entries
        .iter()
        .enumerate()
        .find(|(i, other)| Some(*i) != editing && rules_overlap(rule, other));
    let Some(id) = rule.target.as_ref() else {
        if conflict.is_some() {
            return Some(if rule.prefix {
                tr(
                    "Защита по началу слова перекроет правило исправления раскладки.",
                    "This protected prefix overrides a layout rule.",
                )
                .into()
            } else {
                tr(
                    "Исключение перекроет правило исправления по началу слова.",
                    "This exception overrides a prefix rule.",
                )
                .into()
            });
        }
        return None;
    };
    if let Some((_, keep)) = conflict {
        return Some(if keep.prefix {
            tr(
                "Защита по началу слова имеет приоритет.",
                "A protected prefix takes priority.",
            )
            .into()
        } else {
            tr(
                "Точное исключение имеет приоритет.",
                "An exact exception takes priority.",
            )
            .into()
        });
    }
    let target = match super::target_layout(layouts, id) {
        Ok(target) => target,
        Err(TargetError::Ambiguous) => {
            return Some(
                tr(
                    "У нескольких раскладок одинаковый идентификатор.",
                    "Multiple layouts share this ID.",
                )
                .into(),
            );
        }
        Err(TargetError::Missing) => {
            return Some(
                tr(
                    "Целевая раскладка недоступна.",
                    "Target layout unavailable.",
                )
                .into(),
            )
        }
    };
    if !auto_layouts(cfg, layouts, target).any(|l| l.id != target.id) {
        return Some(
            tr(
                "Для этой раскладки нет разрешённой автоматической пары.",
                "No auto-correction pair allows this layout.",
            )
            .into(),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layouts() -> [Layout; 3] {
        [(0, "us"), (1, "de"), (2, "ru")].map(|(id, name)| {
            let mut map = kbd53_core::LayoutMap::new();
            let letters = if id == 2 { "привет" } else { "ghbdtn" };
            for (i, ch) in letters.chars().enumerate() {
                map.insert(i as u32, ch, ch.to_uppercase().next().unwrap());
            }
            map.insert(8, '7', if id == 2 { '.' } else { '&' });
            map.insert(57, ' ', ' ');
            Layout {
                id: LayoutId(id),
                code: name.into(),
                language: name.into(),
                display_name: name.into(),
                map,
            }
        })
    }

    fn use_ru() -> Rule {
        Rule {
            target: Some("ru".into()),
            ..Rule::keep("ghbdtn".into())
        }
    }

    #[test]
    fn manual_cycle_and_auto_use_independent_layout_lists() {
        let layouts = layouts();
        let mut dicts = Dictionaries::new();
        dicts.insert(layouts[2].id, ["привет".into()].into());
        let preview = |cfg: &Config| describe(cfg, &layouts, &dicts, layouts[0].id, "ghbdtn");
        let mut cfg = Config::default();
        assert_eq!(
            preview(&cfg),
            "Вручную — привет (ru)\nАвтоматически — привет (ru)"
        );
        cfg.general.cycle_word = true;
        assert!(preview(&cfg).starts_with("Вручную — ghbdtn (de)"));
        cfg.layouts.manual = vec!["ru".into(), "us".into()];
        cfg.layouts.pairs = vec![["us".into(), "de".into()]];
        assert!(preview(&cfg).starts_with("Вручную — привет (ru)"));
        assert!(warning(&cfg, &layouts, &use_ru()).is_some());
        cfg.rules.entries.push(use_ru());
        assert!(preview(&cfg).contains("пара запрещена"));
        cfg.general.auto = false;
        assert!(preview(&cfg).contains("Автоматически — выключено"));
    }

    #[test]
    fn target_rule_needs_no_dictionary_and_keep_overrides_it() {
        let layouts = layouts();
        let preview = |cfg: &Config| {
            describe(
                cfg,
                &layouts,
                &Dictionaries::new(),
                layouts[0].id,
                "Ghbdtn&",
            )
        };
        let mut cfg = Config::default();
        assert!(preview(&cfg).contains("нет словаря"));
        cfg.rules.entries.push(use_ru());
        assert!(preview(&cfg).ends_with("Автоматически — Привет. (ru)\nПравило — ru"));
        cfg.detection.allow_retype = false;
        assert!(preview(&cfg).contains("только смена раскладки на ru"));
        cfg.rules.entries.push(Rule {
            prefix: true,
            ..Rule::keep("GHB".into())
        });
        assert!(preview(&cfg).ends_with("Правило — оставить как есть"));
        assert!(warning(&cfg, &layouts, &use_ru())
            .unwrap()
            .contains("Защита"));
        assert!(warning(&Config::default(), &layouts[..2], &use_ru()).is_some());
    }

    #[test]
    fn sample_is_bounded_and_invalid_input_is_not_echoed() {
        let word = "п".repeat(64);
        let mut cfg = Config::default();
        cfg.rules.entries.push(Rule {
            target: Some("us".into()),
            ..Rule::keep(word.clone())
        });
        let result = describe(&cfg, &layouts(), &Dictionaries::new(), LayoutId(2), &word);
        assert!(result.contains(&format!("Автоматически — {} (us)", "g".repeat(64))));
        for sample in ["", "one two", "one\t", "??", "ghb&dtn", &"g".repeat(65)] {
            let result = describe(
                &Config::default(),
                &layouts(),
                &Dictionaries::new(),
                LayoutId(0),
                sample,
            );
            assert_eq!(result, "Введите одно слово до 64 символов.");
        }
    }

    #[test]
    fn a_missing_space_never_turns_an_incomplete_or_oversized_run_into_a_match() {
        let mut layouts = layouts();
        layouts[0].map.insert_levels(57, None, None);
        let mut cfg = Config::default();
        cfg.detection.max_word_len = 6;
        cfg.rules.entries.push(use_ru());
        let preview = |word| describe(&cfg, &layouts, &Dictionaries::new(), layouts[0].id, word);
        assert!(preview("ghbdtn").ends_with("Автоматически — без изменений"));
        assert!(preview("ghbdtng").ends_with("Автоматически — слово длиннее лимита"));
        assert!(preview("ghbdtn&").ends_with("Автоматически — привет. (ru)\nПравило — ru"));
    }

    #[test]
    fn preview_checks_replayed_punctuation_and_skips_an_incompatible_cycle_target() {
        let mut layouts = layouts();
        layouts[0].map.insert(9, '!', '!');
        let mut cfg = Config::default();
        cfg.rules.entries.push(use_ru());
        cfg.layouts.manual = vec!["us".into(), "ru".into()];
        let preview = |cfg: &Config, layouts: &[Layout], word| {
            describe(cfg, layouts, &Dictionaries::new(), LayoutId(0), word)
        };
        let result = preview(&cfg, &layouts, "ghbdtn!");
        assert!(result.starts_with("Вручную — нет подходящей пары"));
        assert!(result.contains("в целевой раскладке нет нужных символов"));
        assert!(preview(&cfg, &layouts, "ghbdtn&!").contains("Автоматически — привет.! (ru)"));

        cfg.layouts.manual.clear();
        cfg.general.cycle_word = true;
        layouts[2].map.insert(10, '!', '!');
        assert!(preview(&cfg, &layouts, "ghbdtn!").starts_with("Вручную — привет! (ru)"));
    }

    #[test]
    fn identical_spelling_only_switches_layout_without_retyping_or_returning() {
        let mut layouts = layouts();
        layouts[0].map.insert(9, '!', '!');
        let mut cfg = Config::default();
        cfg.detection.return_layout_after_retype = true;
        cfg.rules.entries.push(Rule {
            target: Some("de".into()),
            ..use_ru()
        });
        // The target cannot type '!', but no keystrokes need to be sent.
        let result = describe(&cfg, &layouts, &Dictionaries::new(), LayoutId(0), "ghbdtn!");
        assert_eq!(
            result,
            "Вручную — ghbdtn! (de)\nАвтоматически — ghbdtn! (de)\nПравило — de"
        );

        // A changed separator alone still requires retyping the whole edit.
        layouts[1].map.insert(8, '7', '.');
        let result = describe(&cfg, &layouts, &Dictionaries::new(), LayoutId(0), "ghbdtn&");
        assert!(result.contains("Автоматически — ghbdtn. (de), возврат к us"));

        // A space produced by the user's final punctuation key is visible.
        // Only the implicit space added by the preview can be omitted.
        layouts[1].map.insert(8, '7', ' ');
        let result = describe(&cfg, &layouts, &Dictionaries::new(), LayoutId(0), "ghbdtn&");
        assert!(
            result.contains("Автоматически — ghbdtn  (de), возврат к us"),
            "{result}"
        );
    }

    #[test]
    fn active_target_and_length_limits_keep_the_original() {
        let layouts = layouts();
        let preview = |cfg: &Config| {
            describe(
                cfg,
                &layouts,
                &Dictionaries::new(),
                layouts[0].id,
                "ghbdtn ",
            )
        };
        let mut cfg = Config::default();
        cfg.rules.entries.push(use_ru());
        cfg.detection.return_layout_after_retype = true;
        assert!(preview(&cfg).contains("возврат к us"));
        cfg.detection.min_word_len = 7;
        // An exact user choice can opt a short spelling in. Prefixes cannot.
        assert!(preview(&cfg).contains("возврат к us"));
        cfg.rules.entries[0].prefix = true;
        assert!(preview(&cfg).contains("без изменений"));
        cfg.rules.entries[0].prefix = false;
        cfg.detection.min_word_len = 3;
        cfg.detection.max_word_len = 5;
        assert!(preview(&cfg).contains("длиннее лимита"));
        cfg.detection.max_word_len = 64;
        cfg.rules.entries[0].target = Some("us".into());
        assert!(preview(&cfg).ends_with("раскладка уже выбрана"));
    }

    #[test]
    fn unavailable_and_duplicate_targets_are_distinguished_from_keep_rules() {
        let mut layouts = layouts();
        let preview = |cfg: &Config, items: &[Layout]| {
            describe(cfg, items, &Dictionaries::new(), items[0].id, "ghbdtn")
        };

        let mut cfg = Config::default();
        cfg.rules.entries.push(Rule {
            target: Some("fr".into()),
            ..Rule::keep("ghbdtn".into())
        });
        assert_eq!(
            preview(&cfg, &layouts),
            "Вручную — ghbdtn (de)\nАвтоматически — без изменений\nПравило — целевая раскладка недоступна"
        );
        // An explicit Keep rule still takes priority over an unavailable target.
        cfg.rules.entries.push(Rule {
            prefix: true,
            ..Rule::keep("ghb".into())
        });
        assert!(preview(&cfg, &layouts).ends_with("Правило — оставить как есть"));

        cfg.rules.entries.pop();
        cfg.rules.entries[0].target = Some("ru".into());
        layouts[1].display_name = "ru".into();
        assert!(preview(&cfg, &layouts)
            .ends_with("Правило — у нескольких раскладок одинаковый идентификатор"));
        assert!(warning(&cfg, &layouts, &cfg.rules.entries[0])
            .unwrap()
            .contains("одинаковый идентификатор"));
    }

    #[test]
    fn warnings_cover_both_directions_and_overlapping_prefixes() {
        let layouts = layouts();
        let keep_prefix = Rule {
            prefix: true,
            ..Rule::keep("ghb".into())
        };
        let short_use_prefix = Rule {
            prefix: true,
            target: Some("ru".into()),
            ..Rule::keep("gh".into())
        };
        let exact_keep = Rule::keep("ghbdtn".into());
        let exact_use = use_ru();

        let mut cfg = Config::default();
        cfg.rules.entries.push(exact_use.clone());
        assert!(warning(&cfg, &layouts, &keep_prefix)
            .unwrap()
            .contains("перекроет"));

        cfg.rules.entries = vec![short_use_prefix.clone()];
        assert!(warning(&cfg, &layouts, &keep_prefix)
            .unwrap()
            .contains("перекроет"));
        assert!(warning(&cfg, &layouts, &exact_keep)
            .unwrap()
            .contains("перекроет"));

        cfg.rules.entries = vec![keep_prefix.clone()];
        assert!(warning(&cfg, &layouts, &short_use_prefix)
            .unwrap()
            .contains("Защита"));

        cfg.rules.entries = vec![exact_keep];
        assert!(warning(&cfg, &layouts, &short_use_prefix)
            .unwrap()
            .contains("Точное исключение"));

        // An empty draft prefix must never warn against unrelated rules.
        let empty_prefix = Rule {
            prefix: true,
            target: Some("ru".into()),
            ..Rule::keep(String::new())
        };
        cfg.rules.entries = vec![keep_prefix];
        assert!(warning(&cfg, &layouts, &empty_prefix).is_none());
    }

    #[test]
    fn editing_excludes_only_the_replaced_rule_and_warnings_never_quote_patterns() {
        let layouts = layouts();
        let mut cfg = Config::default();
        let keep = Rule {
            prefix: true,
            ..Rule::keep("Secret".into())
        };
        let draft = Rule {
            pattern: "SECRETword".into(),
            ..use_ru()
        };
        cfg.rules.entries = vec![keep.clone(), Rule::keep("Other".into())];
        assert!(draft_warning(&cfg, &layouts, &draft, Some(0)).is_none());
        let message = draft_warning(&cfg, &layouts, &draft, Some(1)).unwrap();
        assert!(message.contains("Защита"));
        assert!(!message.to_lowercase().contains("secret"));
        let disabled = Rule {
            enabled: false,
            ..draft.clone()
        };
        assert!(warning(&cfg, &layouts, &disabled).is_none());
        cfg.rules.entries[0].enabled = false;
        assert!(warning(&cfg, &layouts, &draft).is_none());

        cfg.rules.entries = vec![draft.clone()];
        assert!(draft_warning(&cfg, &layouts, &keep, Some(0)).is_none());
        assert!(warning(&cfg, &layouts, &keep).is_some());
        cfg.rules.entries[0].enabled = false;
        assert!(warning(&cfg, &layouts, &keep).is_none());
    }

    #[test]
    fn compatible_or_unrelated_rules_do_not_conflict() {
        let layouts = layouts();
        let mut cfg = Config::default();
        let correct = Rule {
            prefix: true,
            pattern: "gh".into(),
            ..use_ru()
        };
        let protect = Rule {
            prefix: true,
            ..Rule::keep("ab".into())
        };
        cfg.rules.entries = vec![use_ru(), Rule::keep("abc".into())];
        assert!(warning(&cfg, &layouts, &correct).is_none());
        assert!(warning(&cfg, &layouts, &protect).is_none());
        cfg.rules.entries = vec![correct, protect];
        for rule in [Rule::keep("g".into()), use_ru(), Rule::keep("xyz".into())] {
            assert!(warning(&cfg, &layouts, &rule).is_none());
        }
    }
}
