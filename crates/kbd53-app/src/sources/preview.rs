//! Preview one word using an existing layout and dictionary snapshot.

use std::time::Instant;

use kbd53_config::{Config, Rule};
use kbd53_core::buffer::Terminator;
use kbd53_core::detector::{RuleAction, TargetError};
use kbd53_core::rules::{cycle_word_text, cycle_word_units, previous_word_plan, Dictionaries};
use kbd53_core::{
    Decision, Detector, EventKind, KeyEvent, Layout, LayoutId, ModState, ReplacementUnit, Word,
};
use kbd53_i18n::text;

use crate::correction::{
    auto_layouts, build_buffer, cycle_layouts, encode, is_literal, manual_layouts,
};

// Stable STATUS token, target language, input, result. Only the token crosses IPC.
const EXAMPLES: &[(&str, &str, &str, &str)] = &[
    ("ru", "ru", "ghbdtn", "привет"),
    ("en", "en", "руддщ", "hello"),
    ("de", "de", "рфддщ", "hallo"),
    ("de_y", "de", "yeit", "zeit"),
    ("en_z", "en", "kezboard", "keyboard"),
];

/// Resolve a built-in input test. Never display arbitrary text from STATUS.
#[must_use]
pub fn example(id: &str) -> Option<(&'static str, &'static str)> {
    EXAMPLES
        .iter()
        .find_map(|&(token, _, input, result)| (id == token).then_some((input, result)))
}

/// Pick a fixed example for the editor's two-mode preview. Prefer a working
/// automatic correction, then a manual one. An explicit source stays pinned.
#[must_use]
pub fn suggested_example(
    cfg: &Config,
    layouts: &[Layout],
    dicts: &Dictionaries,
    preferred: LayoutId,
    try_other_sources: bool,
) -> Option<(LayoutId, &'static str)> {
    let detector = Detector::new(dicts.clone(), cfg.detection.min_word_len)
        .with_rules(super::word_rules(&cfg.rules, layouts));
    let sources = layouts.iter().filter(|l| l.id == preferred).chain(
        layouts
            .iter()
            .filter(|l| try_other_sources && l.id != preferred),
    );
    [true, false]
        .into_iter()
        .filter(|&auto| !auto || cfg.general.auto)
        .find_map(|auto| {
            sources.clone().find_map(|from| {
                let id = example_id(cfg, layouts, from, &detector, auto);
                example(id).map(|(input, _)| (from.id, input))
            })
        })
}

/// Simulate a fresh field, using only fixed samples and the daemon's live policy.
pub(crate) fn example_id(
    cfg: &Config,
    layouts: &[Layout],
    from: &Layout,
    detector: &Detector,
    automatic: bool,
) -> &'static str {
    if automatic && !cfg.detection.allow_retype {
        return "none";
    }
    EXAMPLES
        .iter()
        .find_map(|&(id, lang, input, result)| {
            let keys = encode(from, input)?;
            let (remove, target, text) = if automatic {
                // The examples contain only letters. The detector rejects
                // truncated words. Check the actual replay and target below.
                let (_, word) = completed(cfg, layouts, from, &keys)?;
                let Decision::Switch {
                    to,
                    retype,
                    backspaces,
                    ..
                } = detector.decide_in(&word, auto_layouts(cfg, layouts, from))
                else {
                    return None;
                };
                let target = layouts.iter().find(|l| l.id == to)?;
                if word.separator_in(target) != Some(' ')
                    || !can_type(target, &retype)
                    || target.map.encode(' ').is_none()
                {
                    return None;
                }
                (backspaces, target, retype)
            } else {
                manual(cfg, layouts, detector.dictionaries(), from.id, &keys)?
            };
            (remove == keys.len() && target.language == lang && text == result).then_some(id)
        })
        .unwrap_or("none")
}

/// Return text for the settings window only. It may contain user input.
#[must_use]
pub fn describe(
    cfg: &Config,
    layouts: &[Layout],
    dicts: &Dictionaries,
    source: LayoutId,
    sample: &str,
) -> String {
    let one_word = text::preview_limit();
    let sample = sample.strip_suffix(' ').unwrap_or(sample);
    if sample.chars().take(65).count() > 64
        || sample.chars().any(|c| c.is_whitespace() || c.is_control())
        || !sample.chars().any(char::is_alphanumeric)
    {
        return one_word.into();
    }
    let Some(from) = layouts.iter().find(|l| l.id == source) else {
        return text::preview_source().into();
    };
    let Some(keys) = encode(from, sample) else {
        return text::preview_unsupported(title(from, layouts));
    };
    let automatic = match completed(cfg, layouts, from, &keys) {
        Some((_, word)) if word.terminator == Terminator::MaxLength => {
            text::preview_too_long().into()
        }
        Some((end, _)) if keys[end..].iter().any(|k| k.original.is_alphanumeric()) => {
            return one_word.into()
        }
        Some(completed) => automatic(cfg, layouts, dicts, from, &keys, completed),
        None => text::preview_unchanged().into(),
    };
    let manual = manual(cfg, layouts, dicts, source, &keys)
        .map(|(remove, target, text)| render(&keys, remove, &title(target, layouts), &text))
        .unwrap_or_else(|| text::preview_mismatch().into());
    text::preview_modes(&automatic, &manual)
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

fn title(layout: &Layout, layouts: &[Layout]) -> String {
    super::layout_title(
        &layout.display_name,
        layouts.iter().map(|l| l.display_name.as_str()),
    )
}

fn render(keys: &[ReplacementUnit], remove: usize, target: &str, text: &str) -> String {
    let prefix: String = keys[..keys.len() - remove]
        .iter()
        .map(|k| k.original)
        .collect();
    format!("{prefix}{text} · {target}")
}

fn manual<'a>(
    cfg: &'a Config,
    layouts: &'a [Layout],
    dicts: &Dictionaries,
    source: LayoutId,
    keys: &[ReplacementUnit],
) -> Option<(usize, &'a Layout, String)> {
    let enabled = manual_layouts(cfg, layouts);
    if cfg.general.cycle_word {
        let run = cycle_word_units(keys, source, enabled.clone(), dicts)?;
        for target in cycle_layouts(enabled, source)? {
            let text = cycle_word_text(run, source, target, dicts);
            if can_type(target, &text) {
                return Some((run.len(), target, text));
            }
        }
        return None;
    }
    let plan = previous_word_plan(keys, source, enabled, dicts)?;
    let target = layouts.iter().find(|l| l.id == plan.target)?;
    (unchanged(keys, plan.backspaces, &plan.text) || can_type(target, &plan.text)).then_some((
        plan.backspaces,
        target,
        plan.text,
    ))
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
            RuleAction::Keep => text::preview_keep().to_owned(),
            RuleAction::Unavailable(TargetError::Missing) => text::preview_target().to_owned(),
            RuleAction::Unavailable(TargetError::Ambiguous) => text::preview_multiple().to_owned(),
            RuleAction::Use(id) if id == from.id => text::preview_active().to_owned(),
            RuleAction::Use(id) => candidates().find(|l| l.id == id).map_or_else(
                || text::preview_excluded().to_owned(),
                |l| title(l, layouts),
            ),
        });
    let outcome = |text: &str| match &rule {
        Some(label) => text::preview_rule(label, text),
        None => text.to_owned(),
    };
    if !cfg.general.auto {
        return outcome(text::preview_off());
    }
    // A one-word preview starts in an empty field. Inline code still
    // takes precedence over dictionary matches.
    if rule.is_none() && is_literal(&[], &word) {
        return text::preview_unchanged().into();
    }
    if rule.is_none() && candidates().next().is_none() {
        return text::preview_no_pair().into();
    }
    if rule.is_none() && !candidates().any(|l| dicts.has_layout(l.id)) {
        return text::preview_no_dictionary().into();
    }
    let detector = Detector::new(dicts.clone(), cfg.detection.min_word_len).with_rules(rules);
    let Decision::Switch {
        to,
        mut retype,
        backspaces,
        ..
    } = detector.decide_in(&word, candidates())
    else {
        return outcome(text::preview_unchanged());
    };
    let Some(target) = candidates().find(|l| l.id == to) else {
        return outcome(text::preview_target());
    };
    if !cfg.detection.allow_retype {
        return outcome(&text::preview_switch(title(target, layouts)));
    }
    let Some(separator) = word.separator_in(target) else {
        return outcome(text::preview_unchanged());
    };
    let changed = !unchanged(&keys[..end], backspaces, &retype)
        || separator != keys.get(end).map_or(' ', |k| k.original);
    if end < keys.len() || separator != ' ' {
        retype.push(separator);
    }
    if changed && !can_type(target, &retype) {
        return outcome(text::preview_characters());
    }
    // The automatic edit ends at its first separator. Subsequent punctuation
    // belongs to the sample, but is not part of the text sent to the injector.
    if end < keys.len() {
        retype.extend(keys[end + 1..].iter().map(|k| k.original));
    }
    let mut text = render(&keys[..end], backspaces, &title(target, layouts), &retype);
    if cfg.detection.return_layout_after_retype && changed {
        text.push_str(&text::preview_return(title(from, layouts)));
    }
    outcome(&text)
}

fn rules_overlap(draft: &Rule, existing: &Rule) -> bool {
    if !existing.enabled
        || (!draft.prefix && !existing.prefix)
        || draft.target.is_some() == existing.target.is_some()
    {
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

/// One warning per saved row, in display order. Exact matches can conflict
/// only with prefixes, so a list of exact rules needs no pairwise scan.
#[must_use]
pub fn rule_warnings(cfg: &Config, layouts: &[Layout]) -> Vec<Option<&'static str>> {
    let entries = &cfg.rules.entries;
    let prefixes: Vec<_> = entries.iter().filter(|r| r.enabled && r.prefix).collect();
    entries
        .iter()
        .map(|rule| {
            if rule.prefix {
                warning_against(cfg, layouts, rule, entries.iter())
            } else {
                warning_against(cfg, layouts, rule, prefixes.iter().copied())
            }
        })
        .collect()
}

/// Exclude the old version of the row that this draft would replace.
#[must_use]
pub fn draft_warning(
    cfg: &Config,
    layouts: &[Layout],
    rule: &Rule,
    editing: Option<usize>,
) -> Option<String> {
    let others = cfg
        .rules
        .entries
        .iter()
        .enumerate()
        .filter_map(|(i, other)| (Some(i) != editing).then_some(other));
    warning_against(cfg, layouts, rule, others).map(str::to_owned)
}

fn warning_against<'a>(
    cfg: &Config,
    layouts: &[Layout],
    rule: &Rule,
    mut others: impl Iterator<Item = &'a Rule>,
) -> Option<&'static str> {
    if !rule.enabled || rule.pattern.is_empty() {
        return None;
    }
    let conflict = others.find(|other| rules_overlap(rule, other));
    let Some(id) = rule.target.as_ref() else {
        if conflict.is_some() {
            return Some(if rule.prefix {
                text::warning_protected_prefix()
            } else {
                text::warning_protected_word()
            });
        }
        return None;
    };
    if let Some(keep) = conflict {
        return Some(if keep.prefix {
            text::warning_prefix_priority()
        } else {
            text::warning_exact_priority()
        });
    }
    let target = match super::target_layout(layouts, id) {
        Ok(target) => target,
        Err(TargetError::Ambiguous) => {
            return Some(text::warning_duplicate_id());
        }
        Err(TargetError::Missing) => return Some(text::warning_missing_target()),
    };
    if !auto_layouts(cfg, layouts, target).any(|l| l.id != target.id) {
        return Some(text::warning_not_automatic());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_tokens_only_resolve_fixed_samples() {
        assert_eq!(example("ru"), Some(("ghbdtn", "привет")));
        assert_eq!(example("en"), Some(("руддщ", "hello")));
        assert_eq!(example("de"), Some(("рфддщ", "hallo")));
        assert_eq!(example("de_y"), Some(("yeit", "zeit")));
        assert_eq!(example("en_z"), Some(("kezboard", "keyboard")));
        for id in ["none", "", "text", "ru en", "example=en"] {
            assert_eq!(example(id), None);
        }
    }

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
    fn suggested_example_uses_manual_targets_when_automatic_is_off() {
        let mut cfg = Config::default();
        let layouts = layouts();
        let dicts = Dictionaries::new();
        cfg.general.auto = false;
        cfg.layouts.manual = vec!["us".into(), "ru".into()];
        cfg.layouts.pairs = vec![["us".into(), "de".into()]];
        let us = layouts[0].id;
        assert_eq!(
            suggested_example(&cfg, &layouts, &dicts, us, false),
            Some((us, "ghbdtn"))
        );
        // An automatic rule must not advertise an excluded manual target.
        cfg.layouts.manual = vec!["us".into(), "de".into()];
        cfg.layouts.pairs.clear();
        cfg.rules.entries.push(use_ru());
        assert_eq!(suggested_example(&cfg, &layouts, &dicts, us, false), None);
        cfg.general.auto = true;
        assert_eq!(
            suggested_example(&cfg, &layouts, &dicts, us, false),
            Some((us, "ghbdtn"))
        );
    }

    #[test]
    fn automatic_example_requires_a_replayable_space_on_both_keyboards() {
        let mut cfg = Config::default();
        cfg.rules.entries.push(use_ru());
        let dicts = Dictionaries::new();
        let check = |layouts: &[Layout]| {
            let detector = Detector::new(dicts.clone(), cfg.detection.min_word_len)
                .with_rules(super::super::word_rules(&cfg.rules, layouts));
            example_id(&cfg, layouts, &layouts[0], &detector, true)
        };
        let mut keyboards = layouts();
        assert_eq!(check(&keyboards), "ru");
        keyboards[0].map.insert_levels(57, None, None);
        assert_eq!(check(&keyboards), "none");
        keyboards[0].map.insert(57, ' ', ' ');
        // An unmapped separator keeps the source glyph in the planner,
        // but the injector still needs a key to send it on the target.
        keyboards[2].map.insert_levels(57, None, None);
        assert_eq!(check(&keyboards), "none");
        keyboards[2].map.insert(57, '.', '.');
        assert_eq!(check(&keyboards), "none");
        keyboards[2].map.insert(75, ' ', ' ');
        // A space exists, but the physical source key maps to punctuation.
        assert_eq!(check(&keyboards), "none");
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
            "Manual — привет · Russian\nAutomatic — привет · Russian"
        );
        cfg.general.cycle_word = true;
        assert!(preview(&cfg).starts_with("Manual — ghbdtn · German"));
        cfg.layouts.manual = vec!["ru".into(), "us".into()];
        cfg.layouts.pairs = vec![["us".into(), "de".into()]];
        assert!(preview(&cfg).starts_with("Manual — привет · Russian"));
        assert!(warning(&cfg, &layouts, &use_ru()).is_some());
        cfg.rules.entries.push(use_ru());
        assert!(preview(&cfg).contains("pair excluded"));
        cfg.general.auto = false;
        assert!(preview(&cfg).contains("Automatic — off"));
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
        assert!(preview(&cfg).contains("no dictionary"));
        cfg.rules.entries.push(use_ru());
        assert!(preview(&cfg).ends_with("Automatic — Привет. · Russian\nRule — Russian"));
        cfg.detection.allow_retype = false;
        assert!(preview(&cfg).contains("switch to Russian without editing"));
        cfg.rules.entries.push(Rule {
            prefix: true,
            ..Rule::keep("GHB".into())
        });
        assert!(preview(&cfg).ends_with("Rule — keep as typed"));
        assert!(warning(&cfg, &layouts, &use_ru())
            .unwrap()
            .contains("A protected prefix"));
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
        assert!(result.contains(&format!("Automatic — {} · English", "g".repeat(64))));
        for sample in ["", "one two", "one\t", "??", "ghb&dtn", &"g".repeat(65)] {
            let result = describe(
                &Config::default(),
                &layouts(),
                &Dictionaries::new(),
                LayoutId(0),
                sample,
            );
            assert_eq!(result, "Enter one word of up to 64 characters.");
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
        assert!(preview("ghbdtn").ends_with("Automatic — unchanged"));
        assert!(preview("ghbdtng").ends_with("Automatic — word too long"));
        assert!(preview("ghbdtn&").ends_with("Automatic — привет. · Russian\nRule — Russian"));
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
        assert!(result.starts_with("Manual — no compatible pair"));
        assert!(result.contains("target layout lacks required characters"));
        assert!(preview(&cfg, &layouts, "ghbdtn&!").contains("Automatic — привет.! · Russian"));

        cfg.layouts.manual.clear();
        cfg.general.cycle_word = true;
        layouts[2].map.insert(10, '!', '!');
        assert!(preview(&cfg, &layouts, "ghbdtn!").starts_with("Manual — привет! · Russian"));
    }

    #[test]
    fn identical_spelling_keeps_the_keyboard_unless_a_rule_requests_a_switch() {
        let mut layouts = layouts();
        layouts[0].map.insert(9, '!', '!');
        let mut cfg = Config::default();
        cfg.detection.return_layout_after_retype = true;
        let mut dicts = Dictionaries::new();
        dicts.insert(layouts[1].id, ["ghbdtn".into()].into());
        assert_eq!(
            describe(&cfg, &layouts, &dicts, LayoutId(0), "ghbdtn!"),
            "Manual — ghbdtn! · German\nAutomatic — unchanged"
        );
        cfg.rules.entries.push(Rule {
            target: Some("de".into()),
            ..use_ru()
        });
        // The target cannot type '!', but no keystrokes need to be sent.
        let result = describe(&cfg, &layouts, &Dictionaries::new(), LayoutId(0), "ghbdtn!");
        assert_eq!(
            result,
            "Manual — ghbdtn! · German\nAutomatic — ghbdtn! · German\nRule — German"
        );

        // A changed separator alone still requires retyping the whole edit.
        layouts[1].map.insert(8, '7', '.');
        let result = describe(&cfg, &layouts, &Dictionaries::new(), LayoutId(0), "ghbdtn&");
        assert!(result.contains("Automatic — ghbdtn. · German, then return to English"));

        // A space produced by the user's final punctuation key is visible.
        // Only the implicit space added by the preview can be omitted.
        layouts[1].map.insert(8, '7', ' ');
        let result = describe(&cfg, &layouts, &Dictionaries::new(), LayoutId(0), "ghbdtn&");
        assert!(
            result.contains("Automatic — ghbdtn  · German, then return to English"),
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
        assert!(preview(&cfg).contains("then return to English"));
        cfg.detection.min_word_len = 7;
        // An exact user choice can opt a short spelling in. Prefixes cannot.
        assert!(preview(&cfg).contains("then return to English"));
        cfg.rules.entries[0].prefix = true;
        assert!(preview(&cfg).contains("unchanged"));
        cfg.rules.entries[0].prefix = false;
        cfg.detection.min_word_len = 3;
        cfg.detection.max_word_len = 5;
        assert!(preview(&cfg).contains("too long"));
        cfg.detection.max_word_len = 64;
        cfg.rules.entries[0].target = Some("us".into());
        assert!(preview(&cfg).ends_with("layout already active"));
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
            "Manual — ghbdtn · German\nAutomatic — unchanged\nRule — target layout unavailable"
        );
        // An explicit Keep rule still takes priority over an unavailable target.
        cfg.rules.entries.push(Rule {
            prefix: true,
            ..Rule::keep("ghb".into())
        });
        assert!(preview(&cfg, &layouts).ends_with("Rule — keep as typed"));

        cfg.rules.entries.pop();
        cfg.rules.entries[0].target = Some("ru".into());
        layouts[1].display_name = "ru".into();
        assert!(preview(&cfg, &layouts).ends_with("Rule — multiple layouts share this ID"));
        assert!(warning(&cfg, &layouts, &cfg.rules.entries[0])
            .unwrap()
            .contains("share this ID"));
    }

    #[test]
    fn saved_warnings_match_individual_checks_in_display_order() {
        let layouts = layouts();
        let mut cfg = Config::default();
        cfg.rules.entries = (0..256)
            .map(|i| Rule {
                target: (i % 2 == 0).then(|| "ru".into()),
                enabled: i % 5 != 0,
                ..Rule::keep(format!("term{i}"))
            })
            .collect();
        for (prefix, target) in [("TERM1", None), ("term2", Some("ru".into())), ("te", None)] {
            cfg.rules.entries.push(Rule {
                prefix: true,
                target,
                ..Rule::keep(prefix.into())
            });
        }
        let rows = rule_warnings(&cfg, &layouts);
        assert_eq!(rows.len(), cfg.rules.entries.len());
        for (rule, row) in cfg.rules.entries.iter().zip(rows) {
            assert_eq!(row, warning(&cfg, &layouts, rule).as_deref());
        }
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
            .contains("overrides"));

        cfg.rules.entries = vec![short_use_prefix.clone()];
        assert!(warning(&cfg, &layouts, &keep_prefix)
            .unwrap()
            .contains("overrides"));
        assert!(warning(&cfg, &layouts, &exact_keep)
            .unwrap()
            .contains("overrides"));

        cfg.rules.entries = vec![keep_prefix.clone()];
        assert!(warning(&cfg, &layouts, &short_use_prefix)
            .unwrap()
            .contains("A protected prefix"));

        cfg.rules.entries = vec![exact_keep];
        assert!(warning(&cfg, &layouts, &short_use_prefix)
            .unwrap()
            .contains("An exact exception"));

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
        assert!(message.contains("A protected prefix"));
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
