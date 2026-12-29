//! Session-local offers following successful undos of automatic corrections.

use std::collections::VecDeque;
use std::hash::{BuildHasher, RandomState};
use std::time::{Duration, Instant};

use kbd53_config::Rule;
use kbd53_core::LayoutId;

use super::OrchState;
use crate::ipc::OfferAction;

const CAPACITY: usize = 64;
const TTL: Duration = Duration::from_secs(5 * 60);

impl OrchState {
    pub(super) fn offer_action(&mut self, action: OfferAction, id: u64) -> Result<String, String> {
        if !self.session_changes.is_empty() {
            return Err(kbd53_i18n::text::offer_expired().into());
        }
        let now = Instant::now();
        let (_, word) = self
            .suggestions
            .pending(now)
            .filter(|(current, _)| *current == id)
            .ok_or_else(kbd53_i18n::text::offer_expired)?;
        match action {
            OfferAction::Review => Ok(word.to_owned()),
            OfferAction::Dismiss => {
                self.suggestions.dismiss(id, now);
                self.publish_controls();
                Ok("dismissed".into())
            }
            OfferAction::Accept => {
                let mut rules = self.cfg.rules.clone();
                let spelling = word.to_lowercase();
                if let Some(rule) = rules
                    .entries
                    .iter_mut()
                    .find(|r| !r.prefix && r.pattern.to_lowercase() == spelling)
                {
                    rule.target = None;
                    rule.enabled = true;
                } else {
                    rules.entries.push(Rule::keep(word.to_owned()));
                }
                kbd53_config::set_rules(self.config_path.as_deref(), &self.cfg.rules, &rules)?;
                self.detector
                    .set_rules(crate::sources::word_rules(&rules, &self.layouts));
                self.cfg.rules = rules;
                self.examples.clear();
                self.clear_history();
                self.suggestions.clear();
                self.publish_controls();
                Ok("accepted".into())
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Suggestions {
    random: RandomState,
    issued: u64,
    recent: VecDeque<Counter>,
    offer: Option<Offer>,
}

struct Counter {
    fingerprint: u64,
    dismissed: bool,
}

struct Offer {
    id: u64,
    fingerprint: u64,
    word: String,
    created: Instant,
}

impl Suggestions {
    pub(super) fn note(&mut self, word: &str, from: LayoutId, to: LayoutId, now: Instant) {
        self.expire(now);
        if from == to
            || word.is_empty()
            || word.chars().count() > 256
            || word.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return;
        }
        let fingerprint = self.random.hash_one((from, to, word.to_lowercase()));
        if !self.record(fingerprint, false) || self.offer.is_some() {
            return;
        }
        if let Some(id) = next_id(&mut self.issued, self.random.hash_one("offer")) {
            self.offer = Some(Offer {
                id,
                fingerprint,
                word: word.to_owned(),
                created: now,
            });
        }
    }

    pub(super) fn pending(&mut self, now: Instant) -> Option<(u64, &str)> {
        self.expire(now);
        self.offer.as_ref().map(|o| (o.id, o.word.as_str()))
    }

    pub(super) fn dismiss(&mut self, id: u64, now: Instant) -> bool {
        self.expire(now);
        let Some(offer) = self.offer.take_if(|o| o.id == id) else {
            return false;
        };
        self.record(offer.fingerprint, true);
        true
    }

    pub(super) fn clear(&mut self) {
        self.offer = None;
        self.recent.clear();
    }

    pub(super) fn expire(&mut self, now: Instant) -> bool {
        if self
            .offer
            .as_ref()
            .is_some_and(|o| now.saturating_duration_since(o.created) >= TTL)
        {
            self.offer = None;
            return true;
        }
        false
    }

    // Presence already means one undo. Touching a dismissed entry preserves
    // its suppression, even when the cache is full.
    fn record(&mut self, fingerprint: u64, dismiss: bool) -> bool {
        let previous = self
            .recent
            .iter()
            .position(|c| c.fingerprint == fingerprint)
            .and_then(|index| self.recent.remove(index));
        if self.recent.len() == CAPACITY {
            self.recent.pop_front();
        }
        let dismissed = dismiss || previous.as_ref().is_some_and(|c| c.dismissed);
        self.recent.push_back(Counter {
            fingerprint,
            dismissed,
        });
        previous.is_some() && !dismissed
    }
}

// Each session masks its counter independently of the word. The counter
// survives clear() and never wraps. Only the mask itself would produce 0,
// which status reserves for "no offer".
fn next_id(issued: &mut u64, mask: u64) -> Option<u64> {
    *issued = issued.checked_add(1)?;
    if *issued == mask {
        *issued = issued.checked_add(1)?;
    }
    Some(*issued ^ mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EN: LayoutId = LayoutId(0);
    const RU: LayoutId = LayoutId(2);
    const DE: LayoutId = LayoutId(5);

    #[test]
    fn offer_ids_skip_zero_without_repeating_or_wrapping() {
        for mask in [0, 1, 2, 3, 0x55, u64::MAX] {
            let mut issued = 0;
            let mut seen = std::collections::HashSet::new();
            for _ in 0..128 {
                let id = next_id(&mut issued, mask).unwrap();
                assert_ne!(id, 0);
                assert!(seen.insert(id));
            }
        }
        let mut last = u64::MAX - 1;
        assert!(next_id(&mut last, 1).is_some());
        assert!(next_id(&mut last, 1).is_none());
        let mut last = u64::MAX - 1;
        assert!(next_id(&mut last, u64::MAX).is_none());
    }

    #[test]
    fn word_limit_counts_unicode_scalars_and_includes_256() {
        let mut s = Suggestions::default();
        let now = Instant::now();
        let word = "ю".repeat(256);
        for _ in 0..2 {
            s.note(&word, RU, EN, now);
        }
        assert_eq!(s.pending(now).unwrap().1, word);
    }

    #[test]
    fn two_matching_undos_ignore_case_but_preserve_direction_and_spelling() {
        let mut s = Suggestions::default();
        let now = Instant::now();
        s.note("Тест", RU, EN, now);
        s.note("тест", EN, RU, now);
        s.note("тест", RU, DE, now);
        s.note("тесто", RU, EN, now);
        assert!(s.pending(now).is_none());
        s.note("ТЕСТ", RU, EN, now);
        let (id, word) = s.pending(now).unwrap();
        assert_ne!(id, 0);
        assert_eq!(word, "ТЕСТ");
    }

    #[test]
    fn new_undos_do_not_replace_or_extend_an_offer_and_timeout_is_not_dismissal() {
        let mut s = Suggestions::default();
        let now = Instant::now();
        for _ in 0..2 {
            s.note("one", EN, RU, now);
        }
        let id = s.pending(now).unwrap().0;
        let five_minutes = Duration::from_secs(300);
        let last = now + five_minutes - Duration::from_nanos(1);
        for word in ["two", "two", "ONE"] {
            s.note(word, EN, RU, last);
        }
        assert_eq!(s.pending(last), Some((id, "one")));
        assert!(!s.dismiss(id, now + five_minutes));
        assert!(s.pending(now + five_minutes).is_none());
        s.note("One", EN, RU, now + five_minutes);
        assert!(!s.dismiss(id, now + five_minutes));
        assert_ne!(s.pending(now + five_minutes).unwrap().0, id);
        // Expiry also works without a status request between actions.
        s.note("two", EN, RU, now + five_minutes * 2);
        assert_eq!(s.pending(now + five_minutes * 2).unwrap().1, "two");
        assert!(s.pending(now + five_minutes * 3).is_none());
    }

    #[test]
    fn dismissal_lasts_until_the_least_recently_used_entry_is_evicted() {
        let mut s = Suggestions::default();
        let now = Instant::now();
        for _ in 0..2 {
            s.note("word", EN, RU, now);
        }
        let id = s.pending(now).unwrap().0;
        assert!(s.dismiss(id, now));
        assert!(!s.dismiss(id, now));
        for i in 1..CAPACITY {
            s.note(&format!("other{i}"), EN, RU, now);
        }
        s.note("WORD", EN, RU, now);
        s.note("new", EN, RU, now);
        s.note("other1", EN, RU, now);
        s.note("word", EN, RU, now);
        assert!(s.pending(now).is_none());
        for i in 0..CAPACITY {
            s.note(&format!("fresh{i}"), EN, RU, now);
        }
        assert_eq!(s.recent.len(), CAPACITY);
        s.note("word", EN, RU, now);
        assert!(s.pending(now).is_none());
        s.note("word", EN, RU, now);
        assert!(s.pending(now).is_some());
    }

    #[test]
    fn clear_forgets_words_and_counts_without_reusing_ids() {
        let mut s = Suggestions::default();
        let now = Instant::now();
        for word in ["", "two words", "a\0b", &"ю".repeat(257)] {
            s.note(word, EN, RU, now);
        }
        s.note("abc", EN, EN, now);
        assert!(s.recent.is_empty());
        for _ in 0..2 {
            s.note("abc", EN, RU, now);
        }
        let old = s.pending(now).unwrap().0;
        s.clear();
        assert!(s.pending(now).is_none() && s.recent.is_empty());
        s.note("abc", EN, RU, now);
        assert!(s.pending(now).is_none());
        s.note("abc", EN, RU, now);
        assert!(!s.dismiss(old, now));
        assert_ne!(s.pending(now).unwrap().0, old);
    }
}
