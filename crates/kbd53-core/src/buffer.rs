//! Segment physical strokes rather than characters from a possibly wrong
//! layout. For example, the US comma key can be the Russian letter б.

use std::time::{Duration, Instant};

use crate::event::{EventKind, KeyEvent, ModState};
use crate::layout::{is_word_char, KeyRole, KeyRoles, Layout, LayoutId};

/// Buffer parameters.
#[derive(Debug, Clone)]
pub struct BufferConfig {
    pub max_word_len: usize,
    pub min_word_len: usize,
    pub idle_reset: Duration,
}

impl Default for BufferConfig {
    fn default() -> Self {
        Self {
            max_word_len: 64,
            min_word_len: 3,
            idle_reset: Duration::from_millis(2000),
        }
    }
}

/// A completed word ready to be checked by the detector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    /// Text as it was actually typed in `layout`.
    pub text: String,
    /// Layout in which the word was typed.
    pub layout: LayoutId,
    /// Physical codes with the Shift state at each press.
    pub keystrokes: Vec<(u32, bool)>,
    /// What closed the word (useful for logs and decisions).
    pub terminator: Terminator,
    /// A separator can render differently in the target layout, e.g.
    /// Shift+7 produces `&` in US and `.` in ru+mac.
    pub terminator_stroke: Option<(u32, bool)>,
}

impl Word {
    /// Recover the visible separator in the selected layout. Some maps
    /// omit the space key, so an unmapped separator keeps its original glyph.
    #[must_use]
    pub fn separator_in(&self, layout: &Layout) -> Option<char> {
        let (Terminator::Whitespace(ch) | Terminator::Punctuation(ch)) = self.terminator else {
            return None;
        };
        let mapped = self
            .terminator_stroke
            .and_then(|(code, shift)| layout.map.decode(code, shift))
            .unwrap_or(ch);
        Some(separator_char(ch, mapped))
    }
}

// On ru+mac Shift+7 ends a sentence. Keep that period when switching
// to US, but translate the same stroke from US '&' to ru+mac '.'.
pub(crate) fn separator_char(visible: char, mapped: char) -> char {
    let punctuation = |c| matches!(c, ',' | '.' | '!' | '?' | ':' | ';');
    if is_word_char(mapped) || (punctuation(visible) && !punctuation(mapped)) {
        visible
    } else {
        mapped
    }
}

/// What closed the word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminator {
    /// A visible separator is erased and re-inserted with the word.
    Whitespace(char),
    Punctuation(char),
    CommandModifier,
    /// This is a prefix of a longer token. It must not be auto-corrected.
    MaxLength,
    /// Enter, Backspace, arrows, function keys or unmapped keys.
    NonText,
}

/// Accumulate one editable word. After an interrupted or oversized run,
/// do not treat its remaining suffix as a fresh word.
#[derive(Debug)]
pub struct KeystrokeBuffer {
    cfg: BufferConfig,
    roles: KeyRoles,
    chars: String,
    keystrokes: Vec<(u32, bool)>,
    layout: Option<LayoutId>,
    last_event_at: Option<Instant>,
    discarding: bool,
}

impl KeystrokeBuffer {
    /// Build `roles` from the same layouts used for decoding input.
    #[must_use]
    pub fn new(cfg: BufferConfig, roles: KeyRoles) -> Self {
        Self {
            cfg,
            roles,
            chars: String::new(),
            keystrokes: Vec::new(),
            layout: None,
            last_event_at: None,
            discarding: false,
        }
    }

    /// Forget all input on a focus, mode or layout change.
    pub fn reset(&mut self) {
        self.chars.clear();
        self.keystrokes.clear();
        self.layout = None;
        self.last_event_at = None;
        self.discarding = false;
    }

    /// Keep a one-character correction inside a recently typed word.
    /// A deletion across a separator has no known start and cannot be replayed.
    pub fn backspace(&mut self, time: Instant) -> bool {
        if self.discarding
            || self
                .last_event_at
                .is_none_or(|last| time.saturating_duration_since(last) > self.cfg.idle_reset)
            || self.chars.pop().is_none()
        {
            return false;
        }
        self.keystrokes.pop();
        if self.keystrokes.is_empty() {
            self.reset();
        } else {
            self.last_event_at = Some(time);
        }
        true
    }

    /// Use after an edit left part of a word in front of the caret.
    pub fn discard_until_space(&mut self) {
        self.reset();
        self.discarding = true;
    }

    /// There is no reliable word boundary at the start of new input.
    #[must_use]
    pub fn is_discarding(&self) -> bool {
        self.discarding
    }

    /// Emit one word when a press closes it. Releases have no text effect.
    pub fn push(&mut self, ev: &KeyEvent) -> Option<Word> {
        if ev.kind == EventKind::Release {
            return None;
        }
        if ev.modifiers.has_command() {
            return self.flush(Terminator::CommandModifier, None);
        }

        if self.layout.is_some_and(|prev| prev != ev.layout) {
            self.reset();
        }
        if self
            .last_event_at
            .is_some_and(|last| ev.timestamp.saturating_duration_since(last) > self.cfg.idle_reset)
        {
            self.discard_until_space();
        }

        let shift = ev.modifiers.contains(ModState::SHIFT);
        let role = self.roles.role(ev.raw_code, shift);
        // Only a visible separator can be removed and re-inserted safely.
        let Some(ch) = ev.text else {
            return self.flush(Terminator::NonText, None);
        };
        if role == KeyRole::NonText {
            return self.flush(Terminator::NonText, None);
        }
        // The focused application may handle repeats at a different rate.
        if ev.kind == EventKind::Repeat && !ch.is_whitespace() {
            self.discard_until_space();
            return None;
        }
        if self.discarding {
            if ch.is_whitespace() {
                self.reset();
            }
            return None;
        }

        let stroke = (ev.raw_code, shift);
        if role == KeyRole::Separator {
            if ch.is_whitespace() {
                return self.flush(Terminator::Whitespace(ch), Some(stroke));
            }
            let word = self.flush(Terminator::Punctuation(ch), Some(stroke));
            // Prevent the final component of a URL, email, identifier or
            // shell token from being treated as an independent word.
            self.discarding = !matches!(
                ch,
                ',' | '.' | '!' | '?' | ':' | ';' | '(' | ')' | '"' | '\''
            );
            return word;
        }

        if self.keystrokes.len() >= self.cfg.max_word_len {
            let word = self.flush(Terminator::MaxLength, None);
            self.discarding = true;
            return word;
        }
        self.chars.push(ch);
        self.keystrokes.push(stroke);
        self.layout = Some(ev.layout);
        self.last_event_at = Some(ev.timestamp);
        None
    }

    fn flush(
        &mut self,
        terminator: Terminator,
        terminator_stroke: Option<(u32, bool)>,
    ) -> Option<Word> {
        if self.chars.is_empty() || self.keystrokes.len() < self.cfg.min_word_len {
            self.reset();
            return None;
        }
        self.last_event_at = None;
        Some(Word {
            text: std::mem::take(&mut self.chars),
            layout: self.layout.take()?,
            keystrokes: std::mem::take(&mut self.keystrokes),
            terminator,
            terminator_stroke,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Layout, LayoutMap};
    use std::time::Duration;

    fn ev(layout: u32, code: u32, ch: Option<char>, mods: ModState, ts: Instant) -> KeyEvent {
        KeyEvent {
            raw_code: code,
            layout: LayoutId(layout),
            modifiers: mods,
            kind: EventKind::Press,
            text: ch,
            timestamp: ts,
        }
    }

    fn t0() -> Instant {
        Instant::now()
    }

    /// `us` + `ru` shaped fixture. Deliberately includes keys that are
    /// punctuation in one layout and letters in the other — without them a
    /// green suite proves nothing about segmentation, which is how the
    /// "wrong layout shreds the word" defect survived for so long.
    ///
    /// | code | us    | ru    | role      |
    /// |------|-------|-------|-----------|
    /// | 16-20, 24, 30, 31, 46, 48 | letters | letters | Text |
    /// | 51   | `,`   | `б`   | Text      |
    /// | 39   | `;`   | `ж`   | Text      |
    /// | 53   | `/`   | `/`   | Separator |
    /// | 57   | space | space | Separator |
    /// | 86   | —     | `]`   | Separator, unmapped under `us` |
    fn roles() -> KeyRoles {
        let letters = [
            (16, 'h', 'й'),
            (17, 'e', 'ц'),
            (18, 'y', 'у'),
            (19, 'i', 'к'),
            (20, 't', 'е'),
            (24, 'o', 'щ'),
            (30, 'a', 'ф'),
            (31, 's', 'ы'),
            (46, 'c', 'с'),
            (48, 'b', 'и'),
        ];
        let mut us = LayoutMap::new();
        let mut ru = LayoutMap::new();
        for (code, lat, cyr) in letters {
            us.insert(code, lat, lat.to_ascii_uppercase());
            ru.insert(code, cyr, cyr.to_uppercase().next().unwrap());
        }
        us.insert(51, ',', '<');
        ru.insert(51, 'б', 'Б');
        us.insert(39, ';', ':');
        ru.insert(39, 'ж', 'Ж');
        for m in [&mut us, &mut ru] {
            m.insert(53, '/', '?');
            m.insert(57, ' ', ' ');
        }
        ru.insert(86, ']', '[');

        KeyRoles::from_layouts(&[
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
        ])
    }

    fn buffer(cfg: BufferConfig) -> KeystrokeBuffer {
        KeystrokeBuffer::new(cfg, roles())
    }

    #[test]
    fn accumulates_until_space() {
        let mut b = buffer(BufferConfig::default());
        let t = t0();
        assert!(b
            .push(&ev(0, 16, Some('h'), ModState::empty(), t))
            .is_none());
        assert!(b
            .push(&ev(0, 17, Some('e'), ModState::empty(), t))
            .is_none());
        assert!(b
            .push(&ev(0, 18, Some('y'), ModState::empty(), t))
            .is_none());
        let w = b
            .push(&ev(0, 57, Some(' '), ModState::empty(), t))
            .expect("word should flush on space");
        assert_eq!(w.text, "hey");
        assert_eq!(w.layout, LayoutId(0));
        assert!(matches!(w.terminator, Terminator::Whitespace(' ')));
        assert_eq!(w.keystrokes.len(), 3);
    }

    #[test]
    fn drops_word_below_min_len() {
        let mut b = buffer(BufferConfig {
            min_word_len: 3,
            ..Default::default()
        });
        let t = t0();
        assert!(b
            .push(&ev(0, 16, Some('h'), ModState::empty(), t))
            .is_none());
        assert!(b
            .push(&ev(0, 17, Some('i'), ModState::empty(), t))
            .is_none());
        let w = b.push(&ev(0, 57, Some(' '), ModState::empty(), t));
        assert!(
            w.is_none(),
            "words shorter than min_word_len must be dropped"
        );
    }

    #[test]
    fn punctuation_that_is_punctuation_everywhere_terminates() {
        let mut b = buffer(BufferConfig::default());
        let t = t0();
        for (c, code) in [('e', 17), ('o', 24), ('e', 17)] {
            b.push(&ev(0, code, Some(c), ModState::empty(), t));
        }
        // KEY_SLASH is `/` under both `us` and `ru`, so cutting there means
        // the same thing whichever layout is active.
        let w = b.push(&ev(0, 53, Some('/'), ModState::empty(), t)).unwrap();
        assert_eq!(w.text, "eoe");
        assert!(matches!(w.terminator, Terminator::Punctuation('/')));
    }

    #[test]
    fn punctuation_that_is_a_letter_in_another_layout_does_not_terminate() {
        // The regression that made a third of all Russian words
        // uncorrectable. KEY_COMMA renders as `,` under `us` but as the
        // letter `б` under `ru`, so a Russian word typed while `us` is
        // active must keep accumulating across it — otherwise `обмолотый`
        // (`j,vjkjnsq`) is cut into `j` + `vjkjnsq` and only the tail gets
        // converted, leaving `j,обмолотый`-shaped hybrids on screen.
        let mut b = buffer(BufferConfig::default());
        let t = t0();
        for (c, code) in [('o', 24), (',', 51), ('c', 46), ('a', 30), ('t', 20)] {
            assert!(
                b.push(&ev(0, code, Some(c), ModState::empty(), t))
                    .is_none(),
                "code {code} must not close the word"
            );
        }
        let w = b
            .push(&ev(0, 57, Some(' '), ModState::empty(), t))
            .expect("space closes the word");
        assert_eq!(w.text, "o,cat");
        assert_eq!(
            w.keystrokes,
            vec![
                (24, false),
                (51, false),
                (46, false),
                (30, false),
                (20, false)
            ]
        );
        assert!(matches!(w.terminator, Terminator::Whitespace(' ')));
    }

    #[test]
    fn shifted_punctuation_still_terminates_when_all_layouts_agree() {
        // `;` under `us` is the letter `ж` under `ru`, so KEY_SEMICOLON is
        // word material — but it stays word material with shift too.
        let mut b = buffer(BufferConfig::default());
        let t = t0();
        for (c, code) in [('a', 30), ('b', 48), ('c', 46)] {
            b.push(&ev(0, code, Some(c), ModState::empty(), t));
        }
        assert!(b.push(&ev(0, 39, Some(':'), ModState::SHIFT, t)).is_none());
        let w = b
            .push(&ev(0, 57, Some(' '), ModState::empty(), t))
            .expect("space closes the word");
        assert_eq!(w.text, "abc:");
    }

    #[test]
    fn unmapped_key_terminates_as_non_text() {
        let mut b = buffer(BufferConfig::default());
        let t = t0();
        for (c, code) in [('a', 30), ('b', 48), ('c', 46)] {
            b.push(&ev(0, code, Some(c), ModState::empty(), t));
        }
        // KEY_ENTER: no layout maps it.
        let w = b.push(&ev(0, 28, None, ModState::empty(), t)).unwrap();
        assert_eq!(w.text, "abc");
        assert!(matches!(w.terminator, Terminator::NonText));
    }

    #[test]
    fn key_mapped_only_in_another_layout_terminates_as_non_text() {
        // KEY_102ND exists under `ru` but not under `us`. Typed while `us`
        // is active we cannot know what reached the screen, so the run
        // stops being safe to rewrite.
        let mut b = buffer(BufferConfig::default());
        let t = t0();
        for (c, code) in [('a', 30), ('b', 48), ('c', 46)] {
            b.push(&ev(0, code, Some(c), ModState::empty(), t));
        }
        let w = b.push(&ev(0, 86, None, ModState::empty(), t)).unwrap();
        assert_eq!(w.text, "abc");
        assert!(matches!(w.terminator, Terminator::NonText));
    }

    #[test]
    fn command_modifier_resets_buffer_with_word() {
        let mut b = buffer(BufferConfig::default());
        let t = t0();
        for (c, code) in [('a', 30), ('b', 48), ('c', 46)] {
            b.push(&ev(0, code, Some(c), ModState::empty(), t));
        }
        // Ctrl+S — closes the word as CommandModifier.
        let w = b
            .push(&ev(0, 31, Some('s'), ModState::CTRL, t))
            .expect("flush on shortcut");
        assert_eq!(w.text, "abc");
        assert!(matches!(w.terminator, Terminator::CommandModifier));
    }

    #[test]
    fn layout_change_resets_silently() {
        let mut b = buffer(BufferConfig::default());
        let t = t0();
        b.push(&ev(0, 16, Some('h'), ModState::empty(), t));
        b.push(&ev(0, 17, Some('i'), ModState::empty(), t));
        // An event arrived in a different layout — drop the in-flight word.
        let w = b.push(&ev(1, 18, Some('у'), ModState::empty(), t));
        assert!(w.is_none());
        // A new word accumulates afterwards.
        b.push(&ev(1, 19, Some('к'), ModState::empty(), t));
        b.push(&ev(1, 20, Some('а'), ModState::empty(), t));
        let w = b.push(&ev(1, 57, Some(' '), ModState::empty(), t)).unwrap();
        assert_eq!(w.text, "ука");
        assert_eq!(w.layout, LayoutId(1));
    }

    #[test]
    fn idle_timeout_drops_short_remainder() {
        let cfg = BufferConfig {
            idle_reset: Duration::from_millis(50),
            min_word_len: 3,
            ..Default::default()
        };
        let mut b = buffer(cfg);
        let t = t0();
        b.push(&ev(0, 16, Some('h'), ModState::empty(), t));
        b.push(&ev(0, 17, Some('e'), ModState::empty(), t));
        let later = t + Duration::from_millis(500);
        b.push(&ev(0, 18, Some('l'), ModState::empty(), later));
        b.push(&ev(0, 19, Some('o'), ModState::empty(), later));
        // Two characters after the reset — space drops them as
        // sub-min-len.
        let w = b.push(&ev(0, 57, Some(' '), ModState::empty(), later));
        assert!(w.is_none());
    }

    #[test]
    fn max_length_terminates() {
        let cfg = BufferConfig {
            max_word_len: 4,
            min_word_len: 1,
            ..Default::default()
        };
        let mut b = buffer(cfg);
        let t = t0();
        b.push(&ev(0, 16, Some('a'), ModState::empty(), t));
        b.push(&ev(0, 17, Some('a'), ModState::empty(), t));
        b.push(&ev(0, 18, Some('a'), ModState::empty(), t));
        assert!(b
            .push(&ev(0, 19, Some('a'), ModState::empty(), t))
            .is_none());
        let w = b.push(&ev(0, 20, Some('t'), ModState::empty(), t)).unwrap();
        assert_eq!(w.text, "aaaa");
        assert!(matches!(w.terminator, Terminator::MaxLength));
        assert!(b.is_discarding());
        // A suffix after overflow must not be converted on its own.
        b.push(&ev(0, 20, Some('t'), ModState::empty(), t));
        assert!(b
            .push(&ev(0, 57, Some(' '), ModState::empty(), t))
            .is_none());
        assert!(!b.is_discarding());
        for _ in 0..4 {
            b.push(&ev(0, 30, Some('a'), ModState::empty(), t));
        }
        let exact = b.push(&ev(0, 57, Some(' '), ModState::empty(), t)).unwrap();
        assert_eq!(exact.text, "aaaa");
        assert_eq!(exact.terminator, Terminator::Whitespace(' '));
    }

    #[test]
    fn edits_and_repeats_suppress_one_token_only() {
        let mut b = buffer(BufferConfig::default());
        let letter = ev(0, 30, Some('a'), ModState::empty(), t0());
        let space = ev(0, 57, Some(' '), ModState::empty(), t0());
        let mut repeated = letter.clone();
        repeated.kind = EventKind::Repeat;
        for interrupted in [Some(repeated), None] {
            b.push(&letter);
            if let Some(repeated) = interrupted {
                b.push(&repeated);
            } else {
                b.discard_until_space(); // Backspace
            }
            for _ in 0..3 {
                b.push(&letter);
            }
            assert!(b.push(&space).is_none());
            for _ in 0..3 {
                b.push(&letter);
            }
            assert_eq!(b.push(&space).unwrap().text, "aaa");
        }
    }

    #[test]
    fn release_events_ignored() {
        let mut b = buffer(BufferConfig::default());
        let t = t0();
        let mut release = ev(0, 16, Some('h'), ModState::empty(), t);
        release.kind = EventKind::Release;
        assert!(b.push(&release).is_none());
    }
}
