//! Counts come only from the shipped dictionaries. No replay tokens or gaps
//! are used for training, and no completion text is guessed or injected.

use std::collections::BTreeMap;
use std::mem::{size_of, size_of_val};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Policy {
    Original,
    Strict,
    Open,
}

// The built-in lists have fewer than 4,000 character pairs per language.
#[derive(Default, Clone, Copy)]
struct Evidence {
    total: u16,
    two_more: u16,
    terminal: bool,
}

impl Evidence {
    fn record(&mut self, remaining: usize) {
        self.total += 1;
        self.two_more += u16::from(remaining >= 2);
        self.terminal |= remaining == 0;
    }

    fn likely_to_continue(self) -> bool {
        self.two_more >= self.total.div_ceil(2)
    }
}

// Adjacent letters are disjoint from the four-or-more-letter prefixes.
// Both kinds of entry share the original dictionary storage.
type Index = Box<[(&'static str, Evidence)]>;

fn pairs(text: &str) -> impl Iterator<Item = &str> {
    text.char_indices()
        .zip(text.char_indices().skip(1))
        .map(|((i, _), (j, ch))| &text[i..j + ch.len_utf8()])
}

fn index(words: &'static str, include_pairs: bool) -> Index {
    let mut entries = BTreeMap::<_, Evidence>::new();
    for word in words.split_whitespace() {
        let length = word.chars().count();
        for (i, (end, ch)) in word.char_indices().enumerate().skip(3) {
            let prefix = &word[..end + ch.len_utf8()];
            entries.entry(prefix).or_default().record(length - i - 1);
        }
        if include_pairs {
            for (i, pair) in pairs(word).enumerate() {
                entries.entry(pair).or_default().record(length - i - 2);
            }
        }
    }
    entries.into_iter().collect()
}

fn lookup(index: &Index, prefix: &str) -> Option<Evidence> {
    index
        .binary_search_by(|(key, _)| key.cmp(&prefix))
        .ok()
        .map(|i| index[i].1)
}

pub(super) struct Model {
    pub policy: Policy,
    data: [Index; 2],
}

impl Model {
    pub fn new(policy: Policy, lists: [&'static str; 2]) -> Self {
        Self {
            policy,
            data: lists.map(|words| index(words, policy != Policy::Original)),
        }
    }

    pub fn size(&self) -> (usize, usize) {
        let entries = self.data.iter().map(|idx| idx.len()).sum();
        let bytes = size_of::<[Index; 2]>()
            + self
                .data
                .iter()
                .map(|idx| size_of_val(&idx[..]))
                .sum::<usize>();
        (entries, bytes)
    }

    pub fn source_prefix(&self, source: usize, text: &str) -> bool {
        lookup(&self.data[source], text).is_some()
    }

    // None means no lexical evidence. Some(false) is a possible reading
    // that blocks a switch, even when a different layout looks stronger.
    pub fn candidate(
        &self,
        source: usize,
        text: &str,
        target: usize,
        prefix: &str,
    ) -> Option<bool> {
        let to = &self.data[target];
        if let Some(hit) = lookup(to, prefix) {
            let unique = hit.total == 1;
            return Some(match self.policy {
                Policy::Original => unique,
                Policy::Strict | Policy::Open => {
                    !hit.terminal
                        && hit.likely_to_continue()
                        && (unique || self.policy == Policy::Open)
                }
            });
        }
        // Back off only for an unknown word and an implausible source.
        // The last observed pair gives a continuation estimate without
        // reading a future character or assuming a terminator.
        if self.policy == Policy::Original
            || pairs(text).any(|p| lookup(&self.data[source], p).is_some())
        {
            return None;
        }
        let mut last = None;
        for pair in pairs(prefix) {
            last = Some(lookup(to, pair)?);
        }
        last.map(Evidence::likely_to_continue)
    }
}

#[test]
fn unknown_words_require_evidence_for_every_pair_and_an_open_ending() {
    // Neither target list contains "тест". The final pair "ст" has two
    // letters left in at least half the observations only in the first list.
    let model = Model::new(Policy::Strict, ["so", "ате место стена"]);
    assert_eq!(model.candidate(0, "xxxx", 1, "тест"), Some(true));
    assert_eq!(model.candidate(0, "xxso", 1, "тест"), None);
    assert_eq!(model.candidate(0, "xxxx", 1, "тост"), None);
    let short = Model::new(Policy::Strict, ["so", "ате место"]);
    assert_eq!(short.candidate(0, "xxxx", 1, "тест"), Some(false));
}
