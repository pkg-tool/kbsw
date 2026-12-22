//! Automatic correction, manual conversion and undo share one guarded edit path.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use kbd53_core::buffer::Terminator;
use kbd53_core::rules::{
    best_layout_for_replacement_units, previous_word_plan, sentence_plan, short_prefix,
};
use kbd53_core::{LayoutId, Word};
use kbd53_platform::PlatformError;

use super::{find_layout, sync_layout_context, OrchState};

pub(super) struct Undo {
    pub(super) when: Instant,
    layout: LayoutId,
    original: String,
    corrected_len: u32,
}

fn unavailable(reason: &str) -> PlatformError {
    PlatformError::Unavailable(reason.into())
}

fn check_caret(state: &mut OrchState) -> Result<(), PlatformError> {
    if state.refresh_context()? || state.blocked() {
        return Err(unavailable("focus changed, restricted or paused"));
    }
    if !state.held.is_empty() || state.latest.load(Ordering::Acquire) != state.processed {
        return Err(unavailable("input continued during correction"));
    }
    Ok(())
}

/// A layout request is not an acknowledgement. Update our decoder and
/// injector together only when the desktop has actually changed groups.
pub(super) fn switch(state: &mut OrchState, target: LayoutId) -> Result<(), PlatformError> {
    find_layout(&state.layouts, target)?;
    check_caret(state)?;
    if target == state.current_layout {
        return Ok(());
    }

    let budget = Duration::from_millis(state.cfg.detection.switch_settle_ms);
    {
        let ctl = &mut state.layout_ctl;
        let start = Instant::now();
        ctl.switch_to(target, state.focus.token, state.injector.as_mut())?;
        loop {
            let current = ctl.current();
            if matches!(current, Ok(id) if id == target) {
                break;
            }
            if start.elapsed() >= budget {
                current?;
                return Err(unavailable(
                    "layout switch was not confirmed; text left untouched",
                ));
            }
            std::thread::sleep(
                Duration::from_millis(4).min(budget.saturating_sub(start.elapsed())),
            );
        }
    }
    state.last_toggle = None;
    sync_layout_context(state, target);
    state.statistics.switches_done += 1;
    Ok(())
}

fn guarded_edit(
    state: &mut OrchState,
    target: LayoutId,
    count: u32,
    text: &str,
) -> Result<(), PlatformError> {
    let layout = find_layout(&state.layouts, target)?;
    if text.is_empty() || count == 0 {
        return Err(unavailable("empty correction"));
    }
    state.injector.validate_text(layout, text)?;
    switch(state, target)?;
    check_caret(state)?;

    state.clear_history();
    state.injector.replace(count, text)
}

fn replace(
    state: &mut OrchState,
    target: LayoutId,
    original: String,
    text: String,
    restore: bool,
) -> Result<(), PlatformError> {
    let source = state.current_layout;
    let count =
        u32::try_from(original.chars().count()).map_err(|_| unavailable("edit too large"))?;
    guarded_edit(state, target, count, &text)?;
    state.statistics.corrections += 1;
    state.undo = Some(Undo {
        when: Instant::now(),
        layout: source,
        original,
        corrected_len: text.chars().count() as u32,
    });
    if restore && source != target {
        // Keep the new keymap through the final synthetic release.
        std::thread::sleep(Duration::from_millis(12));
        switch(state, source)?;
    }
    Ok(())
}

pub(super) struct AutoEdit {
    from: LayoutId,
    to: LayoutId,
    original: String,
    text: String,
}

impl AutoEdit {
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
        let part = short_prefix(tail, source, target, &state.dicts)?;
        if part.backspaces != tail.len() {
            return None;
        }
        prev.text.push_str(&part.text);
    }
    prev.original.extend(tail.iter().map(|u| u.original));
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
        .ok_or_else(|| unavailable("correction exceeds word length"))?;
    let mut original: String = word.text.chars().skip(skip).collect();
    original.push(sep);
    let mut text = retype.to_string();
    text.push(word.separator_in(layout).unwrap_or(sep));

    // The entire edit, including adjacent words, must match a contiguous
    // suffix of the live history. The cursor is checked again after switching.
    let history = &state.sentence_units;
    if skip == 0 && history.len() > backspaces + 1 {
        let start = history.len() - backspaces - 1;
        if original
            .chars()
            .eq(history[start..].iter().map(|u| u.original))
        {
            let source = find_layout(&state.layouts, from)?;
            let mut end = start;
            if let Some(prefix) = short_prefix(&history[..end], source, layout, &state.dicts) {
                end -= prefix.backspaces;
                original = history[end..].iter().map(|u| u.original).collect();
                text.insert_str(0, &prefix.text);
            }
            // The previous correction was interrupted by a fast next key.
            // Combine only if both words independently chose the same target.
            if let Some((pos, prev)) = &state.overlap {
                if *pos == end
                    && prev.to == to
                    && prev.original.ends_with(' ')
                    && prev.matches_history(state, end)
                {
                    original.insert_str(0, &prev.original);
                    text.insert_str(0, &prev.text);
                }
            }
        }
    }
    Ok(Some(AutoEdit {
        from,
        to,
        original,
        text,
    }))
}

pub(super) fn apply_switch(state: &mut OrchState, edit: AutoEdit) -> Result<(), PlatformError> {
    let AutoEdit {
        from,
        to,
        original,
        text,
    } = edit;
    if state.current_layout != from {
        return Err(unavailable("source layout changed before correction"));
    }
    if original == text || !state.cfg.detection.allow_retype {
        switch(state, to)?;
        state.clear_history();
        return Ok(());
    }
    replace(
        state,
        to,
        original,
        text,
        state.cfg.detection.return_layout_after_retype,
    )
}

pub(super) fn apply_word(state: &mut OrchState) -> Result<String, PlatformError> {
    check_caret(state)?;
    let Some(plan) = previous_word_plan(
        &state.sentence_units,
        state.current_layout,
        &state.layouts,
        &state.dicts,
    ) else {
        return Ok("nothing to convert".into());
    };
    let start = state
        .sentence_units
        .len()
        .checked_sub(plan.backspaces)
        .ok_or_else(|| unavailable("correction exceeds input history"))?;
    let original: String = state.sentence_units[start..]
        .iter()
        .map(|u| u.original)
        .collect();
    if original == plan.text {
        switch(state, plan.target)?;
        state.clear_history();
        return Ok("already correct".into());
    }
    replace(state, plan.target, original, plan.text, false)?;
    Ok("converted word".into())
}

pub(super) fn apply_convert(state: &mut OrchState) -> Result<String, PlatformError> {
    check_caret(state)?;
    if state.sentence_units.is_empty() {
        return Ok("nothing to convert".into());
    }
    let target =
        best_layout_for_replacement_units(&state.sentence_units, &state.layouts, &state.dicts)
            .or_else(|| {
                state
                    .layouts
                    .iter()
                    .find(|l| l.id != state.current_layout)
                    .map(|l| l.id)
            })
            .ok_or_else(|| unavailable("no alternative layout"))?;
    execute_convert(state, target)
}

pub(super) fn execute_convert(
    state: &mut OrchState,
    target: LayoutId,
) -> Result<String, PlatformError> {
    let layout = find_layout(&state.layouts, target)?;
    let plan = sentence_plan(&state.sentence_units, layout, &state.dicts);
    let original: String = state.sentence_units.iter().map(|u| u.original).collect();
    if original == plan.text {
        switch(state, target)?;
        state.clear_history();
        return Ok("already correct".into());
    }
    replace(state, target, original, plan.text, false)?;
    Ok(format!("converted {} chars", plan.backspaces))
}

pub(super) fn undo(state: &mut OrchState) -> Result<String, PlatformError> {
    check_caret(state)?;
    let Some(edit) = state.undo.take() else {
        return Ok("nothing to undo".into());
    };
    guarded_edit(state, edit.layout, edit.corrected_len, &edit.original)?;
    Ok("undone".into())
}
