//! Select a layout and validate the edit before it can affect the keyboard.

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
}

impl Detector {
    #[must_use]
    pub fn new(dicts: Dictionaries, min_word_len: usize) -> Self {
        Self {
            dicts,
            min_word_len,
        }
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
        if !matches!(
            word.terminator,
            Terminator::Whitespace(' ') | Terminator::Punctuation(_)
        ) || word.text.chars().any(|c| c.is_numeric() || c.is_control())
            || self.dicts.contains(word.layout, &word.text)
        {
            return Decision::Keep;
        }

        let Some((target, plan)) = self.match_word(word, layouts) else {
            return Decision::Keep;
        };
        // Apply the minimum length to the word itself, excluding any
        // punctuation retained by the chosen reading.
        if plan.target_core.chars().count() < self.min_word_len
            || looks_like_identifier(&plan.target_core)
            || !matches!(
                word.separator_in(target),
                Some(' ' | ',' | '.' | '!' | '?' | ':' | ';')
            )
        {
            return Decision::Keep;
        }
        Decision::Switch {
            from: word.layout,
            to: target.id,
            retype: plan.text,
            backspaces: plan.backspaces,
        }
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

    #[test]
    fn corrects_only_a_unique_target_when_the_source_is_unknown() {
        let layouts = layouts();
        let en = typed("test", &layouts[0]);
        let ru = typed("еуые", &layouts[1]);
        let detector = Detector::new(dictionaries(&["test"], &[]), 3);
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
