//! Map physical keystrokes to replacement text and the exact tail to erase.

use crate::buffer::{separator_char, Word};
use crate::layout::{is_word_char, Layout, LayoutId, LayoutMap};

/// One visible character produced by one key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplacementUnit {
    pub raw_code: u32,
    pub shift: bool,
    pub original: char,
}

impl ReplacementUnit {
    #[must_use]
    pub const fn new(raw_code: u32, shift: bool, original: char) -> Self {
        Self {
            raw_code,
            shift,
            original,
        }
    }

    pub(crate) fn from_word(word: &Word) -> Option<Vec<Self>> {
        if word.text.chars().count() != word.keystrokes.len() {
            return None;
        }
        Some(
            word.keystrokes
                .iter()
                .zip(word.text.chars())
                .map(|(&(code, shift), ch)| Self::new(code, shift, ch))
                .collect(),
        )
    }

    fn render(&self, map: &LayoutMap) -> char {
        map.decode(self.raw_code, self.shift)
            .unwrap_or(self.original)
    }
}

/// Text plus the number of characters that must be deleted before it is
/// typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacementPlan {
    pub target: LayoutId,
    pub text: String,
    pub backspaces: usize,
}

/// Retain the original glyph if the target has no mapping for a stroke.
#[must_use]
pub fn replacement_text(units: &[ReplacementUnit], target_map: &LayoutMap) -> String {
    units.iter().map(|unit| unit.render(target_map)).collect()
}

/// A candidate word and the corresponding edit. Unchanged leading
/// punctuation stays on screen and isn't counted in `backspaces`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConversionPlan {
    pub source_core: String,
    pub target_core: String,
    pub text: String,
    pub backspaces: usize,
}

/// Offer spans longest first. Punctuation in either layout may be a word
/// boundary, but only the dictionary can distinguish the last two strokes of
/// `k.,k..` (the `ю` and the period in `люблю.`).
pub(crate) fn readings<'a>(
    units: &'a [ReplacementUnit],
    target: &Layout,
) -> impl Iterator<Item = ConversionPlan> + 'a {
    let candidate: Vec<_> = units.iter().map(|unit| unit.render(&target.map)).collect();
    let n = units.len();
    let anchor = |i: usize| is_word_char(units[i].original) && is_word_char(candidate[i]);
    let first = (0..n).find(|&i| anchor(i));
    let last = (0..n).rfind(|&i| anchor(i));
    let left = first.unwrap_or(0);
    let right = last.map_or(0, |i| n - i - 1);

    // Try nearby readings at both extremes (all letters / all punctuation).
    // A quote and an ellipsis fit in this window. Bounding the search to
    // 30 spans avoids quadratic dictionary work for long punctuation runs.
    const WINDOW: usize = 4;
    let edges = left + right;
    let near_full = 0..=edges.min(WINDOW);
    let near_trimmed = (WINDOW + 1).max(edges.saturating_sub(WINDOW))..=edges;
    near_full
        .chain(near_trimmed)
        .flat_map(move |trim| {
            (trim.saturating_sub(right)..=left.min(trim))
                .map(move |start| start..n - (trim - start))
        })
        .filter(|core| !core.is_empty())
        .map(move |core| {
            let edge = |i: usize| separator_char(units[i].original, candidate[i]);
            // A leading quote may already be correct, or it may still be
            // displayed as the Russian letter Э. Only erase what must change.
            let start = (0..core.start)
                .find(|&i| edge(i) != units[i].original)
                .unwrap_or(core.start);
            let text = (start..core.start)
                .map(edge)
                .chain(candidate[core.clone()].iter().copied())
                .chain((core.end..n).map(edge))
                .collect();
            ConversionPlan {
                source_core: units[core.clone()].iter().map(|u| u.original).collect(),
                target_core: candidate[core].iter().collect(),
                text,
                backspaces: n - start,
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Terminator;
    use crate::rules::{sentence_plan, Dictionaries};

    fn conversion_plan(word: &Word, target: &Layout) -> Option<ConversionPlan> {
        conversion_candidates(word, target).into_iter().next()
    }

    fn conversion_candidates(word: &Word, target: &Layout) -> Vec<ConversionPlan> {
        let Some(units) = ReplacementUnit::from_word(word) else {
            return Vec::new();
        };
        readings(&units, target).collect()
    }

    fn target_layout() -> Layout {
        let mut map = LayoutMap::new();
        map.insert(20, 't', 'T');
        map.insert(18, 'e', 'E');
        Layout {
            id: LayoutId(7),
            code: "us".into(),
            language: "en".into(),
            display_name: "English".into(),
            map,
        }
    }

    #[test]
    fn replacement_preserves_unmapped_original_chars() {
        let layout = target_layout();
        let units = [
            ReplacementUnit::new(20, false, 'е'),
            ReplacementUnit::new(99, false, '!'),
            ReplacementUnit::new(18, true, 'У'),
        ];

        assert_eq!(replacement_text(&units, &layout.map), "t!E");
    }

    #[test]
    fn punctuation_search_is_bounded_and_never_tries_the_same_span_twice() {
        use std::collections::HashSet;
        let target = target_layout();
        for (n, expected) in [(4, 25), (100, 30)] {
            let dots = vec![ReplacementUnit::new(99, false, '.'); n];
            let mut units = dots.clone();
            units.push(ReplacementUnit::new(20, false, 'е'));
            units.extend(dots);
            let mut seen = HashSet::new();
            for candidate in readings(&units, &target) {
                assert!(seen.insert(candidate.source_core));
            }
            assert_eq!(seen.len(), expected);
            assert!(seen.contains("е"));
        }
    }

    #[test]
    fn plan_counts_visible_chars_to_delete() {
        let layout = target_layout();
        let units = [
            ReplacementUnit::new(20, false, 'е'),
            ReplacementUnit::new(99, false, ' '),
            ReplacementUnit::new(18, false, 'у'),
        ];

        let plan = sentence_plan(&units, &layout, &Dictionaries::new());
        assert_eq!(
            plan,
            ReplacementPlan {
                target: LayoutId(7),
                text: "t e".into(),
                backspaces: 3,
            }
        );
    }

    /// `us` and `ru+mac` shaped pair. The interesting keys:
    /// KEY_COMMA(51) is `,`/`б`, KEY_DOT(52) is `.`/`ю`, KEY_SLASH(53) is
    /// `/` in both.
    fn us_ru_pair() -> (Layout, Layout) {
        let letters = [
            (34, 'g', 'п'),
            (35, 'h', 'р'),
            (48, 'b', 'и'),
            (32, 'd', 'в'),
            (20, 't', 'е'),
            (49, 'n', 'т'),
            (24, 'o', 'щ'),
            (47, 'v', 'м'),
            (37, 'k', 'л'),
            (31, 's', 'ы'),
            (16, 'q', 'й'),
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
        // ru+mac keeps `.` and `,` on shifted digits.
        us.insert(8, '7', '&');
        ru.insert(8, '7', '.');
        for m in [&mut us, &mut ru] {
            m.insert(53, '/', '?');
            m.insert(57, ' ', ' ');
        }
        (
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
        )
    }

    fn typed(text: &str, layout: &Layout, terminator: Terminator) -> Word {
        let keystrokes: Vec<(u32, bool)> = text
            .chars()
            .map(|c| layout.map.encode(c).expect("fixture must map every char"))
            .collect();
        Word {
            text: text.into(),
            layout: layout.id,
            keystrokes,
            terminator,
            terminator_stroke: None,
        }
    }

    #[test]
    fn plan_replays_mid_word_punctuation_that_is_really_a_letter() {
        // `обмолотый`-shaped: the `,` is the Russian letter `б`, so every
        // stroke belongs to the core and gets replayed.
        let (us, ru) = us_ru_pair();
        let word = typed("o,vokotsq", &us, Terminator::Whitespace(' '));
        let plan = conversion_plan(&word, &ru).expect("core exists");

        assert_eq!(plan.source_core, "o,vokotsq");
        assert_eq!(plan.target_core, "щбмщлщеый");
        assert_eq!(plan.text, "щбмщлщеый");
        assert_eq!(plan.backspaces, 9);
    }

    #[test]
    fn default_plan_replays_every_stroke() {
        // Without dictionary evidence the safe reading is "the user typed a
        // word, convert all of it".
        let (us, ru) = us_ru_pair();
        let word = typed("o,vokotsq", &us, Terminator::Whitespace(' '));
        let plan = conversion_plan(&word, &ru).expect("plan exists");

        assert_eq!(plan.source_core, "o,vokotsq");
        assert_eq!(plan.text, "щбмщлщеый");
        assert_eq!(plan.backspaces, 9);
    }

    #[test]
    fn candidates_offer_the_untrimmed_reading_first() {
        // `,eath`-shaped: a word *starting* with `б`. The full run is the
        // right answer here, and trimming it would eat the first letter —
        // so the untrimmed reading must be offered before the trimmed one.
        let (us, ru) = us_ru_pair();
        let word = typed(",ovt", &us, Terminator::Whitespace(' '));
        let plans = conversion_candidates(&word, &ru);

        assert_eq!(plans[0].source_core, ",ovt");
        assert_eq!(plans[0].target_core, "бщме");
        assert_eq!(plans[0].backspaces, 4);
        assert!(
            plans.iter().any(|p| p.target_core == "щме"),
            "the trimmed reading must still be offered as a fallback: {plans:?}"
        );
        // Longest core first, always.
        let lengths: Vec<usize> = plans
            .iter()
            .map(|p| p.target_core.chars().count())
            .collect();
        assert!(
            lengths.windows(2).all(|w| w[0] >= w[1]),
            "candidates must be ordered longest-core-first: {lengths:?}"
        );
    }

    #[test]
    fn candidates_offer_a_trailing_period_as_punctuation() {
        // `привет.` typed while `us` is active. Replaying KEY_DOT yields
        // `приветю`; the trimmed reading keeps the period a period.
        let (us, ru) = us_ru_pair();
        let word = typed("ghbdtn.", &us, Terminator::Whitespace(' '));
        let plans = conversion_candidates(&word, &ru);

        assert_eq!(plans[0].target_core, "приветю", "untrimmed reading first");
        let trimmed = plans
            .iter()
            .find(|p| p.target_core == "привет")
            .expect("trimmed reading must be offered");
        assert_eq!(trimmed.source_core, "ghbdtn");
        assert_eq!(trimmed.text, "привет.");
        assert_eq!(trimmed.backspaces, 7);
    }

    #[test]
    fn candidates_convert_a_trailing_letter_the_user_meant_as_punctuation() {
        // The mirror case: English typed while `ru` is active arrives as
        // letters, and the trailing `ю` was meant to be the period that
        // KEY_DOT produces under `us`.
        let (us, ru) = us_ru_pair();
        let word = typed("рщею", &ru, Terminator::Whitespace(' '));
        let plans = conversion_candidates(&word, &us);

        let trimmed = plans
            .iter()
            .find(|p| p.target_core == "hot")
            .expect("trimmed reading must be offered");
        assert_eq!(trimmed.source_core, "рще");
        assert_eq!(trimmed.text, "hot.");
        assert_eq!(trimmed.backspaces, 4);
    }

    #[test]
    fn candidates_leave_a_correct_leading_edge_on_screen() {
        // The leading `/` is already right in both layouts, so the trimmed
        // reading erases only the core after it.
        let (us, ru) = us_ru_pair();
        let word = typed("/ghbdtn", &us, Terminator::Whitespace(' '));
        let plans = conversion_candidates(&word, &ru);

        let trimmed = plans
            .iter()
            .find(|p| p.source_core == "ghbdtn")
            .expect("left-trimmed reading must be offered");
        assert_eq!(trimmed.target_core, "привет");
        assert_eq!(trimmed.text, "привет");
        assert_eq!(trimmed.backspaces, 6, "the leading `/` must not be erased");
    }

    #[test]
    fn trailing_edge_keeps_a_separator_that_is_identical_in_both_layouts() {
        // KEY_SLASH is `/` in both layouts: nothing to fix, reproduce it.
        let (us, ru) = us_ru_pair();
        let word = typed("ghbdtn/", &us, Terminator::Whitespace(' '));
        let plans = conversion_candidates(&word, &ru);

        let trimmed = plans
            .iter()
            .find(|p| p.target_core == "привет")
            .expect("trimmed reading must be offered");
        assert_eq!(trimmed.text, "привет/");
        assert_eq!(trimmed.backspaces, 7);
    }

    #[test]
    fn trailing_edge_uses_the_target_punctuation_when_the_two_differ() {
        // `ru+mac` puts `.` on Shift+7, which renders as `&` under `us`. A
        // Russian sentence typed while `us` is active shows `...&`, and the
        // period — not the ampersand — is what belongs on screen after the
        // conversion. Preferring the on-screen character here produced
        // `уцепивший&`.
        let (us, ru) = us_ru_pair();
        let word = typed("ghbdtn&", &us, Terminator::Whitespace(' '));
        let plans = conversion_candidates(&word, &ru);

        let trimmed = plans
            .iter()
            .find(|p| p.target_core == "привет")
            .expect("trimmed reading must be offered");
        assert_eq!(trimmed.text, "привет.");
        assert_eq!(trimmed.backspaces, 7);
    }

    #[test]
    fn all_punctuation_run_yields_only_the_untrimmed_reading() {
        let (us, ru) = us_ru_pair();
        let word = typed("//", &us, Terminator::Whitespace(' '));
        let plans = conversion_candidates(&word, &ru);

        assert_eq!(plans.len(), 1, "no core survives trimming: {plans:?}");
        assert_eq!(plans[0].source_core, "//");
    }

    #[test]
    fn candidates_are_empty_when_strokes_and_text_disagree() {
        let (_, ru) = us_ru_pair();
        let word = Word {
            text: "ab".into(),
            layout: LayoutId(0),
            keystrokes: vec![(34, false)],
            terminator: Terminator::Whitespace(' '),
            terminator_stroke: None,
        };
        assert!(conversion_candidates(&word, &ru).is_empty());
    }

    #[test]
    fn word_units_reject_mismatched_text_and_strokes() {
        let word = Word {
            text: "ab".into(),
            layout: LayoutId(0),
            keystrokes: vec![(1, false)],
            terminator: Terminator::Whitespace(' '),
            terminator_stroke: None,
        };

        assert!(ReplacementUnit::from_word(&word).is_none());
    }
}
