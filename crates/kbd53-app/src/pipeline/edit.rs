//! Automatic correction, manual conversion and undo share one guarded edit path.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use kbd53_core::buffer::Terminator;
use kbd53_core::rules::{
    best_layout_for_replacement_units, cycle_word_text, cycle_word_units, previous_word_plan,
    russian_short_prefix, sentence_plan, short_prefix_with_rules,
};
use kbd53_core::{LayoutId, ReplacementUnit, Word};
use kbd53_i18n::text;
use kbd53_platform::window::{Focus, Selection};
use kbd53_platform::{InputInjector, PlatformError};

use super::{find_layout, sync_layout_context, OrchState, RunStart};

pub(super) struct Undo {
    pub(super) when: Instant,
    layout: LayoutId,
    // Two layouts may render exactly the same word. Undo just the switch then.
    replacement: Option<RestoreText>,
    // Populated only for a single-word automatic rewrite with offers enabled.
    automatic: Option<(LayoutId, String)>,
}

struct RestoreText {
    // When auto-correction restores the keyboard layout, the visible word
    // still belongs to the layout used to type it.
    layout: LayoutId,
    original: String,
    corrected_len: u32,
}

/// The visible word can outlive a sentence or a layout change. Keep the
/// physical keys fixed even when a step in the cycle produces punctuation.
pub(super) struct LastWord {
    keys: Vec<ReplacementUnit>,
    source: LayoutId,
    shown: LayoutId,
    visible: String,
}

impl Undo {
    fn layout_only(layout: LayoutId) -> Self {
        Self {
            when: Instant::now(),
            layout,
            automatic: None,
            replacement: None,
        }
    }

    fn new(layout: LayoutId, text_layout: LayoutId, original: String, text: &str) -> Self {
        Self {
            replacement: (original != text).then(|| RestoreText {
                layout: text_layout,
                original,
                corrected_len: text.chars().count() as u32,
            }),
            ..Self::layout_only(layout)
        }
    }

    pub(super) fn phrase_expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.when) > super::SENTENCE_IDLE
            && self
                .replacement
                .as_ref()
                .is_some_and(|text| text.original.trim_end().contains(char::is_whitespace))
    }
}

fn unavailable(reason: &str) -> PlatformError {
    PlatformError::Unavailable(reason.into())
}

fn check_caret(state: &mut OrchState, expected: Option<LayoutId>) -> Result<(), PlatformError> {
    if state.refresh_context()?
        || state.blocked()
        || state.caps_interrupted
        || !state.session_changes.is_empty()
    {
        return Err(unavailable(text::edit_blocked()));
    }
    if expected.is_some_and(|id| id != state.current_layout) {
        return Err(unavailable(text::input_layout_changed()));
    }
    // A word typed before a physical toggle has an independent source.
    // Confirm where the keyboard ended up before planning another switch.
    if expected.is_none()
        && state.last_toggle.is_some()
        && (state.last_word.is_some() || state.undo.is_some())
    {
        confirm_layout(state, state.current_layout)?;
    }
    if !state.held.is_empty() {
        return Err(unavailable(text::edit_more_input()));
    }
    if state.latest.load(Ordering::Acquire) != state.processed {
        return Err(PlatformError::InputQueued);
    }
    Ok(())
}

pub(super) fn confirm_layout(state: &mut OrchState, target: LayoutId) -> Result<(), PlatformError> {
    let budget = Duration::from_millis(state.cfg.detection.switch_settle_ms);
    let window = state.layout_ctl.confirmation_window();
    let start = Instant::now();
    let mut matched = None;
    loop {
        let current = state.layout_ctl.current();
        if matches!(current, Ok(id) if id == target) {
            let now = Instant::now();
            if now.duration_since(*matched.get_or_insert(now)) >= window {
                state.last_toggle = None;
                return Ok(());
            }
        } else {
            // A transient match in a burst of physical switches is not
            // evidence that the final layout has reached the text field.
            matched = None;
        }
        let remaining = (budget + window).saturating_sub(start.elapsed());
        if remaining.is_zero() {
            current?;
            return Err(unavailable(text::edit_unconfirmed()));
        }
        std::thread::sleep(Duration::from_millis(4).min(remaining));
    }
}

/// A layout request is not an acknowledgement. Update our decoder and
/// injector together only when the desktop has actually changed groups.
pub(super) fn switch(state: &mut OrchState, target: LayoutId) -> Result<(), PlatformError> {
    find_layout(&state.layouts, target)?;
    state.check_layouts()?;
    check_caret(state, Some(state.current_layout))?;
    let request = target != state.current_layout;
    if !request && state.last_toggle.is_none() {
        return Ok(());
    }

    if request {
        state
            .layout_ctl
            .switch_to(target, state.focus.token, state.injector.as_mut())?;
    }
    confirm_layout(state, target)?;
    sync_layout_context(state, target);
    state.statistics.switches_done += u64::from(request);
    Ok(())
}

pub(super) enum EditRange<'a> {
    Previous(u32),
    Selected(&'a Selection),
}

// An asynchronous Unicode commit can overtake a direct key such as Backspace
// or Space. Count the same transitions that delivery will actually split.
fn unicode_starts(text: &str, mut direct: bool) -> impl Iterator<Item = usize> + '_ {
    text.char_indices().filter_map(move |(index, ch)| {
        let starts = direct && !ch.is_ascii();
        direct = ch.is_ascii();
        starts.then_some(index)
    })
}

fn fits_delivery(text: &str, delay: Duration, erase: Duration) -> bool {
    // Include a leading Backspace even for a selection. The same text
    // must also fit when cycling back with the caret after the phrase.
    let pauses = unicode_starts(text, true).count() as u32;
    delay.saturating_mul(pauses).saturating_add(erase) <= super::EDIT_DEADLINE
}

pub(super) fn guarded_edit(
    state: &mut OrchState,
    target: LayoutId,
    range: EditRange<'_>,
    text: &str,
    undo_text: &str,
) -> Result<(), PlatformError> {
    if text.is_empty() || matches!(range, EditRange::Previous(0)) {
        return Err(unavailable(text::empty_correction()));
    }
    let delay = prepare(state, target, text, undo_text)?;
    commit(state, target, range, text, undo_text, delay)
}

fn prepare(
    state: &OrchState,
    target: LayoutId,
    text: &str,
    undo_text: &str,
) -> Result<Duration, PlatformError> {
    let layout = find_layout(&state.layouts, target)?;
    state.injector.validate_text(layout, text)?;
    if text.is_ascii() && undo_text.is_ascii() {
        Ok(Duration::ZERO)
    } else {
        state.window.commit_delay()
    }
}

fn commit(
    state: &mut OrchState,
    target: LayoutId,
    range: EditRange<'_>,
    text: &str,
    undo_text: &str,
    commit_delay: Duration,
) -> Result<(), PlatformError> {
    if !commit_delay.is_zero() {
        let count = match range {
            EditRange::Previous(count) => count,
            EditRange::Selected(selection) => selection.text.chars().count() as u32,
        };
        let erase = state.injector.erase_delay(count);
        let erase_on_undo = state.injector.erase_delay(text.chars().count() as u32);
        if !fits_delivery(text, commit_delay, erase)
            || !fits_delivery(undo_text, commit_delay, erase_on_undo)
        {
            state.clear_history();
            return Err(PlatformError::Unsupported(
                state.hint("shorter-selection", text::panel_hint_shorter_selection()),
            ));
        }
    }
    let original_layout = state.current_layout;
    switch(state, target)?;
    // Platform map validation can involve several desktop calls. Recheck
    // the field and the selected range after these calls have completed.
    state.check_layouts()?;
    let focus_events = state.focus_events.load(Ordering::Acquire);
    check_caret(state, Some(target))?;

    let count = match range {
        EditRange::Previous(count) => count,
        EditRange::Selected(expected) => {
            // A source switch can commit an IME or collapse a highlight.
            // Recheck the range, its entire contents and the input queue.
            let gesture = state
                .selection_gesture
                .ok_or_else(|| unavailable(text::edit_selection_lost()))?;
            let current = state.window.selection(&state.focus, gesture);
            if !matches!(&current, Ok(Some(selection)) if selection == expected) {
                // A failed range check must not leave the keyboard switched
                // when focus and physical input are still unchanged.
                if original_layout != target {
                    if let Err(error) = switch(state, original_layout) {
                        tracing::warn!(%error, "could not restore the keyboard after a selection change");
                    }
                }
                return Err(current
                    .err()
                    .unwrap_or_else(|| unavailable(text::edit_selection_changed())));
            }
            check_caret(state, Some(target))?;
            0
        }
    };
    state.clear_history();
    // A replacement can span multiple writes. If a click or another
    // key arrives, don't send the rest to a potentially different field.
    let check_input = || {
        if !state.session_changes.is_empty()
            || state.focus_events.load(Ordering::Acquire) != focus_events
        {
            return Err(unavailable(text::input_context_changed()));
        }
        if state.latest.load(Ordering::Acquire) != state.processed {
            return Err(unavailable(text::edit_more_input()));
        }
        Ok(())
    };
    check_input()?;
    let delivery = deliver_text(
        state.injector.as_mut(),
        count,
        text,
        commit_delay,
        &check_input,
        || {
            let (field, source) = state.window.context()?;
            if field != state.focus {
                return Err(unavailable(text::input_context_changed()));
            }
            let same_layout = match source {
                Some(code) => crate::sources::target_layout(&state.layouts, &code)
                    .is_ok_and(|layout| layout.id == target),
                None => state.layout_ctl.current()? == target,
            };
            if !same_layout {
                return Err(unavailable(text::input_layout_changed()));
            }
            Ok(())
        },
    )
    .and_then(|()| check_input());
    if let Err(error) = delivery {
        // The client may already have consumed Backspace or a prefix.
        // Never replay it, roll it back blindly or correct the next suffix.
        state.buffer.discard_until_space();
        state.hint("edit-interrupted", text::panel_hint_edit_interrupted());
        return Err(error);
    }
    state.clear_hint();
    // A completed replacement (including Undo) can itself establish the
    // next boundary. Never rely on a partially delivered replacement.
    if text.ends_with(' ') {
        state.run_start = RunStart::AfterSpace;
    }
    Ok(())
}

// A selection starts with no Backspaces and the first write must replace
// the highlight.
fn deliver_text(
    injector: &mut dyn InputInjector,
    mut count: u32,
    text: &str,
    commit_delay: Duration,
    check_input: &dyn Fn() -> Result<(), PlatformError>,
    mut check_field: impl FnMut() -> Result<(), PlatformError>,
) -> Result<(), PlatformError> {
    if commit_delay.is_zero() {
        return injector.replace(count, text, check_input, &mut check_field);
    }
    let mut start = 0;
    for index in unicode_starts(text, count > 0) {
        injector.replace(count, &text[start..index], check_input, &mut check_field)?;
        std::thread::sleep(commit_delay);
        check_input()?;
        // Even the first pause, after Backspace alone, can move focus.
        // Some clients change the field without notifying the watcher.
        check_field()?;
        check_input()?;
        start = index;
        count = 0;
    }
    injector.replace(count, &text[start..], check_input, &mut check_field)
}

// A transient error is recoverable only if the *same* field, keymap,
// source and physical input are still observable after the failure.
fn unchanged(
    state: &mut OrchState,
    layout: LayoutId,
    field: &Focus,
    focus: u64,
) -> Result<(), PlatformError> {
    state.check_layouts()?;
    check_caret(state, Some(layout))?;
    if &state.focus != field || state.focus_events.load(Ordering::Acquire) != focus {
        return Err(unavailable(text::input_context_changed()));
    }
    Ok(())
}

fn restore_keyboard(state: &mut OrchState, layout: LayoutId) -> Result<(), PlatformError> {
    if state.current_layout != layout {
        let current = state.current_layout;
        let focus = state.focus_events.load(Ordering::Acquire);
        let field = state.focus.clone();
        // Keep the new keymap through the final synthetic release.
        std::thread::sleep(Duration::from_millis(12));
        if let Err(error) = switch(state, layout) {
            if !matches!(
                error,
                PlatformError::Unavailable(_) | PlatformError::Io { .. }
            ) {
                return Err(error);
            }
            // Text has already been delivered. A failed layout restore
            // with a stable caret does not undo that successful change.
            unchanged(state, current, &field, focus)?;
            tracing::warn!(%error, "could not restore the previous keyboard layout");
            state.hint("layout-retained", text::panel_hint_layout_retained());
        }
    }
    Ok(())
}

fn write_change(
    state: &mut OrchState,
    target: LayoutId,
    original: &str,
    text: &str,
    undo_text: &str,
) -> Result<bool, PlatformError> {
    if original == text {
        switch(state, target)?;
        state.clear_history();
        return Ok(false);
    }
    let count =
        u32::try_from(original.chars().count()).map_err(|_| unavailable(text::edit_too_large()))?;
    guarded_edit(state, target, EditRange::Previous(count), text, undo_text)?;
    state.statistics.corrections += 1;
    Ok(true)
}

/// Remember only an edit that actually completed.
fn replace(
    state: &mut OrchState,
    source: LayoutId,
    target: LayoutId,
    original: String,
    text: &str,
    cycle: Option<LastWord>,
) -> Result<bool, PlatformError> {
    let layout = state.current_layout;
    let changed = write_change(state, target, &original, text, &original)?;
    if changed || state.current_layout != layout {
        state.undo = Some(Undo::new(layout, source, original, text));
        state.last_word = cycle;
    }
    Ok(changed)
}

#[derive(Clone, Copy)]
struct CheckedPrefix {
    // Drop these one-to-one mappings if the input method disagrees.
    length: usize,
    // A letter at the start has no independent left neighbour.
    from_start: bool,
}

pub(super) struct AutoEdit {
    from: LayoutId,
    to: LayoutId,
    original: String,
    text: String,
    prefix: Option<CheckedPrefix>,
    // Only dictionary-confirmed words may anchor an ambiguous connector.
    confirmed: bool,
    spelling: Option<String>,
}

impl AutoEdit {
    pub(super) fn needs_unicode(&self) -> bool {
        !self.text.is_ascii()
    }

    pub(super) fn remember_word(&mut self, spelling: Option<String>) {
        if !self.original.trim_end().contains(char::is_whitespace) {
            self.spelling = spelling;
        }
    }

    fn last_word(&self, history: &[ReplacementUnit]) -> Option<LastWord> {
        let count = self.original.chars().count();
        let units = &history[history.len().checked_sub(count)?..];
        if self.text.chars().count() != count
            || !self.original.chars().eq(units.iter().map(|u| u.original))
        {
            return None;
        }
        let last = units.iter().rposition(|u| !u.original.is_whitespace())?;
        let start = units[..last]
            .iter()
            .rposition(|u| u.original.is_whitespace())
            .map_or(0, |i| i + 1);
        Some(LastWord {
            keys: units[start..].to_vec(),
            source: self.from,
            shown: self.to,
            visible: self.text.chars().skip(start).collect(),
        })
    }

    fn matches_history(&self, state: &OrchState, end: usize) -> bool {
        let history = &state.sentence_units;
        let Some(start) = end.checked_sub(self.original.chars().count()) else {
            return false;
        };
        self.from == state.current_layout
            && end <= history.len()
            && history.len() - start <= state.cfg.detection.max_word_len + 1
            && self
                .original
                .chars()
                .eq(history[start..end].iter().map(|u| u.original))
    }
}

#[test]
fn automatic_cycle_requires_matching_keystrokes_and_visible_length() {
    let keys = [
        ReplacementUnit::new(44, false, 'z'),
        ReplacementUnit::new(57, false, ' '),
    ];
    let mut edit = AutoEdit {
        from: LayoutId(0),
        to: LayoutId(1),
        original: "z ".into(),
        text: "я ".into(),
        prefix: None,
        confirmed: false,
        spelling: None,
    };
    assert!(edit.last_word(&keys).is_some());
    edit.text = "мы ".into();
    assert!(edit.last_word(&keys).is_none());
    edit.text = "а ".into();
    edit.original = "a ".into();
    assert!(edit.last_word(&keys).is_none());
}

enum SelectionIssue {
    Invalid,
    Excluded,
    Ambiguous,
}

impl LastWord {
    pub(super) fn eligible(&self, state: &OrchState) -> bool {
        state.manual_enabled(self.source)
            && (self.shown == self.source || state.manual_enabled(self.shown))
    }

    // Spaces and punctuation after a pause or a cycle still belong to the
    // edit. They must be replayed exactly, including their original case.
    pub(super) fn append_separator(&mut self, unit: ReplacementUnit) -> bool {
        // After a space, even a comma can start a new word in another layout.
        if self.keys.len() >= super::MAX_SENTENCE
            || unit.original.is_alphanumeric()
            || (!unit.original.is_whitespace() && self.visible.ends_with(char::is_whitespace))
        {
            return false;
        }
        self.keys.push(unit);
        self.visible.push(unit.original);
        true
    }

    pub(super) fn backspace(&mut self) -> bool {
        // Never follow a deletion across a separator or guess how to map
        // an edited cycle back to the original physical keys.
        if self.source != self.shown
            || self.keys.len() < 2
            || !self.visible.ends_with(char::is_alphanumeric)
        {
            return false;
        }
        self.keys.pop();
        self.visible.pop();
        true
    }

    pub(super) fn unfinished(self, layout: LayoutId) -> Option<Vec<ReplacementUnit>> {
        (self.source == layout
            && self.shown == layout
            && !self.visible.contains(char::is_whitespace))
        .then_some(self.keys)
    }

    pub(super) fn capture(state: &OrchState) -> Option<Self> {
        let keys = cycle_word_units(
            &state.sentence_units,
            state.current_layout,
            state.manual_layouts(),
            state.detector.dictionaries(),
        )?;
        Some(Self {
            keys: keys.to_vec(),
            source: state.current_layout,
            shown: state.current_layout,
            visible: keys.iter().map(|u| u.original).collect(),
        })
    }

    fn selected(state: &OrchState, text: &str, keyboard: LayoutId) -> Result<Self, SelectionIssue> {
        if !Selection::valid_text(text) || !text.chars().any(char::is_alphabetic) {
            return Err(SelectionIssue::Invalid);
        }
        // A selection may predate this process or use a different alphabet
        // from the active keyboard. Require one source for the entire range.
        let current = find_layout(&state.layouts, keyboard).map_err(|_| SelectionIssue::Invalid)?;
        let encode = |source: &kbd53_core::Layout| crate::correction::encode(source, text);
        let (source, keys) = if let Some(keys) = encode(current) {
            (current.id, keys)
        } else {
            // With a Cyrillic keyboard active, "Y" may refer to two different
            // keys on US and German. Order alone cannot resolve the conflict.
            let mut candidates = state
                .manual_layouts()
                .filter(|l| l.id != current.id)
                .filter_map(|l| encode(l).map(|keys| (l.id, keys)));
            let Some(first) = candidates.next() else {
                return Err(
                    if !state.cfg.layouts.manual.is_empty()
                        && state.layouts.iter().any(|l| encode(l).is_some())
                    {
                        SelectionIssue::Excluded
                    } else {
                        SelectionIssue::Invalid
                    },
                );
            };
            if candidates.any(|(_, keys)| keys != first.1) {
                return Err(SelectionIssue::Ambiguous);
            }
            first
        };
        if !state.manual_enabled(source) {
            return Err(SelectionIssue::Excluded);
        }
        Ok(Self {
            keys,
            source,
            shown: source,
            visible: text.to_owned(),
        })
    }

    fn next(
        &self,
        state: &OrchState,
        after: LayoutId,
    ) -> Result<Option<(LayoutId, String)>, PlatformError> {
        let candidates = crate::correction::cycle_layouts(state.manual_layouts(), after)
            .ok_or_else(|| unavailable(text::edit_word_layout()))?;
        for next in candidates {
            let text =
                cycle_word_text(&self.keys, self.source, next, state.detector.dictionaries());
            // Some XKB variants have dead keys or cannot type the preserved
            // punctuation. Try the next group without touching the editor.
            match state.injector.validate_text(next, &text) {
                Ok(()) => return Ok(Some((next.id, text))),
                Err(PlatformError::Unsupported(_)) => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }

    fn advance(
        mut self,
        state: &mut OrchState,
        steps: usize,
        mut keyboard: LayoutId,
        selection: Option<&Selection>,
    ) -> Result<String, PlatformError> {
        let Some((mut target, mut text)) = self.next(state, self.shown)? else {
            if selection.is_none() {
                state.last_word = Some(self);
            }
            return Ok("no compatible layout".into());
        };
        // Several complete shortcuts can already be in the input queue.
        // Write once, but undo to the immediately preceding step.
        let mut prior = None;
        for _ in 1..steps {
            let Some(next) = self.next(state, target)? else {
                break;
            };
            keyboard = target;
            prior = Some((target, text));
            (target, text) = next;
        }
        let undo_text = prior.as_ref().map_or(&self.visible, |(_, text)| text);
        let changed = if let Some(range) =
            selection.filter(|_| state.cfg.general.cycle_word || text != self.visible)
        {
            // Even identical glyphs need to collapse the selection before
            // a subsequent cycle can safely erase characters at the caret.
            guarded_edit(state, target, EditRange::Selected(range), &text, undo_text)?;
            let changed = text != self.visible;
            state.statistics.corrections += u64::from(changed);
            changed
        } else {
            match write_change(state, target, &self.visible, &text, undo_text) {
                Err(PlatformError::InputQueued) => {
                    // The desktop may already have switched. The word at
                    // the caret still has its original spelling and keys.
                    state.clear_sentence();
                    state.last_word = Some(self);
                    return Err(PlatformError::InputQueued);
                }
                result => result?,
            }
        };
        let (layout, original) = prior.unwrap_or((self.shown, self.visible));
        state.undo = Some(Undo::new(keyboard, layout, original, &text));
        self.shown = target;
        self.visible = text;
        state.last_word = state.cfg.general.cycle_word.then_some(self);
        Ok(word_result(changed))
    }
}

fn word_result(changed: bool) -> String {
    if changed {
        "converted word"
    } else {
        "already correct"
    }
    .into()
}

/// Retain a possible left neighbour without authorizing any retyping.
/// A separate word in the same target must confirm the connector.
pub(super) fn can_bridge(state: &OrchState) -> bool {
    let Some((end, prev)) = &state.overlap else {
        return false;
    };
    if !state.cfg.general.short_words
        || !prev.confirmed
        || !prev.original.ends_with(' ')
        || !prev.matches_history(state, *end)
    {
        return false;
    }
    let (Ok(source), Ok(target)) = (
        find_layout(&state.layouts, prev.from),
        find_layout(&state.layouts, prev.to),
    ) else {
        return false;
    };
    russian_short_prefix(
        &state.sentence_units[*end..],
        source,
        target,
        state.detector.dictionaries(),
        state.detector.rules(),
    )
    .is_some()
}

/// A space can arrive before an earlier separator is replayed. Keep that
/// separator and any extra spaces. A short word is safe only when the entire
/// suffix passes the same language checks used for a short prefix.
pub(super) fn continue_at_space(state: &mut OrchState) -> Option<AutoEdit> {
    let (end, mut prev) = state.overlap.take()?;
    if !prev.matches_history(state, end) {
        return None;
    }
    let tail = &state.sentence_units[end..];
    if tail.len() == 1 {
        prev.text.push(' ');
    } else {
        if !prev.original.ends_with(' ') {
            return None;
        }
        let source = find_layout(&state.layouts, prev.from).ok()?;
        let target = find_layout(&state.layouts, prev.to).ok()?;
        let part = short_prefix_with_rules(
            tail,
            source,
            target,
            state.detector.dictionaries(),
            state.detector.rules(),
        )?;
        if part.backspaces != tail.len() {
            return None;
        }
        prev.text.push_str(&part.text);
        prev.spelling = None;
    }
    prev.original.extend(tail.iter().map(|u| u.original));
    prev.confirmed = false;
    Some(prev)
}

pub(super) fn plan_switch(
    state: &OrchState,
    from: LayoutId,
    to: LayoutId,
    word: &Word,
    retype: &str,
    backspaces: usize,
) -> Result<Option<AutoEdit>, PlatformError> {
    let (Terminator::Punctuation(sep) | Terminator::Whitespace(sep)) = word.terminator else {
        return Ok(None);
    };
    if sep.is_control() || from != state.current_layout || word.layout != from {
        return Ok(None);
    }
    let layout = find_layout(&state.layouts, to)?;
    let skip = word
        .text
        .chars()
        .count()
        .checked_sub(backspaces)
        .ok_or_else(|| unavailable(text::edit_word_length()))?;
    let mut original: String = word.text.chars().skip(skip).collect();
    original.push(sep);
    let mut text = retype.to_string();
    text.push(word.separator_in(layout).unwrap_or(sep));
    let mut checked = None;
    let core = retype.trim_end_matches(['.', ',', '!', '?', ':', ';']);
    let rules = state.detector.rules();
    let confirmed = state.cfg.general.short_words
        && skip == 0
        && core.chars().count() >= state.cfg.detection.min_word_len.max(3)
        && core.chars().all(char::is_alphabetic)
        && rules.resolve_at_boundary(&word.text).is_none()
        && state.detector.dictionaries().contains(to, core);

    // The entire edit, including adjacent words, must match a contiguous
    // suffix of the live history. The cursor is checked again after switching.
    let history = &state.sentence_units;
    if let Some(start) = history
        .len()
        .checked_sub(backspaces + 1)
        .filter(|_| skip == 0)
    {
        if original
            .chars()
            .eq(history[start..].iter().map(|u| u.original))
        {
            let source = find_layout(&state.layouts, from)?;
            // A deferred edit may already include a short word at its end.
            // Only inspect the gap so that word is never counted twice.
            let previous = state.overlap.as_ref().filter(|(pos, prev)| {
                *pos <= start
                    && prev.to == to
                    && prev.original.ends_with(' ')
                    && prev.matches_history(state, *pos)
            });
            let floor = previous.map_or(0, |(pos, _)| *pos);
            let mut end = start;
            let gap = &history[floor..end];
            // The new exception must cover the entire leading phrase or
            // the entire gap. "plan b" is never a candidate for "и".
            let extended = if confirmed
                && previous.map_or(state.run_start != RunStart::AfterSpace, |(_, p)| {
                    p.confirmed
                }) {
                russian_short_prefix(gap, source, layout, state.detector.dictionaries(), rules)
            } else {
                None
            };
            let has_connector = extended.is_some();
            let prefix = extended.or_else(|| {
                short_prefix_with_rules(gap, source, layout, state.detector.dictionaries(), rules)
            });
            if let Some(prefix) = prefix.filter(|p| start - p.backspaces >= state.short_floor) {
                end -= prefix.backspaces;
                if end == 0 {
                    checked = Some(CheckedPrefix {
                        length: prefix.backspaces,
                        from_start: true,
                    });
                }
                original = history[end..].iter().map(|u| u.original).collect();
                text.insert_str(0, &prefix.text);
            }
            if let Some((_, prev)) = previous.filter(|(pos, _)| *pos == end) {
                checked = if has_connector {
                    // A client can change the connector at the same offset.
                    // Only the final independent word remains safe then.
                    Some(CheckedPrefix {
                        length: prev.original.chars().count() + gap.len(),
                        from_start: prev.prefix.is_some_and(|p| p.from_start),
                    })
                } else {
                    prev.prefix
                };
                original.insert_str(0, &prev.original);
                text.insert_str(0, &prev.text);
            }
        }
    }
    Ok(Some(AutoEdit {
        from,
        to,
        original,
        text,
        prefix: checked,
        confirmed,
        spelling: None,
    }))
}

pub(super) fn apply_switch(state: &mut OrchState, mut edit: AutoEdit) -> Result<(), PlatformError> {
    if state.current_layout != edit.from {
        return Err(unavailable(text::input_layout_changed()));
    }
    if !state.cfg.detection.allow_retype {
        switch(state, edit.to)?;
        state.clear_history();
        if state.current_layout != edit.from {
            state.undo = Some(Undo::layout_only(edit.from));
        }
        return Ok(());
    }

    // The IM can still be processing Space when the edit is planned.
    // Check at delivery time, before switching or sending a Backspace.
    if let Some(prefix) = edit.prefix {
        let length = edit.original.chars().count();
        let end = state.sentence_units.len();
        let matches = if let Some(last) = state
            .sentence_last_event
            .filter(|_| (!prefix.from_start || length == end) && edit.matches_history(state, end))
        {
            state
                .window
                .typing_matches(
                    &state.focus,
                    length,
                    length - prefix.length,
                    prefix.from_start,
                    last,
                )?
                .unwrap_or(!prefix.from_start || state.run_start != RunStart::Unknown)
        } else {
            false
        };
        if !matches {
            edit.original = edit.original.chars().skip(prefix.length).collect();
            edit.text = edit.text.chars().skip(prefix.length).collect();
        }
    }

    // Only the final word of a multiword auto-correction can be cycled.
    let cycle = if state.cfg.general.cycle_word {
        edit.last_word(&state.sentence_units)
    } else {
        None
    };
    let changed = replace(state, edit.from, edit.to, edit.original, &edit.text, cycle)?;
    if changed && state.cfg.detection.return_layout_after_retype {
        restore_keyboard(state, edit.from)?;
    }
    if let Some(undo) = state.undo.as_mut().filter(|_| changed) {
        undo.automatic = edit.spelling.map(|word| (edit.to, word));
    }
    Ok(())
}

fn excluded_layout(state: &mut OrchState) -> String {
    state.hint(
        "excluded",
        "source layout is outside the available manual pair",
    )
}

pub(super) fn apply_word(state: &mut OrchState, steps: usize) -> Result<String, PlatformError> {
    apply_word_from(state, steps, None)
}

pub(super) fn apply_word_from(
    state: &mut OrchState,
    steps: usize,
    original_keyboard: Option<LayoutId>,
) -> Result<String, PlatformError> {
    check_caret(state, None)?;
    state.clear_hint();
    let keyboard = original_keyboard.unwrap_or(state.current_layout);
    if let Some(gesture) = state.selection_gesture {
        let Some(selection) = state.window.selection(&state.focus, gesture)? else {
            state.clear_history();
            return Ok("nothing to convert".into());
        };
        check_caret(state, Some(state.current_layout))?;
        return match LastWord::selected(state, &selection.text, keyboard) {
            Ok(word) => word.advance(state, steps, keyboard, Some(&selection)),
            Err(reason) => {
                state.clear_history();
                Ok(match reason {
                    SelectionIssue::Invalid => "nothing to convert".into(),
                    SelectionIssue::Excluded => excluded_layout(state),
                    SelectionIssue::Ambiguous => state.hint(
                        "ambiguous",
                        "choose the source layout and select the text again",
                    ),
                })
            }
        };
    }
    if state.last_word.as_ref().map_or_else(
        || !state.sentence_units.is_empty() && !state.manual_enabled(state.current_layout),
        |word| !word.eligible(state),
    ) {
        return Ok(excluded_layout(state));
    }
    if state.cfg.general.cycle_word {
        return match state.last_word.take().or_else(|| LastWord::capture(state)) {
            Some(cycle) => cycle.advance(state, steps, keyboard, None),
            None => Ok("nothing to convert".into()),
        };
    }
    let (keys, source) = match &state.last_word {
        Some(word) => (&word.keys, word.source),
        None => (&state.sentence_units, state.current_layout),
    };
    let Some(plan) = previous_word_plan(
        keys,
        source,
        state.manual_layouts(),
        state.detector.dictionaries(),
    ) else {
        return Ok("nothing to convert".into());
    };
    let start = keys
        .len()
        .checked_sub(plan.backspaces)
        .ok_or_else(|| unavailable(text::edit_history()))?;
    let original = keys[start..].iter().map(|u| u.original).collect();
    replace(state, source, plan.target, original, &plan.text, None).map(word_result)
}

fn toggle_case(text: &str) -> Option<String> {
    if !Selection::valid_text(text) {
        return None;
    }
    let upper = text.to_uppercase();
    let result = if upper == text {
        text.to_lowercase()
    } else {
        upper
    };
    (result != text && Selection::valid_text(&result)).then_some(result)
}

/// A selection-only operation. Require both the change and its undo to be
/// typeable on the current keyboard, without a clipboard or layout switch.
pub(super) fn change_case(state: &mut OrchState) -> Result<String, PlatformError> {
    check_caret(state, None)?;
    state.clear_hint();
    let Some(gesture) = state.selection_gesture else {
        return Ok("nothing selected".into());
    };
    let id = state.current_layout;
    let Some(selection) = state.window.selection(&state.focus, gesture)? else {
        state.clear_history();
        return Ok("nothing selected".into());
    };
    check_caret(state, Some(id))?;
    let Some(text) = toggle_case(&selection.text) else {
        state.clear_history();
        return Ok("nothing to change".into());
    };
    let layout = find_layout(&state.layouts, id)?;
    // Validate the undo as well as the change. Platform checks also cover
    // dead keys and modifiers that the layout map alone cannot represent.
    let delay = match state
        .injector
        .validate_text(layout, &selection.text)
        .and_then(|()| prepare(state, id, &text, &selection.text))
    {
        Err(PlatformError::Unsupported(_)) => {
            state.clear_history();
            return Ok(state.hint("case-layout", "current layout cannot type both cases"));
        }
        other => other?,
    };
    commit(
        state,
        id,
        EditRange::Selected(&selection),
        &text,
        &selection.text,
        delay,
    )?;
    state.undo = Some(Undo::new(id, id, selection.text, &text));
    state.statistics.corrections += 1;
    Ok("changed case".into())
}

pub(super) fn apply_convert(state: &mut OrchState) -> Result<String, PlatformError> {
    check_caret(state, None)?;
    if state.sentence_units.is_empty() {
        return Ok("nothing to convert".into());
    }
    let target = best_layout_for_replacement_units(
        &state.sentence_units,
        &state.layouts,
        state.detector.dictionaries(),
    )
    .or_else(|| {
        state
            .layouts
            .iter()
            .find(|l| l.id != state.current_layout)
            .map(|l| l.id)
    })
    .ok_or_else(|| unavailable(text::edit_no_layout()))?;
    execute_convert(state, target)
}

pub(super) fn execute_convert(
    state: &mut OrchState,
    target: LayoutId,
) -> Result<String, PlatformError> {
    let layout = find_layout(&state.layouts, target)?;
    let plan = sentence_plan(&state.sentence_units, layout, state.detector.dictionaries());
    let original: String = state.sentence_units.iter().map(|u| u.original).collect();
    if !replace(
        state,
        state.current_layout,
        target,
        original,
        &plan.text,
        None,
    )? {
        return Ok("already correct".into());
    }
    Ok(format!("converted {} chars", plan.backspaces))
}

pub(super) fn undo_queued(
    state: &mut OrchState,
    steps: usize,
    keyboard: Option<LayoutId>,
) -> Result<String, PlatformError> {
    if steps > 1 {
        apply_word_from(state, steps - 1, keyboard)?;
    } else if let Some(keyboard) = keyboard {
        switch(state, keyboard)?;
    }
    state.clear_history();
    Ok("undone".into())
}

pub(super) fn undo(state: &mut OrchState) -> Result<String, PlatformError> {
    // The IPC command may precede the timer for the user's most recent
    // space. Do not let a queued word reappear after they asked to undo.
    let pending = state.pending.take();
    state.overlap = None;
    check_caret(state, None)?;
    if let Some(super::Pending {
        action: super::Action::Word(steps),
        original_keyboard,
        ..
    }) = pending
    {
        // A command can land in the same quiet interval as another
        // cycle step. Match the behavior of the physical undo shortcut.
        return undo_queued(state, steps, original_keyboard);
    }
    let Some(edit) = state.undo.take() else {
        return Ok("nothing to undo".into());
    };
    if let Some(text) = &edit.replacement {
        let focus = state.focus_events.load(Ordering::Acquire);
        let delay = match prepare(state, text.layout, &text.original, "") {
            Err(error @ (PlatformError::Unavailable(_) | PlatformError::Io { .. })) => {
                unchanged(state, state.current_layout, &state.focus.clone(), focus)?;
                state.undo = Some(edit);
                return Err(PlatformError::BeforeWrite(Box::new(error)));
            }
            result => result?,
        };
        commit(
            state,
            text.layout,
            EditRange::Previous(text.corrected_len),
            &text.original,
            "",
            delay,
        )?;
        restore_keyboard(state, edit.layout)?;
        if let Some((to, word)) = edit.automatic {
            let now = Instant::now();
            state.suggestions.note(&word, text.layout, to, now);
            if state.suggestions.pending(now).is_some() {
                state.publish_controls();
            }
        }
    } else {
        switch(state, edit.layout)?;
        state.clear_history();
    }
    Ok("undone".into())
}

#[cfg(test)]
mod delivery_tests {
    use super::*;
    #[test]
    fn only_a_direct_to_unicode_transition_needs_a_pause() {
        let gap = Duration::from_millis(50);
        let erase = Duration::from_millis(189);
        assert!(fits_delivery(&"v ".repeat(128), gap, erase));
        assert!(fits_delivery(&"ж".repeat(256), gap, erase));
        assert!(fits_delivery(&"м ...".repeat(15), gap, Duration::ZERO));
        assert!(!fits_delivery(&"м ...".repeat(16), gap, Duration::ZERO));
        assert!(!fits_delivery(
            &"привет мир ".repeat(7),
            gap,
            Duration::from_millis(57)
        ));
        assert!(fits_delivery(
            "ж ю",
            Duration::from_millis(370),
            Duration::from_millis(10)
        ));
        assert!(!fits_delivery(
            "ж ю",
            Duration::from_millis(370),
            Duration::from_millis(11)
        ));
        assert_eq!(unicode_starts("ж ю!", false).collect::<Vec<_>>(), [3]);
        assert_eq!(unicode_starts("ж ю!", true).collect::<Vec<_>>(), [0, 3]);
    }
}
