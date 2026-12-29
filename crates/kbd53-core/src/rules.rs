//! Shared dictionaries and explicit word and sentence conversion.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::detector::{RuleAction, WordRules};
use crate::layout::{is_word_char, Layout, LayoutId};
use crate::replacement::{readings, replacement_text, ReplacementPlan, ReplacementUnit};

/// A lexicon receives the word as typed, preserving case for proper names.
pub trait Lexicon: Send + Sync + std::fmt::Debug {
    fn contains(&self, word: &str) -> bool;
}

impl Lexicon for HashSet<String> {
    fn contains(&self, word: &str) -> bool {
        self.contains(word)
            || (word.chars().any(char::is_uppercase) && self.contains(&word.to_lowercase()))
    }
}

/// Clones share word lists between the detector and manual converter.
#[derive(Debug, Default, Clone)]
pub struct Dictionaries {
    by_layout: HashMap<LayoutId, Arc<dyn Lexicon>>,
}

impl Dictionaries {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, layout: LayoutId, words: HashSet<String>) {
        self.insert_shared(layout, Arc::new(words));
    }

    /// Reuse a language dictionary across multiple variants of one layout.
    pub fn insert_shared(&mut self, layout: LayoutId, words: Arc<dyn Lexicon>) {
        self.by_layout.insert(layout, words);
    }

    /// Whether a dictionary is loaded, independently of any one spelling.
    #[must_use]
    pub fn has_layout(&self, id: LayoutId) -> bool {
        self.by_layout.contains_key(&id)
    }

    #[must_use]
    pub fn contains(&self, layout: LayoutId, word: &str) -> bool {
        self.by_layout
            .get(&layout)
            .is_some_and(|words| words.contains(word))
    }
}

/// Extend an already confirmed correction over up to two short words
/// immediately before it. The caller supplies only the preceding strokes.
#[must_use]
pub fn short_prefix(
    units: &[ReplacementUnit],
    source: &Layout,
    target: &Layout,
    dicts: &Dictionaries,
) -> Option<ReplacementPlan> {
    short_prefix_with_rules(units, source, target, dicts, &WordRules::default())
}

/// Extend only through short words eligible for the same automatic edit.
#[must_use]
pub fn short_prefix_with_rules(
    units: &[ReplacementUnit],
    source: &Layout,
    target: &Layout,
    dicts: &Dictionaries,
    rules: &WordRules,
) -> Option<ReplacementPlan> {
    if source.id == target.id || units.last()?.original != ' ' {
        return None;
    }
    let allowed: &[&str] = match (source.language.as_str(), target.language.as_str()) {
        ("en", "ru") => &[
            "я", "ты", "вы", "он", "не", "на", "из", "от", "по", "да", "но", "до", "со", "им", "ей",
        ],
        ("ru", "en") => &[
            "i", "a", "an", "am", "as", "be", "by", "do", "he", "is", "it", "me", "my", "no", "of",
            "on", "or", "so", "to", "we",
        ],
        _ => return None,
    };

    let mut start = units.len();
    for _ in 0..2 {
        let Some(last) = units[..start].iter().rposition(|u| u.original != ' ') else {
            break;
        };
        let first = units[..last]
            .iter()
            .rposition(|u| u.original == ' ')
            .map_or(0, |i| i + 1);
        let word = &units[first..=last];
        if word.len() > 2
            || (word.len() == 2 && word[1].original.is_uppercase())
            || word.iter().any(|u| {
                !u.original.is_alphabetic()
                    || source.map.decode(u.raw_code, u.shift) != Some(u.original)
            })
            || units[..first]
                .iter()
                .rfind(|u| u.original != ' ')
                .is_some_and(|u| !u.original.is_alphabetic())
        {
            break;
        }

        let typed: String = word.iter().map(|u| u.original).collect();
        if rules
            .resolve(&typed)
            .is_some_and(|action| action != RuleAction::Use(target.id))
        {
            break;
        }
        let converted = replacement_text(word, &target.map);
        // Hunspell accepts every single Latin letter as an abbreviation.
        // Only override it for the Russian first-person pronoun.
        let pronoun = matches!(
            (typed.as_str(), converted.as_str()),
            ("z", "я") | ("Z", "Я")
        );
        // A single letter following a real source word may be a label
        // ("plan Z"). Another confirmed short word provides more context.
        if pronoun && start == units.len() {
            let previous = units[..first]
                .rsplit(|u| u.original == ' ')
                .find(|w| !w.is_empty());
            if let Some(word) = previous.filter(|w| w.len() > 1) {
                let literal: String = word.iter().map(|u| u.original).collect();
                if dicts.contains(source.id, &literal) {
                    break;
                }
            }
        }
        if !allowed.contains(&converted.to_lowercase().as_str())
            || !dicts.contains(target.id, &converted)
            || (!pronoun && dicts.contains(source.id, &typed))
        {
            break;
        }
        start = first;
    }

    (start < units.len()).then(|| ReplacementPlan {
        target: target.id,
        text: replacement_text(&units[start..], &target.map),
        backspaces: units.len() - start,
    })
}

/// An opt-in exception for a complete leading phrase or the gap between
/// two confirmed words. Never use it to predict a word after the caret.
/// The caller checks the position, time and dictionary evidence for the
/// following word. Here we verify every key in the proposed extension.
#[must_use]
pub fn russian_short_prefix(
    units: &[ReplacementUnit],
    source: &Layout,
    target: &Layout,
    dicts: &Dictionaries,
    rules: &WordRules,
) -> Option<ReplacementPlan> {
    let [first, space, rest @ ..] = units else {
        return None;
    };
    if source.language != "en"
        || target.language != "ru"
        || source.id == target.id
        || !dicts.has_layout(source.id)
        || space.original != ' '
        || units.len() > 8
        || units.iter().any(|u| {
            source.map.decode(u.raw_code, u.shift) != Some(u.original)
                || (u.original == ' '
                    && (u.shift || target.map.decode(u.raw_code, false) != Some(' ')))
        })
    {
        return None;
    }

    // Both glyphs matter. A phonetic layout can map the real English
    // words "a" or "I" to the very same Russian conjunctions.
    let letter = |u: &ReplacementUnit| {
        let ch = target.map.decode(u.raw_code, u.shift)?;
        let expected = match u.original.to_ascii_lowercase() {
            'b' => 'и',
            'f' => 'а',
            'd' => 'в',
            'c' => 'с',
            'r' => 'к',
            'j' => 'о',
            'e' => 'у',
            _ => return None,
        };
        (ch.to_lowercase().eq([expected])
            && ch.is_uppercase() == u.original.is_uppercase()
            && rules.resolve(&u.original.to_string()).is_none()
            && dicts.contains(target.id, &ch.to_string()))
        .then_some(expected)
    };
    let lead = letter(first)?;
    if !rest.is_empty() {
        // A conjunction may introduce a preposition ("и в") or the
        // existing, stricter chain of short words ("а я не").
        if !matches!(lead, 'и' | 'а')
            || rest[0].original == ' '
            || rest.iter().any(|u| u.original.is_uppercase())
            || rest
                .windows(2)
                .any(|p| p[0].original == ' ' && p[1].original == ' ')
        {
            return None;
        }
        let preposition = matches!(rest, [u, gap] if gap.original == ' '
            && matches!(letter(u), Some('в' | 'с' | 'к' | 'о' | 'у')));
        if !preposition
            && short_prefix_with_rules(rest, source, target, dicts, rules)
                .is_none_or(|p| p.backspaces != rest.len())
        {
            return None;
        }
    }
    Some(ReplacementPlan {
        target: target.id,
        text: replacement_text(units, &target.map),
        backspaces: units.len(),
    })
}

// Short abbreviations are common in full dictionaries. Protect "it." and
// "[it]", but don't read the middle of "\;br" (ёжик) or "[kt," (хлеб)
// as a separate English word.
pub(crate) fn plausible_source(units: &[ReplacementUnit], core: &str) -> bool {
    let len = core.chars().count();
    if len == units.len() || len >= 3 {
        return true;
    }
    let visible: String = units.iter().map(|unit| unit.original).collect();
    let punctuation = ['.', ',', '!', '?', ':', ';', '…'];
    let bare = visible.trim_end_matches(punctuation);
    bare == core
        || [
            ('"', '"'),
            ('\'', '\''),
            ('(', ')'),
            ('[', ']'),
            ('{', '}'),
            ('«', '»'),
            ('“', '”'),
        ]
        .into_iter()
        .any(|(open, close)| {
            bare.strip_prefix(open)
                .and_then(|s| s.strip_suffix(close))
                .is_some_and(|inner| inner.trim_end_matches(punctuation) == core)
        })
}

fn word_range(units: &[ReplacementUnit]) -> Option<std::ops::Range<usize>> {
    let last = units.iter().rposition(|unit| is_word_char(unit.original))?;
    let start = units[..last]
        .iter()
        .rposition(|unit| !is_word_char(unit.original))
        .map_or(0, |i| i + 1);
    let suffix = &units[last + 1..];
    if suffix.iter().any(|unit| unit.original.is_control()) {
        return None;
    }
    let end = last
        + 1
        + suffix
            .iter()
            .take_while(|unit| !unit.original.is_whitespace())
            .count();
    Some(start..end)
}

// A visible comma might be a Russian б. For a cycle consider every layout
// up front, even if the first step is between two Latin layouts.
fn wide_start<'a>(
    units: &[ReplacementUnit],
    start: usize,
    layouts: impl Iterator<Item = &'a Layout> + Clone,
) -> usize {
    units[..start]
        .iter()
        .rposition(|unit| {
            unit.original.is_whitespace()
                || unit.original.is_control()
                || (!is_word_char(unit.original)
                    && !layouts.clone().any(|layout| {
                        layout
                            .map
                            .decode(unit.raw_code, unit.shift)
                            .is_some_and(is_word_char)
                    }))
        })
        .map_or(0, |i| i + 1)
}

// Preserve a recognised prefix in "test,qzz" without cutting an unknown
// "qz,zx" down to its last two letters.
fn skip_known_prefix(
    units: &[ReplacementUnit],
    wide: usize,
    start: usize,
    current: LayoutId,
    dicts: &Dictionaries,
) -> usize {
    let mut prefix = String::new();
    let mut fallback = wide;
    for (i, unit) in units[wide..start].iter().enumerate() {
        if is_word_char(unit.original) {
            prefix.push(unit.original);
        } else {
            if !prefix.is_empty() && dicts.contains(current, &prefix) {
                fallback = wide + i + 1;
            }
            prefix.clear();
        }
    }
    fallback
}

/// Convert only the word nearest the caret, replaying its visible suffix.
/// A manual request always leaves the current layout, even for known words.
#[must_use]
pub fn previous_word_plan<'a>(
    units: &[ReplacementUnit],
    current: LayoutId,
    layouts: impl IntoIterator<Item = &'a Layout, IntoIter: Clone>,
    dicts: &Dictionaries,
) -> Option<ReplacementPlan> {
    let layouts = layouts.into_iter();
    let index = layouts.clone().position(|layout| layout.id == current)?;
    let std::ops::Range { start, end } = word_range(units)?;
    let word = &units[start..end];
    let mut choice = None;
    for target in layouts.clone().skip(index + 1).chain(layouts.take(index)) {
        let wide_start = wide_start(units, start, std::iter::once(target));
        let wider = (wide_start != start).then_some(&units[wide_start..end]);
        let mut candidates = wider
            .into_iter()
            .chain([word])
            .flat_map(|run| readings(run, target));
        if let Some(plan) = candidates.find(|plan| dicts.contains(target.id, &plan.target_core)) {
            choice = Some((target.id, plan));
            break;
        }
        if choice.is_none() {
            let fallback = skip_known_prefix(units, wide_start, start, current, dicts);
            choice = readings(&units[fallback..end], target)
                .last()
                .map(|plan| (target.id, plan));
        }
    }
    let (target, plan) = choice?;
    let mut text = plan.text;
    text.extend(units[end..].iter().map(|unit| unit.original));
    Some(ReplacementPlan {
        target,
        text,
        backspaces: plan.backspaces + (units.len() - end),
    })
}

/// Freeze the complete word for every step. A dictionary can identify a
/// boundary, but never chooses which layout comes next.
#[must_use]
pub fn cycle_word_units<'a, 'b>(
    units: &'a [ReplacementUnit],
    current: LayoutId,
    layouts: impl IntoIterator<Item = &'b Layout, IntoIter: Clone>,
    dicts: &Dictionaries,
) -> Option<&'a [ReplacementUnit]> {
    let std::ops::Range { start, end } = word_range(units)?;
    let layouts = layouts.into_iter();
    let wide = wide_start(units, start, layouts.clone());
    if wide == start {
        return Some(&units[start..]);
    }

    // Prefer a whole known word to a suffix. If the wider reading has
    // no evidence, a recognised tail ("qzz,vbh") may stand on its own.
    for left in [wide, start] {
        for target in layouts.clone().filter(|l| l.id != current) {
            if let Some(plan) = readings(&units[left..end], target)
                .find(|plan| dicts.contains(target.id, &plan.target_core))
            {
                return Some(&units[end - plan.backspaces..]);
            }
        }
    }
    Some(&units[skip_known_prefix(units, wide, start, current, dicts)..])
}

/// Re-segmenting the last output would lose letters that became punctuation.
#[must_use]
pub fn cycle_word_text(
    units: &[ReplacementUnit],
    source: LayoutId,
    target: &Layout,
    dicts: &Dictionaries,
) -> String {
    if source == target.id {
        return units.iter().map(|unit| unit.original).collect();
    }
    let mut text = String::with_capacity(units.len());
    for run in units.chunk_by(|a, b| a.original.is_whitespace() == b.original.is_whitespace()) {
        if run[0].original.is_whitespace() {
            text.extend(run.iter().map(|u| u.original));
        } else {
            cycle_run(run, target, dicts, &mut text);
        }
    }
    text
}

fn cycle_run(run: &[ReplacementUnit], target: &Layout, dicts: &Dictionaries, text: &mut String) {
    let visible = |u: &ReplacementUnit| u.original;
    if let Some(plan) =
        readings(run, target).find(|plan| dicts.contains(target.id, &plan.target_core))
    {
        text.extend(run[..run.len() - plan.backspaces].iter().map(visible));
        text.push_str(&plan.text);
    } else {
        // An unknown name can begin with a key like б. Translate it and
        // all interior letters, keeping trailing punctuation as punctuation.
        let letters = run
            .iter()
            .rposition(|u| is_word_char(u.original))
            .map_or(0, |i| i + 1);
        text.push_str(&replacement_text(&run[..letters], &target.map));
        text.extend(run[letters..].iter().map(|u| {
            let mapped = target.map.decode(u.raw_code, u.shift).unwrap_or(u.original);
            crate::buffer::separator_char(u.original, mapped)
        }));
    }
}

/// Render and score the same text. Replaying a trailing `.` blindly in
/// Russian would turn `ghbdtn.` into `приветю` and also lose a dictionary hit.
fn render_sentence(
    units: &[ReplacementUnit],
    target: &Layout,
    dicts: &Dictionaries,
) -> (String, usize) {
    let mut text = String::with_capacity(units.len());
    let mut hits = 0;
    for run in units.chunk_by(|a, b| a.original.is_whitespace() == b.original.is_whitespace()) {
        if run[0].original.is_whitespace() {
            text.extend(run.iter().map(|unit| unit.original));
        } else if let Some(plan) = readings(run, target).find(|plan| {
            (plan.target_core != plan.source_core || plausible_source(run, &plan.source_core))
                && dicts.contains(target.id, &plan.target_core)
        }) {
            hits += 1;
            text.extend(
                run[..run.len() - plan.backspaces]
                    .iter()
                    .map(|unit| unit.original),
            );
            text.push_str(&plan.text);
        } else {
            text.push_str(&replacement_text(run, &target.map));
        }
    }
    (text, hits)
}

/// Plan a user-requested conversion of the entire buffered sentence.
#[must_use]
pub fn sentence_plan(
    units: &[ReplacementUnit],
    target: &Layout,
    dicts: &Dictionaries,
) -> ReplacementPlan {
    let (text, _) = render_sentence(units, target, dicts);
    ReplacementPlan {
        target: target.id,
        text,
        backspaces: units.len(),
    }
}

/// Prefer the layout with the most recognised words. In a tie prefer
/// the text already on screen to an unnecessary rewrite.
#[must_use]
pub fn best_layout_for_replacement_units(
    units: &[ReplacementUnit],
    layouts: &[Layout],
    dicts: &Dictionaries,
) -> Option<LayoutId> {
    let mut best = None;
    let mut score = (0, false);
    for layout in layouts {
        let (text, hits) = render_sentence(units, layout, dicts);
        let same_text = text.chars().eq(units.iter().map(|u| u.original));
        if hits > 0 && (hits, same_text) > score {
            score = (hits, same_text);
            best = Some(layout.id);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::LayoutMap;

    fn en_layout() -> Layout {
        let mut m = LayoutMap::new();
        // Pairs (code/lower/upper) for the word "test".
        m.insert(20, 't', 'T');
        m.insert(18, 'e', 'E');
        m.insert(31, 's', 'S');
        m.insert(37, 'k', 'K');
        m.insert(51, ',', '<');
        m.insert(52, '.', '>');
        m.insert(8, '7', '&');
        Layout {
            id: LayoutId(0),
            code: "us".into(),
            language: "en".into(),
            display_name: "English".into(),
            map: m,
        }
    }

    fn ru_layout() -> Layout {
        let mut m = LayoutMap::new();
        m.insert(20, 'е', 'Е');
        m.insert(18, 'у', 'У');
        m.insert(31, 'ы', 'Ы');
        m.insert(37, 'л', 'Л');
        m.insert(51, 'б', 'Б');
        m.insert(52, 'ю', 'Ю');
        m.insert(8, '7', '.');
        Layout {
            id: LayoutId(1),
            code: "ru".into(),
            language: "ru".into(),
            display_name: "Russian".into(),
            map: m,
        }
    }

    fn typed(layout: &Layout, text: &str) -> Vec<ReplacementUnit> {
        text.chars()
            .map(|ch| {
                let (code, shift) = layout.map.encode(ch).unwrap_or((57, false));
                ReplacementUnit::new(code, shift, ch)
            })
            .collect()
    }

    #[test]
    fn dictionary_coverage_is_distinct_from_a_spelling_hit() {
        let mut dicts = Dictionaries::new();
        let us = LayoutId(1);
        let gb = LayoutId(2);
        let words: Arc<dyn Lexicon> = Arc::new(HashSet::from(["example".into()]));
        dicts.insert_shared(us, words.clone());
        assert!(dicts.has_layout(us));
        assert!(!dicts.contains(us, "unknown"));
        assert!(!dicts.has_layout(gb));
        dicts.insert_shared(gb, words);
        assert!(dicts.has_layout(gb));
        assert!(dicts.contains(gb, "Example"));
    }

    #[test]
    fn short_source_words_need_their_own_boundaries() {
        let layout = en_layout();
        for (text, core, valid) in [
            ("[kt,", "kt", false),
            ("\\;br", "br", false),
            ("it.", "it", true),
            ("[it],", "it", true),
        ] {
            assert_eq!(
                plausible_source(&typed(&layout, text), core),
                valid,
                "{text}"
            );
        }
    }

    #[test]
    fn short_prefix_stops_before_a_protected_or_incompatible_word() {
        let mut us = en_layout();
        let mut ru = ru_layout();
        us.map.insert(44, 'z', 'Z');
        us.map.insert(49, 'n', 'N');
        ru.map.insert(44, 'я', 'Я');
        ru.map.insert(49, 'т', 'Т');
        let mut dicts = Dictionaries::new();
        dicts.insert(ru.id, ["я".into(), "ты".into()].into());
        let run = typed(&us, "ns  Z ");
        let convert = |rules: &WordRules| short_prefix_with_rules(&run, &us, &ru, &dicts, rules);
        let mut rules = WordRules::default();
        rules.insert("z", false, RuleAction::Use(ru.id));
        assert_eq!(convert(&rules).unwrap().text, "ты  Я ");
        rules.insert("NS", true, RuleAction::Keep);
        let suffix = convert(&rules).unwrap();
        assert_eq!(suffix.text, "Я ");
        assert_eq!(suffix.backspaces, 2);
        for action in [RuleAction::Keep, RuleAction::Use(LayoutId(3))] {
            let mut rules = WordRules::default();
            rules.insert("z", false, action);
            assert!(convert(&rules).is_none());
            let reversed = typed(&us, "Z ns ");
            let suffix = short_prefix_with_rules(&reversed, &us, &ru, &dicts, &rules).unwrap();
            assert_eq!(suffix.text, "ты ");
            assert_eq!(suffix.backspaces, 3);
        }
    }

    #[test]
    fn manual_word_replaces_only_the_visible_suffix_even_for_valid_or_unknown_words() {
        let layouts = [en_layout(), ru_layout()];
        let mut dicts = Dictionaries::new();
        dicts.insert(LayoutId(0), ["test".into()].into());
        for (input, expected) in [
            ("test Test", "Еуые"),
            ("test,Test,  ", "Еуые,  "),
            ("test TESS& ", "ЕУЫЫ. "),
        ] {
            let units = typed(&layouts[0], input);
            let plan = previous_word_plan(&units, LayoutId(0), &layouts, &dicts).unwrap();
            assert_eq!(plan.target, LayoutId(1));
            assert_eq!(plan.text, expected);
            assert_eq!(plan.backspaces, expected.chars().count());
        }
    }

    #[test]
    fn manual_word_decodes_letters_on_punctuation_keys_and_keeps_final_period() {
        let layouts = [en_layout(), ru_layout()];
        let mut dicts = Dictionaries::new();
        dicts.insert(LayoutId(1), ["люблю".into()].into());
        let units = typed(&layouts[0], "test K.,k..  ");
        let plan = previous_word_plan(&units, LayoutId(0), &layouts, &dicts).unwrap();
        assert_eq!(plan.text, "Люблю.  ");
        assert_eq!(plan.backspaces, 8);
    }

    #[test]
    fn cycle_preserves_the_original_span_case_punctuation_and_trailing_spaces() {
        let us = en_layout();
        let ru = ru_layout();
        let mut dicts = Dictionaries::new();
        dicts.insert(ru.id, ["люблю".into(), "лю".into()].into());
        for (input, expected) in [
            ("K.,k..  ", "Люблю.  "),
            ("  Tess&  K.,k.. ", "  Еуыы.  Люблю. "),
            ("k.,k.. .", "люблю. ."),
            ("Tess&  ", "Еуыы.  "),
            ("test", "еуые"),
            ("", ""),
        ] {
            let keys = typed(&us, input);
            assert_eq!(cycle_word_text(&keys, us.id, &ru, &dicts), expected);
            assert_eq!(cycle_word_text(&keys, us.id, &us, &dicts), input);
        }
    }

    #[test]
    fn manual_word_prefers_a_known_translation_then_falls_back_to_the_next_layout() {
        let mut third = en_layout();
        third.id = LayoutId(8);
        third.map.insert(20, 'z', 'Z');
        let layouts = [en_layout(), ru_layout(), third];
        let units = typed(&layouts[1], "Еуые ");
        let mut dicts = Dictionaries::new();
        let plan = previous_word_plan(&units, LayoutId(1), &layouts, &dicts).unwrap();
        assert_eq!(plan.target, LayoutId(8));
        assert_eq!(plan.text, "Zesz ");
        dicts.insert(LayoutId(0), ["test".into()].into());
        let plan = previous_word_plan(&units, LayoutId(1), &layouts, &dicts).unwrap();
        assert_eq!(plan.target, LayoutId(0));
        assert_eq!(plan.text, "Test ");
    }

    #[test]
    fn manual_word_wont_erase_through_a_control_or_without_a_word() {
        let layouts = [en_layout(), ru_layout()];
        for input in ["", " ... ", "test\n "] {
            let units = typed(&layouts[0], input);
            assert!(
                previous_word_plan(&units, LayoutId(0), &layouts, &Dictionaries::new()).is_none()
            );
        }
    }

    #[test]
    fn best_layout_for_replacement_units_preserves_unmapped_separators() {
        let mut dicts = Dictionaries::new();
        dicts.insert(LayoutId(0), ["test".into()].into());

        let layouts = [en_layout(), ru_layout()];
        let units = [
            ReplacementUnit::new(20, false, 'е'),
            ReplacementUnit::new(18, false, 'у'),
            ReplacementUnit::new(31, false, 'ы'),
            ReplacementUnit::new(20, false, 'е'),
            ReplacementUnit::new(57, false, ' '),
            ReplacementUnit::new(20, false, 'е'),
            ReplacementUnit::new(18, false, 'у'),
            ReplacementUnit::new(31, false, 'ы'),
            ReplacementUnit::new(20, false, 'е'),
        ];

        assert_eq!(
            best_layout_for_replacement_units(&units, &layouts, &dicts),
            Some(LayoutId(0))
        );
    }
}
