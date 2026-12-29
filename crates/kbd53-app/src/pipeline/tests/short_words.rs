use super::*;
use kbd53_core::detector::{RuleAction, WordRules};

fn enabled() -> TestHarness {
    let mut h = typing();
    h.state.cfg.general.short_words = true;
    for (id, words) in [
        (US, "b c d e f j r z plan hello web pdf quiz"),
        (
            RU,
            "я не ты он и а в с к о у но хочу привет мир как мире тобой дому меня",
        ),
    ] {
        h.state
            .set_dictionary(id, words.split_whitespace().map(str::to_owned).collect());
    }
    h
}

// No synthetic timeout between words. The real input loop only commits
// the last pending plan after a quiet interval.
fn type_us(h: &mut TestHarness, text: &str) {
    for ch in text.chars() {
        let (code, shift) = h.state.layouts[0].map.encode(ch).unwrap();
        h.key(
            code,
            EventKind::Press,
            if shift {
                ModState::SHIFT
            } else {
                ModState::NONE
            },
        );
        h.key(code, EventKind::Release, ModState::NONE);
    }
}

fn expect_edit(h: &mut TestHarness, input: &str, replaced: &str, result: &str) {
    type_us(h, input);
    h.state.finish_pending().unwrap();
    assert_eq!(
        *h.calls.lock().unwrap(),
        [
            Backspace(replaced.chars().count() as u32),
            Text(result.into())
        ],
        "{input:?}"
    );
    assert_eq!(h.state.current_layout, RU, "{input:?}");
}

#[test]
fn enabling_auto_or_short_words_cannot_reuse_a_letter_from_before_the_change() {
    for (command, changed) in [
        ("AUTO ON", false),
        ("AUTO ON", true),
        ("SHORT-WORDS ON", false),
        ("SHORT-WORDS ON", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut h = enabled();
        h.state.config_path = Some(dir.path().join("config.toml"));
        if changed {
            if command == "AUTO ON" {
                h.state.cfg.general.auto = false;
            } else {
                h.state.cfg.general.short_words = false;
            }
        }
        type_us(&mut h, "b ");
        assert!(h.command(command).starts_with("OK"));
        if changed {
            expect_edit(&mut h, "ghbdtn ", "ghbdtn ", "привет ");
        } else {
            expect_edit(&mut h, "ghbdtn ", "b ghbdtn ", "и привет ");
        }
    }
}

#[test]
fn short_words_wait_for_independent_dictionary_evidence() {
    for input in [
        "b ",
        "f ",
        "f ns ",
        "b z ",
        "b yt ",
        "b abc ",
        "b hello ",
        "ghbdtn b ",
        "ghbdtn b hello ",
    ] {
        let mut h = enabled();
        type_us(&mut h, input);
        h.state.finish_pending().unwrap();
        assert!(h.calls.lock().unwrap().is_empty(), "{input}");
        assert!(h.switches.lock().unwrap().is_empty(), "{input}");
        assert!(h.state.undo.is_none(), "{input}");
    }
    let mut h = enabled();
    type_us(&mut h, "b ");
    h.state.finish_pending().unwrap();
    assert_eq!(h.state.current_layout, US);
    expect_edit(&mut h, "ghbdtn ", "b ghbdtn ", "и привет ");
}

#[test]
fn a_confirmed_phrase_is_one_edit_with_one_undo() {
    for (input, text) in [
        ("b ghbdtn ", "и привет "),
        ("F rfr ", "А как "),
        ("d vbht ", "в мире "),
        ("c nj,jq ", "с тобой "),
        ("r ljve ", "к дому "),
        ("J vbht ", "О мире "),
        ("e vtyz ", "у меня "),
        ("b z [jxe ", "и я хочу "),
        ("b z yt [jxe ", "и я не хочу "),
        ("b d vbh ", "и в мир "),
        ("b Ghbdtn! ", "и Привет! "),
        ("ghbdtn b vbh ", "привет и мир "),
        ("ghbdtn f z [jxe ", "привет а я хочу "),
        ("b ghbdtn b vbh ", "и привет и мир "),
    ] {
        let mut h = enabled();
        h.state.cfg.rules.suggest_exceptions = true;
        expect_edit(&mut h, input, input, text);
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert_eq!(h.state.current_layout, US);
        assert_eq!(
            &h.calls.lock().unwrap()[2..],
            [Backspace(text.chars().count() as u32), Text(input.into())]
        );
        assert!(h.state.undo.is_none());
        type_us(&mut h, input);
        h.state.finish_pending().unwrap();
        assert_eq!(undo(&mut h.state).unwrap(), "undone");
        assert!(h.state.suggestions.pending(Instant::now()).is_none());
    }
}

struct Caret(Option<bool>);

impl ActiveAppObserver for Caret {
    fn focus(&mut self) -> Result<Focus, PlatformError> {
        Ok(Focus::default())
    }

    fn typing_matches(
        &mut self,
        _: &Focus,
        length: usize,
        minimum: usize,
        from_start: bool,
        _: Instant,
    ) -> Result<Option<bool>, PlatformError> {
        assert_eq!(length, if from_start { 9 } else { 13 });
        assert_eq!(minimum, if from_start { 7 } else { 4 });
        self.0
            .map(Some)
            .ok_or_else(|| PlatformError::Unavailable("unsafe range".into()))
    }
}

#[test]
fn check_the_live_caret_once_the_final_space_has_settled() {
    let mut h = enabled();
    // Ordinary words need no additional desktop round trip.
    h.state.window = Box::new(Caret(None));
    expect_edit(&mut h, "ghbdtn ", "ghbdtn ", "привет ");
    let mut h = enabled();
    h.state.window = Box::new(Caret(None));
    expect_edit(&mut h, "ghbdtn vbh ", "ghbdtn vbh ", "привет мир ");

    let mut h = enabled();
    h.state.run_start = RunStart::Unknown;
    type_us(&mut h, "b ghbdtn ");
    h.state.window = Box::new(Caret(Some(true)));
    expect_edit(&mut h, "", "b ghbdtn ", "и привет ");

    let mut h = enabled();
    type_us(&mut h, "b ghbdtn ");
    h.state.window = Box::new(Caret(Some(false)));
    expect_edit(&mut h, "", "ghbdtn ", "привет ");
    undo(&mut h.state).unwrap();
    assert_eq!(
        h.calls.lock().unwrap().last(),
        Some(&Text("ghbdtn ".into()))
    );

    let mut h = enabled();
    type_us(&mut h, "b ghbdtn ");
    h.state.window = Box::new(Caret(None));
    assert!(h.state.finish_pending().is_err());
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(h.switches.lock().unwrap().is_empty());
    assert!(h.state.undo.is_none());
}

#[test]
fn verify_the_middle_word_even_after_an_earlier_english_word() {
    for before in ["", "hello "] {
        let mut h = enabled();
        h.state.run_start = RunStart::Unknown;
        type_us(&mut h, before);
        h.state.window = Box::new(Caret(Some(true)));
        expect_edit(&mut h, "ghbdtn b vbh ", "ghbdtn b vbh ", "привет и мир ");

        let mut h = enabled();
        type_us(&mut h, before);
        h.state.window = Box::new(Caret(Some(false)));
        expect_edit(&mut h, "ghbdtn b vbh ", "vbh ", "мир ");
        undo(&mut h.state).unwrap();
        assert_eq!(h.calls.lock().unwrap().last(), Some(&Text("vbh ".into())));
    }
}

#[test]
fn only_eligible_left_words_remain_in_the_pending_phrase() {
    for (enabled_flag, forced, input, limit, keep) in [
        (true, false, "ghbdtn b ", 32, true),
        (false, false, "ghbdtn b ", 32, false),
        (true, true, "ghbdtn b ", 32, false),
        (true, false, "ghbdtn!b ", 32, false),
        (true, false, "ghbdtn b ", 6, false),
    ] {
        let mut h = enabled();
        h.state.cfg.general.short_words = enabled_flag;
        h.state.cfg.detection.max_word_len = limit;
        if forced {
            let mut rules = WordRules::default();
            rules.insert("ghbdtn", false, RuleAction::Use(RU));
            h.state.detector.set_rules(rules);
        }
        type_us(&mut h, input);
        assert_eq!(h.state.overlap.is_some(), keep, "{input} {limit} {forced}");
        assert!(h.state.pending.is_none());
    }
    let mut h = enabled();
    h.state.cfg.detection.max_word_len = 6;
    expect_edit(&mut h, "b ghbdtn ", "ghbdtn ", "привет ");
}

#[test]
fn the_prefix_cannot_override_a_disabled_pair_or_an_ambiguous_result() {
    for duplicate in [false, true] {
        let mut h = enabled();
        let mut other = h.state.layouts[1].clone();
        other.id = LayoutId(2);
        other.code = "de".into();
        other.display_name = "de".into();
        other.language = "de".into();
        if duplicate {
            h.state.set_dictionary(other.id, ["привет".into()].into());
        } else {
            h.state.cfg.layouts.pairs = vec![["us".into(), "de".into()]];
        }
        h.state.layouts.push(other);
        h.state.buffer = build_buffer(&h.state.cfg, &h.state.layouts, US);
        type_us(&mut h, "b ghbdtn ");
        h.state.finish_pending().unwrap();
        assert!(h.calls.lock().unwrap().is_empty());
        assert!(h.switches.lock().unwrap().is_empty());
    }
}

#[test]
fn queued_typing_and_navigation_veto_an_entire_phrase() {
    for input in ["b ghbdtn ", "ghbdtn b vbh "] {
        for key in [105, 15, 28, RawKeyEvent::POINTER] {
            let mut h = enabled();
            type_us(&mut h, input);
            assert!(h.state.pending.is_some());
            h.type_keys(&[key]);
            assert!(h.calls.lock().unwrap().is_empty());
            assert!(h.switches.lock().unwrap().is_empty());
        }
        let mut h = enabled();
        type_us(&mut h, input);
        h.state.latest.fetch_add(1, Ordering::Release);
        h.state.finish_pending().unwrap();
        assert!(h.calls.lock().unwrap().is_empty());
        assert!(h.switches.lock().unwrap().is_empty());
    }
}

#[test]
fn a_manual_shortcut_keeps_its_scope() {
    let mut h = enabled();
    h.state.cfg.general.hotkey = Hotkey::F12;
    h.state.cfg.general.cycle_word = true;
    type_us(&mut h, "b ");
    h.type_keys(&[F12]);
    assert_eq!(*h.calls.lock().unwrap(), [Backspace(2), Text("и ".into())]);
    for restore in [true, false] {
        let mut h = enabled();
        h.state.cfg.general.cycle_word = true;
        h.state.cfg.detection.return_layout_after_retype = restore;
        type_us(&mut h, "ghbdtn b vbh ");
        h.state.finish_pending().unwrap();
        assert_eq!(h.state.current_layout, if restore { US } else { RU });
        h.type_keys(&[PAUSE, PAUSE]);
        assert_eq!(
            *h.calls.lock().unwrap(),
            [
                Backspace(13),
                Text("привет и мир ".into()),
                Backspace(4),
                Text("vbh ".into()),
                Backspace(4),
                Text("мир ".into()),
            ]
        );
    }
}

#[test]
fn automatic_prefixes_never_assume_reset_means_an_empty_field() {
    for (head, tail) in [("qui", "z"), ("we", "b"), ("pd", "f"), ("pr", "ns")] {
        for reset in [102, 107, 15, 105, 1, RawKeyEvent::POINTER] {
            let mut h = enabled();
            type_us(&mut h, head);
            h.type_keys(&[reset]);
            expect_edit(&mut h, &format!("{tail} ghbdtn "), "ghbdtn ", "привет ");
        }
    }
    for (head, tail) in [("qui ", "z"), ("we ", "b")] {
        let mut h = enabled();
        type_us(&mut h, head);
        h.type_keys(&[14]);
        expect_edit(&mut h, &format!("{tail} ghbdtn "), "ghbdtn ", "привет ");
    }
}

#[test]
fn only_removing_select_all_proves_a_fresh_start_without_metadata() {
    for start in [28, 96] {
        let mut h = enabled();
        type_us(&mut h, "hello ");
        h.type_keys(&[start]);
        expect_edit(&mut h, "b ghbdtn ", "ghbdtn ", "привет ");
    }
    let mut h = enabled();
    type_us(&mut h, "hello ");
    h.key(30, EventKind::Press, ModState::CTRL);
    h.key(30, EventKind::Release, ModState::NONE);
    h.type_keys(&[14]);
    expect_edit(&mut h, "b ghbdtn ", "b ghbdtn ", "и привет ");
    undo(&mut h.state).unwrap();
    h.calls.lock().unwrap().clear();
    expect_edit(&mut h, "b ghbdtn ", "ghbdtn ", "привет ");
}

#[test]
fn short_words_use_the_configured_pause_up_to_two_seconds() {
    for (idle, limit) in [(500, 500), (2000, 2000), (5000, 2000)] {
        let mut h = enabled();
        h.state.cfg.detection.idle_reset_ms = idle;
        type_us(&mut h, "ghbdtn b ");
        let deadline = h.state.sentence_last_event.unwrap() + Duration::from_millis(limit);
        h.state.limit_short_history(deadline);
        assert!(h.state.overlap.is_some());
        assert_eq!(h.state.short_floor, 0);
        h.state
            .limit_short_history(deadline + Duration::from_nanos(1));
        assert!(h.state.overlap.is_none());
        assert_eq!(h.state.short_floor, 9);
    }
}

#[test]
fn a_backspace_after_a_pause_cannot_revive_an_earlier_letter() {
    let mut h = enabled();
    h.state.cfg.detection.idle_reset_ms = 5000;
    h.state.buffer = build_buffer(&h.state.cfg, &h.state.layouts, US);
    type_us(&mut h, "b gx");
    h.state.sentence_last_event = Some(Instant::now() - Duration::from_millis(2100));
    h.type_keys(&[14]);
    expect_edit(&mut h, "hbdtn ", "ghbdtn ", "привет ");
}

#[test]
fn only_the_intended_adjacent_typing_is_eligible() {
    let mut h = enabled();
    type_us(&mut h, "b");
    h.state.sentence_last_event = Some(Instant::now() - Duration::from_millis(2100));
    expect_edit(&mut h, " ghbdtn ", "ghbdtn ", "привет ");
    for input in [
        "plan b ",
        "plan Z ",
        "plan z ",
        "x = b ",
        "x = z ",
        "b  ",
        "b, ",
        "ghbdtn  b ",
        "ghbdtn b  ",
    ] {
        let mut h = enabled();
        type_us(&mut h, input);
        expect_edit(&mut h, "ghbdtn ", "ghbdtn ", "привет ");
    }
    for prefix in ["b ", "z ", "yj ", "ghbdtn b "] {
        let mut h = enabled();
        type_us(&mut h, prefix);
        h.state.sentence_last_event = Some(Instant::now() - Duration::from_millis(2100));
        expect_edit(&mut h, "ghbdtn ", "ghbdtn ", "привет ");
    }
}

#[test]
fn default_mode_and_personal_rules_limit_the_automatic_range() {
    let mut h = typing();
    assert!(!h.state.cfg.general.short_words);
    expect_edit(&mut h, "b ghbdtn ", "ghbdtn ", "привет ");
    for (pattern, action, input) in [
        ("b", RuleAction::Keep, "b ghbdtn "),
        ("b", RuleAction::Keep, "ghbdtn b ghbdtn "),
        ("ghbdtn", RuleAction::Use(RU), "b ghbdtn "),
        ("ghbdtn", RuleAction::Use(RU), "ghbdtn b ghbdtn "),
        ("vbh", RuleAction::Keep, "vbh b ghbdtn "),
        ("ghbdtn", RuleAction::Use(RU), "vbh b ghbdtn "),
    ] {
        let mut h = enabled();
        let mut rules = WordRules::default();
        rules.insert(pattern, false, action);
        h.state.detector.set_rules(rules);
        expect_edit(&mut h, input, "ghbdtn ", "привет ");
    }
    for automatic in [false, true] {
        let mut h = enabled();
        let mut rules = WordRules::default();
        rules.insert("gh", true, RuleAction::Keep);
        h.state.detector.set_rules(rules);
        h.state.cfg.general.auto = automatic;
        type_us(&mut h, "b ghbdtn ");
        h.state.finish_pending().unwrap();
        assert!(h.calls.lock().unwrap().is_empty());
    }
}
