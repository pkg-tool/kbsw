//! Correction policy shared by the live input stream and Settings previews.

use std::time::Duration;

use kbd53_config::Config;
use kbd53_core::buffer::{BufferConfig, KeystrokeBuffer};
use kbd53_core::layout::KeyRoles;
use kbd53_core::{Layout, LayoutId, ReplacementUnit, Word};

/// Follow desktop order. Missing IDs must not turn a restricted list
/// into a request to try every installed keyboard.
pub(crate) fn manual_layouts<'a>(
    cfg: &'a Config,
    layouts: &'a [Layout],
) -> impl Iterator<Item = &'a Layout> + Clone {
    let ids = &cfg.layouts.manual;
    layouts
        .iter()
        .filter(move |l| ids.is_empty() || ids.contains(&l.display_name))
}

/// Start after the displayed keyboard and wrap once, excluding that keyboard.
/// The caller checks whether each candidate is typeable on its platform.
pub(crate) fn cycle_layouts<'a>(
    layouts: impl Iterator<Item = &'a Layout> + Clone,
    after: LayoutId,
) -> Option<impl Iterator<Item = &'a Layout>> {
    let index = layouts.clone().position(|layout| layout.id == after)?;
    Some(layouts.clone().skip(index + 1).chain(layouts.take(index)))
}

pub(crate) fn encode(from: &Layout, sample: &str) -> Option<Vec<ReplacementUnit>> {
    sample
        .chars()
        .map(|ch| {
            let (code, shift) = from.map.encode(ch)?;
            Some(ReplacementUnit::new(code, shift, ch))
        })
        .collect()
}

pub(crate) fn auto_layouts<'a>(
    cfg: &'a Config,
    layouts: &'a [Layout],
    from: &'a Layout,
) -> impl Iterator<Item = &'a Layout> {
    layouts.iter().filter(move |to| {
        to.id == from.id
            || cfg.layouts.allows_pair(
                (&from.code, &from.display_name),
                (&to.code, &to.display_name),
            )
    })
}

pub(crate) fn build_buffer(cfg: &Config, layouts: &[Layout], current: LayoutId) -> KeystrokeBuffer {
    let c = &cfg.detection;
    let roles = match layouts.iter().find(|l| l.id == current) {
        Some(source) if !cfg.layouts.pairs.is_empty() => {
            KeyRoles::from_layouts(auto_layouts(cfg, layouts, source))
        }
        _ => KeyRoles::from_layouts(layouts),
    };
    KeystrokeBuffer::new(
        BufferConfig {
            // Count every completed word. The detector applies min_word_len to
            // the actual candidate, including words surrounded by punctuation.
            min_word_len: 1,
            max_word_len: c.max_word_len,
            idle_reset: Duration::from_millis(c.idle_reset_ms),
        },
        roles,
    )
}

// A single quote or keyword is common in prose. Only protect the value at
// the caret when the input itself supplies a recognizable delimiter.
pub(crate) fn is_literal(history: &[ReplacementUnit], word: &Word) -> bool {
    // On standard Russian, the backtick key types ё. A single one can be
    // the first letter of an ordinary word.
    if word.text.strip_prefix('`').is_some_and(|rest| {
        rest.trim_end_matches(['.', ',', '!', '?', ':', ';'])
            .ends_with('`')
    }) {
        return true;
    }

    // History already includes the word and the stroke that closed it.
    let Some(start) = history.len().checked_sub(word.keystrokes.len() + 1) else {
        return false;
    };
    let mut before = history[..start]
        .rsplit(|u| u.original == ' ')
        .filter(|part| !part.is_empty());
    let mut previous = || before.next().unwrap_or_default();
    let token = previous();
    if matches_token(token, "add") {
        return matches_token(previous(), "git");
    }
    if matches_token(token, "from") {
        return matches_token(previous(), "*") && matches_token(previous(), "select");
    }

    let Some((mark, stem)) = token.split_last() else {
        return false;
    };
    let key = if stem.is_empty() { previous() } else { stem };
    match mark.original {
        '=' => {
            key.first().is_some_and(|u| !u.original.is_ascii_digit())
                && key
                    .iter()
                    .all(|u| u.original.is_ascii_alphanumeric() || u.original == '_')
        }
        ':' => {
            // Quoted JSON keys can be next to a brace or a comma.
            let mut key = key
                .iter()
                .map(|u| u.original)
                .skip_while(|c| matches!(c, '{' | ','));
            key.next() == Some('"') && key.last() == Some('"')
        }
        _ => false,
    }
}

fn matches_token(token: &[ReplacementUnit], expected: &str) -> bool {
    token
        .iter()
        .map(|u| u.original.to_ascii_lowercase())
        .eq(expected.chars())
}
