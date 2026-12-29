use kbd53_config::Rule;

use super::*;
use crate::ipc::OfferAction;

const HOCHU: [u32; 4] = [26, 36, 45, 18]; // "[jxe" on US, "хочу" on RU.
const HELLO: [u32; 5] = [35, 18, 38, 38, 24];
const VBH: [u32; 3] = [47, 48, 35]; // "vbh" on US, "мир" on RU.
const KEY_Z: u32 = 44;
const KEY_SPACE: u32 = 57;
const KEY_BANG: u32 = 2; // Shift+1
const KEY_DOT: u32 = 52;
const KEY_LSHIFT: u32 = 42;
const GERMAN: LayoutId = LayoutId(8);

fn use_rule(pattern: &str, target: &str) -> Rule {
    Rule {
        pattern: pattern.into(),
        prefix: false,
        target: Some(target.into()),
        enabled: true,
    }
}

fn keep_prefix(pattern: &str) -> Rule {
    Rule {
        pattern: pattern.into(),
        prefix: true,
        target: None,
        enabled: true,
    }
}

fn set_rules(h: &mut TestHarness, entries: Vec<Rule>) {
    h.state.cfg.rules.entries = entries;
    h.state.detector.set_rules(crate::sources::word_rules(
        &h.state.cfg.rules,
        &h.state.layouts,
    ));
}

fn typing_with_hochu() -> TestHarness {
    let mut h = typing();
    let ru_words = HashSet::from(["привет".into(), "мир".into(), "я".into(), "хочу".into()]);
    h.state.set_dictionary(RU, ru_words);
    h
}

fn shifted(h: &mut TestHarness, codes: &[u32]) {
    h.key(KEY_LSHIFT, EventKind::Press, ModState::SHIFT);
    for &code in codes {
        h.key(code, EventKind::Press, ModState::SHIFT);
        h.key(code, EventKind::Release, ModState::SHIFT);
    }
    h.key(KEY_LSHIFT, EventKind::Release, ModState::NONE);
    if h.state.pending.as_ref().is_some_and(|p| p.ready.is_some()) {
        h.state.finish_pending().unwrap();
    }
}

fn overlap_space_and_key(h: &mut TestHarness, next: u32) {
    h.key(KEY_SPACE, EventKind::Press, ModState::NONE);
    h.key(next, EventKind::Press, ModState::NONE);
    h.key(KEY_SPACE, EventKind::Release, ModState::NONE);
    h.key(next, EventKind::Release, ModState::NONE);
}

#[test]
fn keep_blocks_auto_correction_with_exclamation_while_manual_still_converts() {
    let mut h = typing();
    set_rules(&mut h, vec![Rule::keep("ghbdtn".into())]);
    shifted(&mut h, &GHBDTN[..1]);
    h.type_keys(&GHBDTN[1..]);
    shifted(&mut h, &[KEY_BANG]);

    assert_eq!(h.state.current_layout, US);
    assert!(take_calls(&h).is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
    assert!(h.state.undo.is_none());

    h.type_keys(&[PAUSE]);
    assert_eq!(take_calls(&h), [Backspace(7), Text("Привет!".into())]);
    assert_eq!(h.state.current_layout, RU);
}

#[test]
fn adjacent_z_hochu_respects_keep_on_the_leading_pronoun() {
    let mut default = typing_with_hochu();
    default.type_keys(&[KEY_Z, KEY_SPACE]);
    default.type_keys(&HOCHU);
    default.type_keys(&[KEY_SPACE]);
    assert_eq!(take_calls(&default), [Backspace(7), Text("я хочу ".into())]);
    assert_eq!(default.state.current_layout, RU);

    let mut protected = typing_with_hochu();
    set_rules(&mut protected, vec![Rule::keep("z".into())]);
    protected.type_keys(&[KEY_Z, KEY_SPACE]);
    protected.type_keys(&HOCHU);
    protected.type_keys(&[KEY_SPACE]);
    assert_eq!(take_calls(&protected), [Backspace(5), Text("хочу ".into())]);
    assert_eq!(protected.state.current_layout, RU);
}

#[test]
fn reverse_order_hochu_z_never_erases_through_a_protected_word() {
    // Overlapping Space + z defers "[jxe "; protecting "z" must cancel
    // extending that deferred edit across the protected boundary.
    let mut deferred = typing_with_hochu();
    set_rules(&mut deferred, vec![Rule::keep("z".into())]);
    deferred.type_keys(&HOCHU);
    overlap_space_and_key(&mut deferred, KEY_Z);
    deferred.type_keys(&[KEY_SPACE]);
    assert!(take_calls(&deferred).is_empty());
    assert!(deferred.switches.lock().unwrap().is_empty());
    assert_eq!(deferred.state.current_layout, US);

    // Protecting "[jxe" leaves both "[jxe " and "z " untouched in order.
    let mut kept = typing_with_hochu();
    set_rules(&mut kept, vec![Rule::keep("[jxe".into())]);
    kept.type_keys(&HOCHU);
    kept.type_keys(&[KEY_SPACE, KEY_Z, KEY_SPACE]);
    assert!(take_calls(&kept).is_empty());
    assert!(kept.switches.lock().unwrap().is_empty());
    assert_eq!(kept.state.current_layout, US);
}

#[test]
fn nested_deferred_words_stop_at_a_protected_boundary() {
    let mut protected_mid = typing();
    set_rules(&mut protected_mid, vec![Rule::keep("z".into())]);
    protected_mid.type_keys(&GHBDTN);
    overlap_space_and_key(&mut protected_mid, KEY_Z);
    overlap_space_and_key(&mut protected_mid, VBH[0]);
    protected_mid.type_keys(&VBH[1..]);
    protected_mid.type_keys(&[KEY_SPACE]);
    assert_eq!(
        take_calls(&protected_mid),
        [Backspace(4), Text("мир ".into())]
    );

    let mut protected_first = typing();
    set_rules(&mut protected_first, vec![Rule::keep("ghbdtn".into())]);
    protected_first.type_keys(&GHBDTN);
    overlap_space_and_key(&mut protected_first, KEY_Z);
    overlap_space_and_key(&mut protected_first, VBH[0]);
    protected_first.type_keys(&VBH[1..]);
    protected_first.type_keys(&[KEY_SPACE]);
    assert_eq!(
        take_calls(&protected_first),
        [Backspace(6), Text("я мир ".into())]
    );
}

#[test]
fn nested_deferred_words_keep_the_initial_word_before_a_short_pronoun() {
    let mut unprotected = typing();
    unprotected.type_keys(&GHBDTN);
    overlap_space_and_key(&mut unprotected, KEY_Z);
    overlap_space_and_key(&mut unprotected, VBH[0]);
    unprotected.type_keys(&VBH[1..]);
    unprotected.type_keys(&[KEY_SPACE]);
    // The deferred edit already owns the pronoun, so it must be combined once.
    assert_eq!(
        take_calls(&unprotected),
        [Backspace(13), Text("привет я мир ".into())]
    );
}

#[test]
fn history_rollover_cannot_turn_the_end_of_a_word_into_a_pronoun() {
    // Cover both an ordinary run and a single long token without a prior space.
    for padding in [KEY_SPACE, 30] {
        let mut h = typing();
        h.type_keys(&[padding; MAX_SENTENCE - 2]);
        h.type_keys(&[30, 30, KEY_Z, KEY_SPACE]); // aaz, split immediately before z
        h.type_keys(&GHBDTN);
        h.type_keys(&[KEY_SPACE]);
        assert_eq!(take_calls(&h), [Backspace(7), Text("привет ".into())]);
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert_eq!(take_calls(&h), [Backspace(7), Text("ghbdtn ".into())]);
    }
}

#[test]
fn interrupted_input_cannot_turn_a_suffix_into_an_independent_pronoun() {
    let mut joined = typing();
    joined.type_keys(&[30, 30, KEY_SPACE, 14]); // aa Space Backspace
    let mut held = typing();
    held.key(30, EventKind::Press, ModState::NONE);
    held.key(30, EventKind::Repeat, ModState::NONE);
    held.key(30, EventKind::Release, ModState::NONE);

    for mut h in [joined, held] {
        h.type_keys(&[KEY_Z, KEY_SPACE]); // The z is still part of aaz.
        h.type_keys(&GHBDTN);
        h.type_keys(&[KEY_SPACE]);
        assert_eq!(take_calls(&h), [Backspace(7), Text("привет ".into())]);
    }
}

#[test]
fn history_rollover_keeps_a_whole_deferred_phrase_aligned() {
    let mut h = typing();
    h.type_keys(&[KEY_SPACE; MAX_SENTENCE - 1]);
    h.type_keys(&GHBDTN);
    overlap_space_and_key(&mut h, VBH[0]);
    h.type_keys(&VBH[1..]);
    h.type_keys(&[KEY_SPACE]);
    assert_eq!(take_calls(&h), [Backspace(11), Text("привет мир ".into())]);
    assert_eq!(undo(&mut h.state).unwrap(), "undone");
    assert_eq!(take_calls(&h), [Backspace(11), Text("ghbdtn vbh ".into())]);
}

#[test]
fn fast_typing_does_not_merge_incompatible_deferred_edits() {
    let mut different_target = typing_with_german();
    set_rules(&mut different_target, vec![use_rule("y", "de")]);
    different_target.type_keys(&[21]); // y → z on German, not Russian
    overlap_space_and_key(&mut different_target, VBH[0]);

    let mut punctuation = typing();
    punctuation.type_keys(&GHBDTN);
    punctuation.key(KEY_BANG, EventKind::Press, ModState::SHIFT);
    punctuation.key(KEY_BANG, EventKind::Release, ModState::NONE);
    punctuation.type_keys(&VBH[..1]); // ghbdtn!vbh with no intervening space

    let mut too_long = typing();
    too_long.state.cfg.detection.max_word_len = GHBDTN.len();
    too_long.state.buffer = build_buffer(&too_long.state.cfg, &too_long.state.layouts, US);
    too_long.type_keys(&GHBDTN);
    overlap_space_and_key(&mut too_long, VBH[0]);

    for mut h in [different_target, punctuation, too_long] {
        assert!(h.state.overlap.is_some());
        h.type_keys(&VBH[1..]);
        h.type_keys(&[KEY_SPACE]);
        assert_eq!(take_calls(&h), [Backspace(4), Text("мир ".into())]);
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert_eq!(take_calls(&h), [Backspace(4), Text("vbh ".into())]);
    }
}

#[test]
fn a_stale_word_or_control_separator_cannot_schedule_an_edit() {
    let mut h = typing();
    let mut word = Word {
        layout: US,
        text: "vbh".into(),
        keystrokes: VBH.map(|code| (code, false)).into(),
        terminator: Terminator::Whitespace('\t'),
        terminator_stroke: None,
    };
    let rejected = |state: &OrchState, word: &Word| {
        assert!(edit::plan_switch(state, US, RU, word, "мир", 3)
            .unwrap()
            .is_none());
    };
    rejected(&h.state, &word);
    word.terminator = Terminator::Whitespace(' ');
    word.layout = RU;
    rejected(&h.state, &word);
    word.layout = US;
    h.state.current_layout = RU;
    rejected(&h.state, &word);
}

#[test]
fn allowed_exact_target_overrides_a_dictionary_word_and_short_min_length() {
    let mut dict_word = typing();
    set_rules(&mut dict_word, vec![use_rule("hello", "ru+mac")]);
    dict_word.type_keys(&HELLO);
    dict_word.type_keys(&[KEY_SPACE]);
    assert_eq!(
        take_calls(&dict_word),
        [Backspace(6), Text("руддщ ".into())]
    );
    assert_eq!(dict_word.state.current_layout, RU);

    // Default min_word_len is 3, yet an exact target opts "z" in.
    let mut short_word = typing();
    assert_eq!(short_word.state.cfg.detection.min_word_len, 3);
    set_rules(&mut short_word, vec![use_rule("z", "ru+mac")]);
    short_word.type_keys(&[KEY_Z, KEY_SPACE]);
    assert_eq!(take_calls(&short_word), [Backspace(2), Text("я ".into())]);
    assert_eq!(short_word.state.current_layout, RU);
}

#[test]
fn pair_filter_disabled_rule_and_missing_target_block_auto_correction() {
    let mut blocked_pair = typing_with_german();
    blocked_pair.state.cfg.layouts.pairs = vec![["us".into(), "de".into()]];
    blocked_pair.state.buffer = build_buffer(
        &blocked_pair.state.cfg,
        &blocked_pair.state.layouts,
        blocked_pair.state.current_layout,
    );
    assert!(blocked_pair.state.layouts.iter().any(|l| l.id == GERMAN));
    set_rules(&mut blocked_pair, vec![use_rule("ghbdtn", "ru+mac")]);
    blocked_pair.type_keys(&GHBDTN);
    blocked_pair.type_keys(&[KEY_SPACE]);
    assert!(take_calls(&blocked_pair).is_empty());
    assert!(blocked_pair.switches.lock().unwrap().is_empty());
    assert_eq!(blocked_pair.state.current_layout, US);

    let mut disabled = typing();
    let mut rule = use_rule("hello", "ru+mac");
    rule.enabled = false;
    set_rules(&mut disabled, vec![rule]);
    disabled.type_keys(&HELLO);
    disabled.type_keys(&[KEY_SPACE]);
    assert!(take_calls(&disabled).is_empty());
    assert!(disabled.switches.lock().unwrap().is_empty());

    // A missing target fails closed to Keep even when dictionaries match.
    let mut missing = typing();
    set_rules(&mut missing, vec![use_rule("ghbdtn", "missing")]);
    missing.type_keys(&GHBDTN);
    missing.type_keys(&[KEY_SPACE]);
    assert!(take_calls(&missing).is_empty());
    assert!(missing.switches.lock().unwrap().is_empty());
}

#[test]
fn prefix_keep_overrides_an_exact_target_regardless_of_rule_order() {
    let prefix = keep_prefix("hel");
    let exact = use_rule("hello", "ru+mac");
    for entries in [[prefix.clone(), exact.clone()], [exact.clone(), prefix]] {
        let mut h = typing();
        set_rules(&mut h, entries.into());
        h.type_keys(&HELLO);
        h.type_keys(&[KEY_SPACE]);
        assert!(take_calls(&h).is_empty());
        assert!(h.switches.lock().unwrap().is_empty());
        assert_eq!(h.state.current_layout, US);
    }

    let mut h = typing();
    let mut disabled_prefix = keep_prefix("hel");
    disabled_prefix.enabled = false;
    set_rules(&mut h, vec![disabled_prefix, exact]);
    h.type_keys(&HELLO);
    h.type_keys(&[KEY_SPACE]);
    assert_eq!(take_calls(&h), [Backspace(6), Text("руддщ ".into())]);
    assert_eq!(h.state.current_layout, RU);
}

#[test]
fn two_auto_undos_offer_across_case_and_trailing_punctuation_but_not_phrases() {
    let mut h = typing();
    h.state.cfg.rules.suggest_exceptions = true;
    shifted(&mut h, &GHBDTN[..1]);
    h.type_keys(&GHBDTN[1..]);
    h.type_keys(&[KEY_DOT, KEY_SPACE]);
    assert_eq!(take_calls(&h), [Backspace(8), Text("Привет. ".into())]);
    assert_eq!(undo(&mut h.state).unwrap(), "undone");
    assert!(h.state.suggestions.pending(Instant::now()).is_none());
    let _ = take_calls(&h);

    shifted(&mut h, &GHBDTN);
    shifted(&mut h, &[KEY_BANG]);
    assert_eq!(take_calls(&h), [Backspace(7), Text("ПРИВЕТ!".into())]);
    assert_eq!(undo(&mut h.state).unwrap(), "undone");
    let (id, word) = h
        .state
        .suggestions
        .pending(Instant::now())
        .expect("two matching auto undos must create an offer");
    assert_ne!(id, 0);
    assert_eq!(word, "GHBDTN");

    let mut phrase = typing_with_hochu();
    phrase.state.cfg.rules.suggest_exceptions = true;
    for _ in 0..2 {
        phrase.type_keys(&[KEY_Z, KEY_SPACE]);
        phrase.type_keys(&HOCHU);
        phrase.type_keys(&[KEY_SPACE]);
        assert_eq!(take_calls(&phrase), [Backspace(7), Text("я хочу ".into())]);
        assert_eq!(undo(&mut phrase.state).unwrap(), "undone");
        let _ = take_calls(&phrase);
    }
    assert!(phrase.state.suggestions.pending(Instant::now()).is_none());
}

fn with_suggestions(entries: Vec<Rule>) -> (TestHarness, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut h = typing();
    h.state.config_path = Some(dir.path().join("config.toml"));
    h.state.cfg.rules.suggest_exceptions = true;
    set_rules(&mut h, entries);
    kbd53_config::set_rules(
        h.state.config_path.as_deref(),
        &kbd53_config::RulesConfig::default(),
        &h.state.cfg.rules,
    )
    .unwrap();
    (h, dir)
}

fn offer_after_undos(h: &mut TestHarness) -> u64 {
    for _ in 0..2 {
        h.type_keys(&GHBDTN);
        h.type_keys(&[KEY_SPACE]);
        assert_eq!(take_calls(h), [Backspace(7), Text("привет ".into())]);
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert_eq!(take_calls(h), [Backspace(7), Text("ghbdtn ".into())]);
    }
    h.state.suggestions.pending(Instant::now()).unwrap().0
}

#[test]
fn session_change_expires_both_the_offer_and_its_undo_count() {
    let (mut h, _dir) = with_suggestions(Vec::new());
    let id = offer_after_undos(&mut h);
    let initial = std::fs::read(h.state.config_path.as_ref().unwrap()).unwrap();
    let (wake, events) = bounded(1);
    h.state.session_changes = events;
    wake.send(()).unwrap();
    assert!(h.state.offer_action(OfferAction::Review, id).is_err());
    h.state.session_changes.try_recv().unwrap();
    h.state.reset_session();
    assert!(h.state.suggestions.pending(Instant::now()).is_none());
    assert!(h.state.offer_action(OfferAction::Accept, id).is_err());
    assert_eq!(
        std::fs::read(h.state.config_path.as_ref().unwrap()).unwrap(),
        initial
    );
    // The next two undos still produce a fresh, independent offer.
    h.type_keys(&GHBDTN);
    h.type_keys(&[KEY_SPACE]);
    undo(&mut h.state).unwrap();
    assert!(h.state.suggestions.pending(Instant::now()).is_none());
    h.type_keys(&GHBDTN);
    h.type_keys(&[KEY_SPACE]);
    undo(&mut h.state).unwrap();
    assert_ne!(h.state.suggestions.pending(Instant::now()).unwrap().0, id);
}

#[test]
fn input_example_refreshes_after_accepting_an_exception_and_reloading() {
    let (mut h, _dir) = with_suggestions(Vec::new());
    assert_eq!(h.state.input_example(Some(US), true), "ru");
    let id = offer_after_undos(&mut h);
    h.state.offer_action(OfferAction::Accept, id).unwrap();
    assert_eq!(h.state.input_example(Some(US), true), "none");
    kbd53_config::set_rules(
        h.state.config_path.as_deref(),
        &h.state.cfg.rules,
        &kbd53_config::RulesConfig::default(),
    )
    .unwrap();
    h.state.reload().unwrap();
    assert_eq!(h.state.input_example(Some(US), true), "ru");
}

#[test]
fn accept_keeps_one_exact_word_without_editing_a_prefix_or_other_target() {
    for reuse_disabled in [false, true] {
        let mut prefix = use_rule("GHBDTN", "ru+mac");
        prefix.prefix = true;
        let unrelated = use_rule("hello", "ru+mac");
        let mut entries = vec![prefix.clone(), unrelated.clone()];
        let spelling = if reuse_disabled {
            let mut exact = use_rule("GhBdTn", "ru+mac");
            exact.enabled = false;
            entries.push(exact);
            "GhBdTn"
        } else {
            "ghbdtn"
        };
        let (mut h, _dir) = with_suggestions(entries);
        let id = offer_after_undos(&mut h);
        assert_eq!(
            h.state.offer_action(OfferAction::Accept, id).unwrap(),
            "accepted"
        );
        assert!(h.state.offer_action(OfferAction::Accept, id).is_err());
        assert!(h.state.suggestions.pending(Instant::now()).is_none());
        let saved = kbd53_config::load(h.state.config_path.as_deref()).unwrap();
        assert_eq!(
            saved.rules.entries,
            [prefix, unrelated, Rule::keep(spelling.into())]
        );
        assert_eq!(saved.rules, h.state.cfg.rules);
        assert!(saved.rules.suggest_exceptions);

        // The new rule must take effect before the next reload.
        h.type_keys(&GHBDTN);
        h.type_keys(&[KEY_SPACE]);
        assert!(take_calls(&h).is_empty());
        assert_eq!(h.state.current_layout, US);
    }
}

#[test]
fn only_the_live_offer_can_be_reviewed_dismissed_or_accepted() {
    let (mut h, _dir) = with_suggestions(Vec::new());
    let path = h.state.config_path.clone().unwrap();
    let original = std::fs::read(&path).unwrap();
    let rules = h.state.cfg.rules.clone();
    let past = Instant::now() - Duration::from_secs(300);
    for _ in 0..2 {
        h.state.suggestions.note("previous", US, RU, past);
    }
    let stale = h.state.suggestions.pending(past).unwrap().0;
    assert!(h.state.offer_action(OfferAction::Accept, stale).is_err());
    let id = offer_after_undos(&mut h);
    for action in [
        OfferAction::Review,
        OfferAction::Dismiss,
        OfferAction::Accept,
    ] {
        assert!(h.state.offer_action(action, stale).is_err());
    }
    assert_eq!(
        h.state.offer_action(OfferAction::Review, id).unwrap(),
        "ghbdtn"
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(h.state.cfg.rules, rules);
    assert_eq!(
        h.state.offer_action(OfferAction::Dismiss, id).unwrap(),
        "dismissed"
    );
    assert!(h.state.offer_action(OfferAction::Accept, id).is_err());
    assert!(h.state.offer_action(OfferAction::Dismiss, id).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(h.state.cfg.rules, rules);
    assert!(take_calls(&h).is_empty());
}

#[test]
fn failed_accept_preserves_external_changes_and_the_live_offer() {
    let (mut h, _dir) = with_suggestions(Vec::new());
    let id = offer_after_undos(&mut h);
    let path = h.state.config_path.clone().unwrap();
    let before = h.state.cfg.rules.clone();
    let mut external = before.clone();
    external.entries.push(keep_prefix("other"));
    kbd53_config::set_rules(Some(&path), &before, &external).unwrap();
    assert!(h.state.offer_action(OfferAction::Accept, id).is_err());
    assert_eq!(h.state.cfg.rules, before);
    assert_eq!(kbd53_config::load(Some(&path)).unwrap().rules, external);
    assert_eq!(
        h.state.suggestions.pending(Instant::now()),
        Some((id, "ghbdtn"))
    );
}
