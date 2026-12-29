//! Select a layout and validate the edit before it can affect the keyboard.

mod word_rules;

use word_rules::RuleMatch;
pub use word_rules::{RuleAction, TargetError, WordRules};

use crate::buffer::{Terminator, Word};
use crate::layout::{Layout, LayoutId};
use crate::replacement::{readings, ConversionPlan, ReplacementUnit};
use crate::rules::{plausible_source, Dictionaries};

/// A proposed edit to the word immediately before the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Keep,
    Switch {
        from: LayoutId,
        to: LayoutId,
        retype: String,
        /// Erase just the suffix that needs replacement. A correct opening
        /// quote, for example, can stay on screen.
        backspaces: usize,
    },
}

/// Recognise complete words using the dictionaries of the allowed layouts.
#[derive(Debug)]
pub struct Detector {
    dicts: Dictionaries,
    min_word_len: usize,
    rules: WordRules,
}

impl Detector {
    #[must_use]
    pub fn new(dicts: Dictionaries, min_word_len: usize) -> Self {
        Self {
            dicts,
            min_word_len,
            rules: WordRules::default(),
        }
    }

    #[must_use]
    pub fn with_rules(mut self, rules: WordRules) -> Self {
        self.rules = rules;
        self
    }

    /// Manual corrections and previews use the same lexicons as detection.
    #[must_use]
    pub fn dictionaries(&self) -> &Dictionaries {
        &self.dicts
    }

    #[must_use]
    pub fn rules(&self) -> &WordRules {
        &self.rules
    }

    pub fn set_rules(&mut self, rules: WordRules) {
        self.rules = rules;
    }

    /// Only a visible separator is a safe place to correct a completed word.
    #[must_use]
    pub fn decide(&self, word: &Word, layouts: &[Layout]) -> Decision {
        self.decide_in(word, layouts.iter())
    }

    /// The caller can preselect allowed layout pairs without cloning key maps.
    pub fn decide_in<'a>(
        &self,
        word: &Word,
        layouts: impl Iterator<Item = &'a Layout>,
    ) -> Decision {
        self.decide_with_spelling(word, layouts).0
    }

    /// Also return the typed source spelling without the chosen separators.
    /// The spelling is private undo context and must never be logged.
    pub fn decide_with_spelling<'a>(
        &self,
        word: &Word,
        layouts: impl Iterator<Item = &'a Layout>,
    ) -> (Decision, Option<String>) {
        let separator = match word.terminator {
            Terminator::Whitespace(' ') => ' ',
            Terminator::Punctuation(ch) => ch,
            _ => return (Decision::Keep, None),
        };
        if word.text.chars().any(|c| c.is_numeric() || c.is_control()) {
            return (Decision::Keep, None);
        }

        let rule = self.rules.at_boundary(&word.text);
        let exact = rule.as_ref().is_some_and(|r| !r.prefix);
        let selected = match rule {
            Some(rule) => self.rule_plan(word, layouts, rule),
            None if self.dicts.contains(word.layout, &word.text) => return (Decision::Keep, None),
            // A larger dictionary on the other side can recognize an
            // unchanged word. Keep the keyboard in that case. Each stroke
            // renders one character, with any untouched leading quote
            // excluded from the replacement suffix.
            None => self.match_word(word, layouts).filter(|(layout, plan)| {
                !word.text.ends_with(&plan.text) || word.separator_in(layout) != Some(separator)
            }),
        };
        let Some((target, plan)) = selected else {
            return (Decision::Keep, None);
        };
        // A winning dictionary reading may reveal additional punctuation,
        // e.g. the final б in `Руддщб` is the comma in `Hello,`. Such a reading
        // can veto the edit, but must never force one by dropping a letter.
        if plan.source_core != word.text
            && self
                .rules
                .resolve(&plan.source_core)
                .is_some_and(|action| action != RuleAction::Use(target.id))
        {
            return (Decision::Keep, None);
        }
        // Only a user-specified exact spelling can opt a short word in.
        // Prefix and dictionary matches still need the configured length.
        if (!exact && plan.target_core.chars().count() < self.min_word_len)
            || looks_like_identifier(&plan.target_core)
            || !matches!(
                word.separator_in(target),
                Some(' ' | ',' | '.' | '!' | '?' | ':' | ';')
            )
        {
            return (Decision::Keep, None);
        }
        let decision = Decision::Switch {
            from: word.layout,
            to: target.id,
            retype: plan.text,
            backspaces: plan.backspaces,
        };
        (decision, Some(plan.source_core))
    }

    // A configured target overrides dictionaries, never the caller's pair
    // filter. Do not silently substitute another layout or an unmapped key.
    fn rule_plan<'a>(
        &self,
        word: &Word,
        layouts: impl Iterator<Item = &'a Layout>,
        rule: RuleMatch<'_>,
    ) -> Option<(&'a Layout, ConversionPlan)> {
        let RuleAction::Use(id) = rule.action else {
            return None;
        };
        if id == word.layout || looks_like_identifier(rule.core) {
            return None;
        }
        let mut candidates = layouts.filter(|layout| layout.id == id);
        let target = candidates.next()?;
        if candidates.next().is_some()
            || word
                .keystrokes
                .iter()
                .any(|&(code, shift)| target.map.decode(code, shift).is_none())
        {
            return None;
        }
        let units = ReplacementUnit::from_word(word)?;
        // A prefix can leave the final key ambiguous, e.g. ю and a period
        // in `k.,k..`. Prefer a confirmed longer word in the chosen layout.
        let plan = readings(&units, target).find(|plan| {
            plan.source_core == rule.core
                || (rule.allows_longer(&plan.source_core)
                    && self.dicts.contains(id, &plan.target_core))
        })?;
        if !plan.target_core.chars().all(char::is_alphabetic) {
            return None;
        }
        Some((target, plan))
    }

    fn match_word<'a>(
        &self,
        word: &Word,
        layouts: impl Iterator<Item = &'a Layout>,
    ) -> Option<(&'a Layout, ConversionPlan)> {
        let units = ReplacementUnit::from_word(word)?;
        let mut winner: Option<(&Layout, ConversionPlan)> = None;
        for layout in layouts.filter(|l| l.id != word.layout) {
            let mut hit = None;
            for plan in readings(&units, layout) {
                // A shorter reading can still recognise the source even
                // after the full span matched a target (e.g. `crt,`).
                if plan.source_core != word.text
                    && plausible_source(&units, &plan.source_core)
                    && self.dicts.contains(word.layout, &plan.source_core)
                {
                    return None;
                }
                if hit.is_none() && self.dicts.contains(layout.id, &plan.target_core) {
                    hit = Some(plan);
                }
            }
            let Some(plan) = hit else { continue };
            if let Some((previous, first)) = &winner {
                // Choose the first keyboard variant when the edits agree.
                // A different language, spelling or separator is ambiguous.
                if layout.language != previous.language
                    || plan.text != first.text
                    || word.separator_in(layout) != word.separator_in(previous)
                {
                    return None;
                }
            } else {
                winner = Some((layout, plan));
            }
        }
        winner
    }
}

// Check the target word after resolving edge punctuation. Title case and
// all-caps are common in prose, a capital after lowercase suggests code.
fn looks_like_identifier(text: &str) -> bool {
    let mut lower = false;
    for ch in text.chars() {
        if ch.is_numeric() || ch.is_control() || (lower && ch.is_uppercase()) {
            return true;
        }
        lower |= ch.is_lowercase();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::LayoutMap;

    fn layouts() -> [Layout; 2] {
        let letters = [
            (18, 'e', 'у'),
            (31, 's', 'ы'),
            (34, 'g', 'п'),
            (35, 'h', 'р'),
            (48, 'b', 'и'),
            (32, 'd', 'в'),
            (20, 't', 'е'),
            (49, 'n', 'т'),
            (24, 'o', 'щ'),
            (47, 'v', 'м'),
            (37, 'k', 'л'),
        ];
        let mut us = LayoutMap::new();
        let mut ru = LayoutMap::new();
        for (code, lat, cyr) in letters {
            us.insert(code, lat, lat.to_ascii_uppercase());
            ru.insert(code, cyr, cyr.to_uppercase().next().unwrap());
        }
        us.insert(51, ',', '<');
        ru.insert(51, 'б', 'Б');
        us.insert(52, '.', '>');
        ru.insert(52, 'ю', 'Ю');
        us.insert(26, '[', '{');
        ru.insert(26, 'х', 'Х');
        us.insert(27, ']', '}');
        ru.insert(27, 'ъ', 'Ъ');
        us.insert(8, '7', '&');
        ru.insert(8, '7', '?');
        [
            Layout {
                id: LayoutId(0),
                code: "us".into(),
                language: "en".into(),
                display_name: "US".into(),
                map: us,
            },
            Layout {
                id: LayoutId(1),
                code: "ru".into(),
                language: "ru".into(),
                display_name: "RU".into(),
                map: ru,
            },
        ]
    }

    fn typed(text: &str, layout: &Layout) -> Word {
        Word {
            text: text.into(),
            layout: layout.id,
            keystrokes: text
                .chars()
                .map(|c| layout.map.encode(c).expect("fixture maps every char"))
                .collect(),
            terminator: Terminator::Whitespace(' '),
            terminator_stroke: None,
        }
    }

    fn dictionaries(en: &[&str], ru: &[&str]) -> Dictionaries {
        let mut dicts = Dictionaries::new();
        dicts.insert(LayoutId(0), en.iter().map(|w| String::from(*w)).collect());
        dicts.insert(LayoutId(1), ru.iter().map(|w| String::from(*w)).collect());
        dicts
    }

    fn one_rule(pattern: &str, prefix: bool, action: RuleAction) -> WordRules {
        let mut rules = WordRules::default();
        rules.insert(pattern, prefix, action);
        rules
    }

    #[test]
    fn protection_is_case_insensitive_and_stops_at_real_boundaries() {
        let layouts = layouts();
        let detector = Detector::new(dictionaries(&[], &["привет", "хпривет", "приветбт"]), 3)
            .with_rules(one_rule("ghbdtn", false, RuleAction::Keep));
        for input in ["Ghbdtn", "GHBDTN,", "[Ghbdtn]."] {
            let mut word = typed(input, &layouts[0]);
            word.terminator = Terminator::Punctuation('!');
            assert_eq!(
                detector.decide_with_spelling(&word, layouts.iter()),
                (Decision::Keep, None)
            );
        }
        for input in ["[ghbdtn", "ghbdtn,n"] {
            assert!(matches!(
                detector.decide(&typed(input, &layouts[0]), &layouts),
                Decision::Switch { .. }
            ));
        }
    }

    #[test]
    fn a_letter_that_becomes_a_separator_can_veto_but_never_force_a_switch() {
        let layouts = layouts();
        let word = typed("Приветб", &layouts[1]);
        let detector = Detector::new(dictionaries(&["ghbdtn"], &[]), 3);
        let (decision, spelling) = detector.decide_with_spelling(&word, layouts.iter());
        assert!(matches!(decision, Decision::Switch { retype, .. } if retype == "Ghbdtn,"));
        assert_eq!(spelling.as_deref(), Some("Привет"));
        let keep = detector.with_rules(one_rule("привет", false, RuleAction::Keep));
        assert_eq!(keep.decide(&word, &layouts), Decision::Keep);
        let use_us = Detector::new(dictionaries(&["ghbdtn"], &["приветб"]), 3)
            .with_rules(one_rule("привет", false, RuleAction::Use(layouts[0].id)));
        assert_eq!(use_us.decide(&word, &layouts), Decision::Keep);
    }

    #[test]
    fn explicit_target_beats_dictionaries_only_when_unique_and_allowed() {
        let [us, ru] = layouts();
        let mut other = ru.clone();
        other.id = LayoutId(2);
        let word = typed("[Ghbdtn],", &us);
        let detector = Detector::new(dictionaries(&["[ghbdtn],", "ghbdtn"], &[]), 3)
            .with_rules(one_rule("ghbdtn", false, RuleAction::Use(ru.id)));
        for order in [[&other, &ru], [&ru, &other]] {
            let (decision, spelling) = detector.decide_with_spelling(&word, order.into_iter());
            assert_eq!(
                decision,
                Decision::Switch {
                    from: us.id,
                    to: ru.id,
                    retype: "Привет],".into(),
                    backspaces: 8,
                }
            );
            assert_eq!(spelling.as_deref(), Some("Ghbdtn"));
        }
        for order in [[&us, &other], [&ru, &ru]] {
            assert_eq!(detector.decide_in(&word, order.into_iter()), Decision::Keep);
        }
        for id in [us.id, LayoutId(8)] {
            let detector = Detector::new(dictionaries(&[], &["привет"]), 3).with_rules(one_rule(
                "ghbdtn",
                false,
                RuleAction::Use(id),
            ));
            assert_eq!(
                detector.decide_in(&word, [&us, &ru].into_iter()),
                Decision::Keep
            );
        }
    }

    #[test]
    fn prefix_rules_respect_minimum_length_identifiers_separators_and_mapping() {
        let [us, mut ru] = layouts();
        let detector = Detector::new(Dictionaries::new(), 3).with_rules(one_rule(
            "gh",
            true,
            RuleAction::Use(ru.id),
        ));
        for input in ["gh.", "gh7", "ghBdtn"] {
            assert_eq!(
                detector.decide_in(&typed(input, &us), [&ru].into_iter()),
                Decision::Keep
            );
        }
        let mut word = typed("Ghbdtn.", &us);
        for terminator in [
            Terminator::MaxLength,
            Terminator::CommandModifier,
            Terminator::NonText,
            Terminator::Whitespace('\t'),
            Terminator::Punctuation('/'),
        ] {
            word.terminator = terminator;
            assert_eq!(detector.decide_in(&word, [&ru].into_iter()), Decision::Keep);
        }
        word.terminator = Terminator::Punctuation('&');
        word.terminator_stroke = Some((8, true));
        assert!(matches!(detector.decide_in(&word, [&ru].into_iter()),
            Decision::Switch { retype, .. } if retype == "Привет."));
        ru.map.insert_levels(35, None, None);
        assert_eq!(detector.decide_in(&word, [&ru].into_iter()), Decision::Keep);
    }

    #[test]
    fn a_prefix_keeps_the_closing_bracket_even_if_its_key_completes_a_known_word() {
        let layouts = layouts();
        let word = typed("[ghbdtn]", &layouts[0]);
        let detector = Detector::new(dictionaries(&[], &["приветъ"]), 3).with_rules(one_rule(
            "ghb",
            true,
            RuleAction::Use(layouts[1].id),
        ));
        let (decision, spelling) = detector.decide_with_spelling(&word, layouts.iter());
        assert_eq!(spelling.as_deref(), Some("ghbdtn"));
        assert_eq!(
            decision,
            Decision::Switch {
                from: layouts[0].id,
                to: layouts[1].id,
                retype: "привет]".into(),
                backspaces: 7,
            }
        );
    }

    #[test]
    fn reloading_rules_updates_both_short_word_decisions_and_preview() {
        let layouts = layouts();
        let word = typed("gh", &layouts[0]);
        let target = RuleAction::Use(layouts[1].id);
        let mut detector = Detector::new(Dictionaries::new(), 3);
        for (prefix, action, changes) in [
            (true, target, false),
            (false, target, true),
            (false, RuleAction::Keep, false),
        ] {
            detector.set_rules(one_rule("gh", prefix, action));
            assert_eq!(detector.rules().resolve_at_boundary("Gh!"), Some(action));
            assert_eq!(
                matches!(detector.decide(&word, &layouts), Decision::Switch { .. }),
                changes
            );
        }
        detector.set_rules(WordRules::default());
        assert_eq!(detector.rules().resolve("gh"), None);
        assert_eq!(detector.decide(&word, &layouts), Decision::Keep);
    }

    #[test]
    fn a_prefix_uses_the_dictionary_to_distinguish_a_final_letter_from_a_period() {
        let layouts = layouts();
        let word = typed("k.,k..", &layouts[0]);
        let use_ru = RuleAction::Use(layouts[1].id);
        let mut detector = Detector::new(dictionaries(&["k.,k."], &["люблю"]), 3)
            .with_rules(one_rule("k.", true, use_ru));
        let (decision, spelling) = detector.decide_with_spelling(&word, layouts.iter());
        assert!(matches!(decision, Decision::Switch { retype, .. } if retype == "люблю."));
        assert_eq!(spelling.as_deref(), Some("k.,k."));
        detector.set_rules(one_rule("k.,k", false, use_ru));
        assert!(matches!(detector.decide(&word, &layouts),
            Decision::Switch { retype, .. } if retype == "любл.."));
    }

    #[test]
    fn corrects_only_a_unique_target_when_the_source_is_unknown() {
        let layouts = layouts();
        let en = typed("test", &layouts[0]);
        let ru = typed("еуые", &layouts[1]);
        let detector = Detector::new(dictionaries(&["test"], &[]), 3);
        // Manual conversion must see the same source hit as auto-correct.
        assert!(detector.dictionaries().contains(en.layout, &en.text));
        assert!(!detector.dictionaries().contains(ru.layout, &ru.text));
        assert_eq!(detector.decide(&en, &layouts), Decision::Keep);
        assert_eq!(
            detector.decide(&ru, &layouts),
            Decision::Switch {
                from: LayoutId(1),
                to: LayoutId(0),
                retype: "test".into(),
                backspaces: 4,
            }
        );
        let both = Detector::new(dictionaries(&["test"], &["еуые"]), 3);
        assert_eq!(both.decide(&ru, &layouts), Decision::Keep);
        let empty = Detector::new(Dictionaries::new(), 3);
        assert_eq!(empty.decide(&ru, &layouts), Decision::Keep);
    }

    #[test]
    fn dictionary_match_must_change_the_visible_suffix_or_its_separator() {
        let [source, mut target] = layouts();
        target.map = source.map.clone();
        let mut detector = Detector::new(dictionaries(&[], &["test"]), 3);
        for input in ["test", "Test", "[test]."] {
            let word = typed(input, &source);
            assert_eq!(
                detector.decide_with_spelling(&word, [&target].into_iter()),
                (Decision::Keep, None)
            );
        }

        // A shared spelling can still end in a different punctuation mark.
        let mut word = typed("test", &source);
        word.terminator = Terminator::Punctuation('&');
        word.terminator_stroke = Some((8, true));
        target.map.insert(8, '7', '.');
        assert!(matches!(
            detector.decide_in(&word, [&target].into_iter()),
            Decision::Switch { retype, .. } if retype == "test"
        ));

        // Explicit targets still obey the caller's pair filter.
        let word = typed("test", &source);
        for (pattern, prefix) in [("test", false), ("te", true)] {
            detector.set_rules(one_rule(pattern, prefix, RuleAction::Use(target.id)));
            assert!(matches!(
                detector.decide_in(&word, [&target].into_iter()),
                Decision::Switch { to, .. } if to == target.id
            ));
            assert_eq!(
                detector.decide_in(&word, [&source].into_iter()),
                Decision::Keep
            );
        }
    }

    #[test]
    fn minimum_length_blocks_a_dictionary_hit() {
        let layouts = layouts();
        let detector = Detector::new(dictionaries(&["test"], &[]), 5);
        assert_eq!(
            detector.decide(&typed("еуые", &layouts[1]), &layouts),
            Decision::Keep
        );
    }

    #[test]
    fn dictionary_selects_the_longest_matching_span() {
        let layouts = layouts();
        let detector = Detector::new(dictionaries(&[], &["бщме", "щме", "привет"]), 3);
        for (input, core, text, backspaces) in [
            (",ovt", "бщме", "бщме", 4),
            ("ghbdtn.", "привет", "привет.", 7),
        ] {
            let word = typed(input, &layouts[0]);
            let (to, plan) = detector
                .match_word(&word, layouts.iter())
                .expect("a dictionary hit");
            assert_eq!(to.id, LayoutId(1));
            assert_eq!(plan.target_core, core);
            assert_eq!(plan.text, text);
            assert_eq!(plan.backspaces, backspaces);
        }
    }

    #[test]
    fn a_valid_trimmed_source_overrides_even_a_full_target_hit() {
        let layouts = layouts();
        let detector = Detector::new(dictionaries(&["ovt", "ghbdtn"], &["щмеб", "привет"]), 3);
        for (input, index) in [("ovt,", 0), ("приветю", 1)] {
            let word = typed(input, &layouts[index]);
            assert_eq!(detector.decide(&word, &layouts), Decision::Keep);
        }
    }

    #[test]
    fn switch_decision_preserves_unmapped_original_chars() {
        let detector = Detector::new(dictionaries(&["t"], &[]), 1);
        let word = Word {
            text: "е!".into(),
            layout: LayoutId(1),
            keystrokes: vec![(20, false), (99, false)],
            terminator: Terminator::Whitespace(' '),
            terminator_stroke: None,
        };
        assert_eq!(
            detector.decide(&word, &layouts()),
            Decision::Switch {
                from: LayoutId(1),
                to: LayoutId(0),
                retype: "t!".into(),
                backspaces: 2,
            }
        );
    }
}
