//! Keyboard layout and conversion between layouts.
//!
//! `LayoutId` is a process-stable layout identifier. `LayoutMap` is the
//! per-layout `raw_code → char` table, plus a helper to retype a word in
//! a different layout without re-emitting events.

use std::collections::{BTreeMap, HashMap};

/// Process-stable layout identifier.
///
/// The platform layer assigns a `LayoutId` to each entry in the system
/// list of layouts. Semantics: "index in `org.gnome.desktop.input-sources
/// sources`" on Linux/GNOME, "index in the TIS list" on macOS. The number
/// itself does not carry meaning — the lookup is owned by the
/// orchestrator-level layout registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayoutId(pub u32);

/// Description of a layout.
///
/// - `code` is the XKB-side identifier of the keyboard layout
///   (`us`, `ru`, `de`, possibly with a variant suffix). Keyboards of
///   different countries can produce text in the same language.
/// - `language` is the ISO-639-1 code of the language people type in
///   that layout (`en` for `us`/`gb`, `ru` for `ru*`, `de` for `de*`).
///   Dictionaries are keyed on this; the platform picks the right
///   language when it builds the layout.
/// - `display_name` is human-readable for UI/log purposes.
/// - `map` is the `raw_code → char` translation table.
#[derive(Debug, Clone)]
pub struct Layout {
    pub id: LayoutId,
    pub code: String,
    pub language: String,
    pub display_name: String,
    pub map: LayoutMap,
}

/// The two physical Shift states are independent. For example, on US
/// international, 6 prints a digit but Shift+6 starts composition.
#[derive(Debug, Clone, Default)]
pub struct LayoutMap {
    by_code: BTreeMap<u32, [Option<char>; 2]>,
}

impl LayoutMap {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set both printable levels for a key.
    pub fn insert(&mut self, raw_code: u32, lower: char, upper: char) {
        self.insert_levels(raw_code, Some(lower), Some(upper));
    }

    /// Replace the key's levels. Dead keys and non-text levels use `None`.
    pub fn insert_levels(&mut self, raw_code: u32, plain: Option<char>, shifted: Option<char>) {
        if plain.is_none() && shifted.is_none() {
            self.by_code.remove(&raw_code);
        } else {
            self.by_code.insert(raw_code, [plain, shifted]);
        }
    }

    /// Decode the character for `raw_code` taking shift into account.
    #[must_use]
    pub fn decode(&self, raw_code: u32, shift: bool) -> Option<char> {
        self.by_code.get(&raw_code)?[usize::from(shift)]
    }

    /// Pick the first matching key, preferring the main typing block
    /// over aliases such as the extra ISO key at code 86.
    #[must_use]
    pub fn encode(&self, ch: char) -> Option<(u32, bool)> {
        self.by_code.iter().find_map(|(&code, levels)| {
            let level = levels.iter().position(|&value| value == Some(ch))?;
            Some((code, level == 1))
        })
    }

    /// Iterate every `raw_code` this layout maps.
    pub fn codes(&self) -> impl Iterator<Item = u32> + '_ {
        self.by_code.keys().copied()
    }
}

/// What a physical key means for word segmentation.
///
/// The decision is taken across *every* installed layout, because the
/// buffer must not depend on which layout happens to be active: in the
/// scenario kbd53 exists for, the active layout is the wrong one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRole {
    /// At least one installed layout turns this key into a letter or a
    /// digit, so it can be part of a word — it must never end one.
    /// `KEY_DOT` is `.` under `us` but the letter `ю` under `ru+mac`;
    /// treating it as a boundary shreds every Russian word containing
    /// `ю` that was typed while `us` was active.
    Text,
    /// Every installed layout that maps this key produces whitespace or
    /// punctuation. Ending a word here means the same thing in all
    /// layouts, so it is safe.
    Separator,
    /// No installed layout maps this key: Enter, Tab, Backspace,
    /// arrows, function keys.
    NonText,
}

/// `raw_code + shift → KeyRole`, resolved over all installed layouts.
///
/// `Text` wins over `Separator`: one layout treating the key as a letter
/// is enough to make cutting the word there unsafe.
#[derive(Debug, Clone, Default)]
pub struct KeyRoles {
    /// Keyed on `(raw_code, shift)` — `KEY_1` is the digit `1` on its
    /// own but the punctuation `!` with shift.
    roles: HashMap<(u32, bool), KeyRole>,
}

impl KeyRoles {
    /// Classify every key of every installed layout.
    #[must_use]
    pub fn from_layouts(layouts: &[Layout]) -> Self {
        let mut roles: HashMap<(u32, bool), KeyRole> = HashMap::new();
        for layout in layouts {
            for code in layout.map.codes() {
                for shift in [false, true] {
                    let Some(ch) = layout.map.decode(code, shift) else {
                        continue;
                    };
                    let role = if is_word_char(ch) {
                        KeyRole::Text
                    } else {
                        KeyRole::Separator
                    };
                    let slot = roles.entry((code, shift)).or_insert(role);
                    if role == KeyRole::Text {
                        *slot = KeyRole::Text;
                    }
                }
            }
        }
        Self { roles }
    }

    /// Role of a key. Unknown keys are `NonText`: nothing visible reaches
    /// the screen, so the word cannot be continued across them.
    #[must_use]
    pub(crate) fn role(&self, raw_code: u32, shift: bool) -> KeyRole {
        self.roles
            .get(&(raw_code, shift))
            .copied()
            .unwrap_or(KeyRole::NonText)
    }
}

/// Whether a character can be part of a word.
///
/// Used both to classify keys and to trim the convertible core out of a
/// typed run; the two must agree or the trimmed core would not line up
/// with the segmentation.
#[must_use]
pub(crate) fn is_word_char(ch: char) -> bool {
    ch.is_alphabetic() || ch.is_numeric()
}

/// Translate a word that was typed in `from_layout` (as a sequence of
/// raw codes) into text in `to_layout`. Returns `None` if at least one
/// code has no counterpart in the target layout.
#[must_use]
pub fn retype_word(
    keystrokes: &[(u32, bool)], // (raw_code, shift_at_press_time)
    to_layout: &LayoutMap,
) -> Option<String> {
    let mut out = String::with_capacity(keystrokes.len());
    for &(code, shift) in keystrokes {
        out.push(to_layout.decode(code, shift)?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en_map() -> LayoutMap {
        let mut m = LayoutMap::new();
        // KEY_Q=16 KEY_W=17 KEY_E=18 KEY_R=19 KEY_T=20 KEY_Y=21
        m.insert(16, 'q', 'Q');
        m.insert(17, 'w', 'W');
        m.insert(18, 'e', 'E');
        m.insert(19, 'r', 'R');
        m.insert(20, 't', 'T');
        m.insert(21, 'y', 'Y');
        m
    }

    fn ru_map() -> LayoutMap {
        let mut m = LayoutMap::new();
        m.insert(16, 'й', 'Й');
        m.insert(17, 'ц', 'Ц');
        m.insert(18, 'у', 'У');
        m.insert(19, 'к', 'К');
        m.insert(20, 'е', 'Е');
        m.insert(21, 'н', 'Н');
        m
    }

    #[test]
    fn decode_with_shift() {
        let en = en_map();
        assert_eq!(en.decode(16, false), Some('q'));
        assert_eq!(en.decode(16, true), Some('Q'));
        assert_eq!(en.decode(99, false), None);
    }

    #[test]
    fn a_dead_shift_level_does_not_remove_the_plain_key() {
        let mut map = en_map();
        map.insert_levels(16, Some('q'), None);
        assert_eq!(map.encode('q'), Some((16, false)));
        assert_eq!(map.decode(16, true), None);
        map.insert_levels(16, None, Some('Q'));
        assert_eq!(map.decode(16, true), Some('Q'));
        assert_eq!(map.decode(16, false), None);
        map.insert_levels(16, None, None);
        assert!(!map.codes().any(|code| code == 16));
    }

    #[test]
    fn encode_finds_shift_requirement() {
        let en = en_map();
        assert_eq!(en.encode('q'), Some((16, false)));
        assert_eq!(en.encode('Q'), Some((16, true)));
        assert_eq!(en.encode('z'), None);
    }

    #[test]
    fn overriding_one_alias_keeps_the_other_replayable() {
        let mut map = LayoutMap::new();
        map.insert(53, '/', '?');
        map.insert(86, '/', '|');
        map.insert(86, ']', '[');
        assert_eq!(map.encode('/'), Some((53, false)));
        assert_eq!(map.encode('|'), None);
        assert_eq!(map.encode('['), Some((86, true)));
        map.insert(53, ' ', ' ');
        assert_eq!(map.encode(' '), Some((53, false)));
        assert_eq!(map.encode('/'), None);
    }

    /// `us` + `ru+mac` shaped fixture: the keys that expose the defect are
    /// punctuation in one layout and letters in the other.
    fn poison_layouts() -> Vec<Layout> {
        let mut us = en_map();
        us.insert(52, '.', '>'); // KEY_DOT
        us.insert(51, ',', '<'); // KEY_COMMA
        us.insert(53, '/', '?'); // KEY_SLASH — punctuation in both
        us.insert(2, '1', '!'); // KEY_1 — digit alone, punctuation shifted
        us.insert(57, ' ', ' ');

        let mut ru = ru_map();
        ru.insert(52, 'ю', 'Ю');
        ru.insert(51, 'б', 'Б');
        ru.insert(53, '/', '?');
        ru.insert(2, '1', '!');
        ru.insert(57, ' ', ' ');

        vec![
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

    #[test]
    fn key_role_lets_one_layout_veto_a_word_boundary() {
        let roles = KeyRoles::from_layouts(&poison_layouts());

        // Punctuation under `us`, a letter under `ru+mac` — must not cut.
        assert_eq!(roles.role(52, false), KeyRole::Text);
        assert_eq!(roles.role(52, true), KeyRole::Text);
        assert_eq!(roles.role(51, false), KeyRole::Text);

        // Punctuation everywhere — safe to cut.
        assert_eq!(roles.role(53, false), KeyRole::Separator);
        assert_eq!(roles.role(57, false), KeyRole::Separator);

        // A digit is word material; its shifted `!` is not.
        assert_eq!(roles.role(2, false), KeyRole::Text);
        assert_eq!(roles.role(2, true), KeyRole::Separator);

        // Unmapped anywhere: Enter, Backspace, arrows.
        assert_eq!(roles.role(28, false), KeyRole::NonText);
        assert_eq!(roles.role(14, false), KeyRole::NonText);
    }

    #[test]
    fn empty_key_roles_classify_everything_as_non_text() {
        let roles = KeyRoles::default();
        assert_eq!(roles.role(16, false), KeyRole::NonText);
    }

    #[test]
    fn word_chars_cover_letters_and_digits_only() {
        assert!(is_word_char('a'));
        assert!(is_word_char('я'));
        assert!(is_word_char('7'));
        assert!(!is_word_char('.'));
        assert!(!is_word_char(' '));
        assert!(!is_word_char('-'));
    }

    #[test]
    fn retype_ru_to_en_word() {
        let ru = ru_map();
        let en = en_map();
        // User wanted "qwer" but was in RU and produced "йцук".
        let typed_in_ru = "йцук";
        let strokes: Vec<_> = typed_in_ru.chars().map(|c| ru.encode(c).unwrap()).collect();
        let retyped = retype_word(&strokes, &en).unwrap();
        assert_eq!(retyped, "qwer");
    }
}
