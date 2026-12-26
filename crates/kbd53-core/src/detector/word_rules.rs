use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;

use crate::layout::LayoutId;

const SENTENCE_PUNCTUATION: [char; 7] = ['.', ',', '!', '?', ':', ';', '…'];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RuleAction {
    Keep,
    Use(LayoutId),
    /// Both resolution errors veto an edit. Preserve their reason for
    /// previews so a missing keyboard never looks like a deliberate Keep.
    Unavailable(TargetError),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TargetError {
    Missing,
    Ambiguous,
}

pub(super) struct RuleMatch<'a> {
    pub core: &'a str,
    pub action: RuleAction,
    pub prefix: bool,
}

impl RuleMatch<'_> {
    /// Only a prefix leaves room to reclaim punctuation keys as final letters.
    pub fn allows_longer(&self, longer: &str) -> bool {
        self.prefix
            && longer.strip_prefix(self.core).is_some_and(|suffix| {
                !suffix.is_empty() && suffix.trim_matches(SENTENCE_PUNCTUATION).is_empty()
            })
    }
}

fn lowercase(text: &str) -> Cow<'_, str> {
    if text.chars().any(|ch| ch.to_lowercase().next() != Some(ch)) {
        Cow::Owned(text.to_lowercase())
    } else {
        Cow::Borrowed(text)
    }
}

/// Enabled rules for the current layout registry. Never log the spellings.
#[derive(Clone, Default)]
pub struct WordRules {
    exact: HashMap<String, RuleAction>,
    prefixes: HashMap<String, RuleAction>,
}

impl fmt::Debug for WordRules {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WordRules")
            .field("exact", &self.exact.len())
            .field("prefixes", &self.prefixes.len())
            .finish()
    }
}

impl WordRules {
    pub fn insert(&mut self, pattern: &str, prefix: bool, action: RuleAction) {
        let table = if prefix {
            &mut self.prefixes
        } else {
            &mut self.exact
        };
        // Configuration rejects duplicates. Also fail closed for callers
        // building a set directly with conflicting targets.
        table
            .entry(pattern.to_lowercase())
            .and_modify(|previous| {
                if *previous != action {
                    *previous = RuleAction::Keep;
                }
            })
            .or_insert(action);
    }

    /// Resolve a complete typed spelling, independent of the source layout.
    #[must_use]
    pub fn resolve(&self, typed: &str) -> Option<RuleAction> {
        if self.exact.is_empty() && self.prefixes.is_empty() {
            return None;
        }
        self.lookup(&lowercase(typed)).map(|(_, action)| action)
    }

    /// Resolve the visible spelling and its punctuation as in the detector.
    #[must_use]
    pub fn resolve_at_boundary(&self, typed: &str) -> Option<RuleAction> {
        self.at_boundary(typed).map(|rule| rule.action)
    }

    fn lookup(&self, key: &str) -> Option<(usize, RuleAction)> {
        let mut winner = self.exact.get(key).map(|&action| (usize::MAX, action));
        if !self.prefixes.is_empty() {
            // Longest prefix first. A shorter Keep still vetoes any target.
            for (start, ch) in key.char_indices().rev() {
                let end = start + ch.len_utf8();
                if let Some(&action) = self.prefixes.get(&key[..end]) {
                    if !matches!(action, RuleAction::Use(_)) {
                        return Some((end, action));
                    }
                    winner.get_or_insert((end, action));
                }
            }
        }
        winner
    }

    /// Try a complete spelling first, then visible punctuation boundaries.
    /// Do not strip arbitrary keys such as a lone '[' (Russian х).
    pub(super) fn at_boundary<'a>(&self, text: &'a str) -> Option<RuleMatch<'a>> {
        if self.exact.is_empty() && self.prefixes.is_empty() {
            return None;
        }
        // Fold once, keeping the original case for the edit and undo. Lowercase
        // conversion can change the byte length, but not the edge punctuation.
        let folded = lowercase(text);
        let mut original = text.chars();
        let mut key = folded.chars();
        let mut winner = None;
        loop {
            let core = original.as_str();
            let Some(close) = original.next_back() else {
                break;
            };
            if let Some((rank, action)) = self.lookup(key.as_str()) {
                if !matches!(action, RuleAction::Use(_)) {
                    winner = Some((rank, core, action));
                    break;
                }
                match winner {
                    Some((best, _, _)) if best > rank => {}
                    Some((best, _, other)) if best == rank && action != other => {
                        winner = Some((rank, core, RuleAction::Keep));
                    }
                    _ => winner = Some((rank, core, action)),
                }
            }
            // Consume a trailing mark or a pair of enclosing marks in both
            // spellings. Only the original determines where a word can end.
            key.next_back();
            if !SENTENCE_PUNCTUATION.contains(&close) {
                if !original.next().is_some_and(|open| paired(open, close)) {
                    break;
                }
                key.next();
            }
        }
        winner.map(|(rank, core, action)| RuleMatch {
            core,
            action,
            prefix: rank != usize::MAX,
        })
    }
}

fn paired(open: char, close: char) -> bool {
    matches!(
        (open, close),
        ('(', ')') | ('[', ']') | ('{', '}') | ('«', '»') | ('“', '”') | ('"', '"') | ('\'', '\'')
    )
}

#[cfg(test)]
mod tests {
    use super::RuleAction::{Keep, Use};
    use super::*;

    #[test]
    fn protection_then_exact_then_longest_prefix_independent_of_order() {
        let short = ("пр", true, Use(LayoutId(1)));
        let long = ("ПрИ", true, Use(LayoutId(2)));
        let exact = ("привет", false, Use(LayoutId(3)));
        for order in [[short, long, exact], [exact, long, short]] {
            let mut rules = WordRules::default();
            for (pattern, prefix, action) in order {
                rules.insert(pattern, prefix, action);
            }
            assert_eq!(rules.resolve("нет"), None);
            assert_eq!(rules.resolve("Про"), Some(short.2));
            assert_eq!(rules.resolve("ПРИВЕТЫ"), Some(long.2));
            assert_eq!(rules.resolve("Привет"), Some(exact.2));
            rules.insert("прив", true, Keep);
            assert_eq!(rules.resolve("Привет"), Some(Keep));
            assert_eq!(rules.resolve("приветы"), Some(Keep));
            rules.insert("SecretMarker", false, Keep);
            let summary = format!("{rules:?}");
            assert!(summary.contains("exact: 2") && summary.contains("prefixes: 3"));
            assert!(!summary.to_lowercase().contains("secretmarker"));
        }
    }

    #[test]
    fn preview_recognises_only_balanced_wrappers_around_a_protected_spelling() {
        let mut rules = WordRules::default();
        rules.insert("ghbdtn", false, Keep);
        for sample in [
            "(Ghbdtn)",
            "{ghbdtn}",
            "'GHBDTN'",
            "\"ghbdtn\"",
            "“Ghbdtn!”",
            "[«ghbdtn»]…",
        ] {
            assert_eq!(rules.resolve_at_boundary(sample), Some(Keep), "{sample}");
        }
        for sample in ["(ghbdtn]", "«ghbdtn”", "'ghbdtn", "xghbdtnx", "", "'"] {
            assert_eq!(rules.resolve_at_boundary(sample), None, "{sample}");
        }
    }

    #[test]
    fn punctuation_in_a_more_specific_rule_is_part_of_the_spelling() {
        let mut rules = WordRules::default();
        rules.insert("k.", true, Use(LayoutId(1)));
        rules.insert("k.,k.", true, Use(LayoutId(2)));
        assert_eq!(rules.resolve_at_boundary("K.,k.."), Some(Use(LayoutId(2))));
        rules.insert("k.,k.", false, Use(LayoutId(3)));
        assert_eq!(rules.resolve_at_boundary("K.,k.."), Some(Use(LayoutId(3))));
        rules.insert("k.,k", false, Keep);
        assert_eq!(rules.resolve_at_boundary("K.,k.."), Some(Keep));
    }

    #[test]
    fn conflicting_targets_are_not_chosen_by_insertion_order() {
        let mut rules = WordRules::default();
        rules.insert("abc", false, Use(LayoutId(1)));
        rules.insert("ABC", false, Use(LayoutId(2)));
        assert_eq!(rules.resolve("Abc"), Some(Keep));
        rules.insert("xyz", false, Use(LayoutId(1)));
        rules.insert("xyz.", false, Use(LayoutId(2)));
        assert_eq!(rules.at_boundary("xyz.").unwrap().action, Keep);
    }

    #[test]
    fn case_conversion_may_change_the_byte_length_of_the_spelling() {
        let mut rules = WordRules::default();
        rules.insert("i\u{307}z", false, Keep);
        let hit = rules.at_boundary("«İZ»...").unwrap();
        assert_eq!(hit.action, Keep);
        assert_eq!(hit.core, "İZ");
    }
}
