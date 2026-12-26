//! Offline feasibility check. No event tap, injection, user data or daemon.
//! Run with cargo run --release --offline --locked -p kbd53-app --example early_correction

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("This offline experiment requires Linux XKB maps.");
}

#[cfg(target_os = "linux")]
fn main() {
    linux::run();
}

#[cfg(target_os = "linux")]
#[path = "early_correction/control.rs"]
mod control;
#[cfg(target_os = "linux")]
#[path = "early_correction/evidence.rs"]
mod evidence;

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashSet;
    use std::hint::black_box;
    use std::time::Instant;

    use super::control;
    use super::evidence::{Model, Policy};
    use kbd53_config::{Config, Rule};
    use kbd53_core::buffer::BufferConfig;
    use kbd53_core::layout::{retype_word, KeyRoles};
    use kbd53_core::rules::Dictionaries;
    use kbd53_core::{
        Decision, Detector, EventKind, KeyEvent, KeystrokeBuffer, Layout, LayoutId, ModState,
    };

    const WORDS: [&str; 2] = [
        include_str!("../../../dicts/en.txt"),
        include_str!("../../../dicts/ru.txt"),
    ];
    // Frozen before measuring. Replay each phrase token with the intended
    // and opposite keyboard. Never add these examples to the dictionary.
    const PHRASES: [&str; 2] = [
        "Hello everyone please check the keyboard layout before sending this message
         we need another example for tomorrow morning
         my friend works from home every Friday
         open the window and switch to Russian
         this sentence contains unusual vocabulary
         save your changes and restart the computer
         thank you for reading the documentation",
        "Привет всем сегодня хорошая погода и можно погулять
         я хочу написать небольшое сообщение на русском языке
         переключите раскладку клавиатуры перед отправкой письма
         утром нужно проверить почту и обновить программу
         это простой пример для проверки работы словаря
         спасибо за помощь до встречи завтра
         вечером мы будем читать интересную книгу",
    ];
    // Always preserve these literals. A plausible wrong-layout prefix can
    // grow into an identifier, a hostname or a name unknown to a dictionary.
    const LITERALS: [&str; 2] = [
        "Alice Robert Charlotte Hendrix McDonald OpenAI Linux PostgreSQL
         parseToken HTTPServer user_id v2beta git@github.com example.org
         https://example.org/docs?lang=en ghbdtn.local ghbdtn_config
         ghbdtnDebug ghbdtn42 ghbdtXYZ ghbd-2026 ghbdtn@example.org",
        "Алексей Марина Екатерина Дмитрий Санкт-Петербург Яндекс Москва
         переменнаяИмя путь_к_файлу файл42 пример.рф
         руддщ.рф руддщДанные руддщ_тест руддщ123 рудд-версия",
    ];

    const PAUSE_MS: u64 = 150;
    type Stroke = (u32, bool);

    fn layout(id: u32, code: &str, language: &str) -> Layout {
        Layout {
            id: LayoutId(id),
            code: code.split('+').next().unwrap().into(),
            display_name: code.into(),
            language: language.into(),
            map: kbd53_linux::keymap::build_for_code(code).expect("XKB map unavailable"),
        }
    }

    fn encode(layout: &Layout, text: &str) -> Vec<Stroke> {
        text.chars()
            .map(|ch| layout.map.encode(ch).expect("unmapped fixture"))
            .collect()
    }

    // No terminator or future keystrokes are available to this decision.
    fn propose(
        cfg: &Config,
        maps: &[Layout],
        model: &Model,
        source: usize,
        typed: &str,
        keys: &[Stroke],
    ) -> Option<usize> {
        if !cfg.general.auto
            || cfg.general.paused
            || !cfg.detection.allow_retype
            || cfg.detection.return_layout_after_retype
            || keys.len() < cfg.detection.min_word_len.max(4)
            || keys.len() > cfg.detection.max_word_len
            || typed
                .chars()
                .enumerate()
                .any(|(i, c)| !c.is_alphabetic() || (i > 0 && c.is_uppercase()))
        {
            return None;
        }
        let language = |l: &Layout| usize::from(l.language == "ru");
        let from = &maps[source];
        let text = typed.to_lowercase();
        if model.source_prefix(language(from), &text)
            || cfg.rules.entries.iter().filter(|r| r.enabled).any(|r| {
                let pattern = r.pattern.to_lowercase();
                pattern.starts_with(&text) || (r.prefix && text.starts_with(&pattern))
            })
        {
            return None;
        }
        let mut winner = None;
        for (i, to) in maps.iter().enumerate() {
            if i == source
                || !cfg.layouts.allows_pair(
                    (&from.code, &from.display_name),
                    (&to.code, &to.display_name),
                )
            {
                continue;
            }
            let prefix = retype_word(keys, &to.map)?.to_lowercase();
            match model.candidate(language(from), &text, language(to), &prefix) {
                Some(true) if winner.is_none() => winner = Some(i),
                Some(_) => return None,
                None => {}
            }
        }
        winner
    }

    #[derive(Default)]
    struct Stats {
        samples: usize,
        wrong: usize,
        fixed: usize,
        false_edits: usize,
        combined: usize,
        combined_false: usize,
        new_false: usize,
        early: usize,
        early_false: usize,
        two_ahead: usize,
        possible: usize,
        cancellations: usize,
        lead_ms: Vec<u64>,
        lookup_ns: Vec<u128>,
    }

    struct Replay {
        maps: [Layout; 2],
        model: Model,
        roles: KeyRoles,
        detector: Detector,
        cfg: Config,
    }

    struct Token {
        word: String,
        source: usize,
        intended: usize,
        phase: usize,
    }

    fn add(set: &mut Vec<Token>, word: &str, source: usize, intended: usize) {
        set.push(Token {
            word: word.into(),
            source,
            intended,
            phase: set.len() + 1,
        });
    }

    fn gap(phase: usize, i: usize) -> u64 {
        if (phase + i) % 5 == 0 {
            200
        } else {
            80
        }
    }

    impl Replay {
        fn measure(&self, set: &[Token], shift: usize) -> Stats {
            let mut stats = Stats::default();
            for token in set {
                self.sample(&mut stats, token, token.phase + shift);
            }
            stats
        }

        fn sample(&self, stats: &mut Stats, token: &Token, phase: usize) {
            let (source, intended) = (token.source, token.intended);
            stats.samples += 1;
            stats.wrong += usize::from(source != intended);
            // Each token ends with a real, scheduled space event for the baseline.
            let expected = format!("{} ", token.word);
            let keys = encode(&self.maps[intended], &expected);
            let mut buffer = KeystrokeBuffer::new(
                BufferConfig {
                    min_word_len: 1,
                    ..Default::default()
                },
                self.roles.clone(),
            );
            let mut typed = String::new();
            let mut baseline = None;
            let mut pending = None;
            let mut early = None;
            let start = Instant::now();
            let mut now = 0;
            for (i, &(code, shift)) in keys.iter().enumerate() {
                if let Some((target, due)) = pending.take() {
                    if due < now {
                        early = Some((target, i, due));
                    } else {
                        stats.cancellations += 1;
                    }
                }
                let from = &self.maps[source];
                let ch = from.map.decode(code, shift).expect("unmapped source");
                typed.push(ch);
                let event = KeyEvent {
                    timestamp: start + std::time::Duration::from_millis(now),
                    kind: EventKind::Press,
                    layout: from.id,
                    raw_code: code,
                    text: Some(ch),
                    modifiers: if shift {
                        ModState::SHIFT
                    } else {
                        ModState::empty()
                    },
                };
                if let Some(span) = buffer.push(&event) {
                    if let Decision::Switch {
                        to,
                        backspaces,
                        retype,
                        ..
                    } = self.detector.decide(&span, &self.maps)
                    {
                        let target = &self.maps[to.0 as usize];
                        let mut result: String = typed.chars().take(i - backspaces).collect();
                        result.push_str(&retype);
                        result.push(span.separator_in(target).unwrap());
                        result.push_str(&retype_word(&keys[i + 1..], &target.map).unwrap());
                        baseline = Some(result == expected && target.id == self.maps[intended].id);
                        break;
                    }
                }
                if ch != ' ' && early.is_none() {
                    let timer = Instant::now();
                    let choice = black_box(propose(
                        &self.cfg,
                        &self.maps,
                        &self.model,
                        source,
                        &typed,
                        &keys[..=i],
                    ));
                    stats.lookup_ns.push(timer.elapsed().as_nanos());
                    pending = choice.map(|target| (target, now + PAUSE_MS));
                }
                if ch != ' ' {
                    // Stagger the longer gap by token number, independently of spelling.
                    now += gap(phase, i);
                }
            }
            // Post-hoc timing ceiling, independent of the model. Never pass
            // the number of remaining keys or future gaps into propose().
            if source != intended
                && (4..=keys.len().saturating_sub(3)).any(|n| gap(phase, n - 1) > PAUSE_MS)
            {
                stats.possible += 1;
            }
            // Best case: a successful early switch renders every remaining
            // physical stroke in that layout, with no second automatic edit.
            let combined = early
                .map(|(target, count, due)| {
                    let correct = target == intended
                        && retype_word(&keys, &self.maps[target].map).unwrap() == expected;
                    if correct {
                        stats.early += 1;
                        stats.two_ahead += usize::from(keys.len() - 1 - count >= 2);
                        stats.lead_ms.push(now - due);
                    } else {
                        stats.early_false += 1;
                    }
                    correct
                })
                .or(baseline);
            stats.fixed += usize::from(baseline == Some(true));
            stats.false_edits += usize::from(baseline == Some(false));
            stats.combined += usize::from(combined == Some(true));
            stats.combined_false += usize::from(combined == Some(false));
            stats.new_false += usize::from(combined == Some(false) && baseline != Some(false));
        }
    }

    fn report(name: &str, s: &mut Stats) {
        s.lookup_ns.sort_unstable();
        s.lead_ms.sort_unstable();
        let p95 = s.lookup_ns[(95 * s.lookup_ns.len()).div_ceil(100) - 1];
        let gain = s
            .lead_ms
            .get(s.lead_ms.len() / 2)
            .copied()
            .unwrap_or_default();
        let rate = 100.0 * s.two_ahead as f64 / s.wrong as f64;
        println!(
            "{name}: tokens={} wrong_layout={} preserve={}",
            s.samples,
            s.wrong,
            s.samples - s.wrong
        );
        println!("  boundary: correct={} false={}", s.fixed, s.false_edits);
        println!(
            "  early or boundary: correct={} false={} new_false={}",
            s.combined, s.combined_false, s.new_false
        );
        println!("  early: correct={} false={} >=2_keys_ahead={} ({rate:.2}%) timing_ceiling={} median_lead_ms={gain}",
            s.early, s.early_false, s.two_ahead, s.possible);
        println!(
            "  fresh_input_cancellations={} lookup_samples={} lookup_p95_ns={p95}",
            s.cancellations,
            s.lookup_ns.len()
        );
        let pass = 10 * s.two_ahead >= s.wrong && s.new_false == 0 && p95 < 1_000_000;
        println!("  meets_thresholds_on_this_set={pass}");
    }

    fn checks(replay: &Replay) {
        let mut cfg = Config::default();
        let mut maps = replay.maps.to_vec();
        let test = |cfg: &Config, maps: &[Layout], text: &str| {
            propose(cfg, maps, &replay.model, 0, text, &encode(&maps[0], text))
        };
        assert_eq!(test(&cfg, &maps, "ghj"), None);
        if replay.model.policy == Policy::Open {
            assert_eq!(test(&cfg, &maps, "ghbd"), Some(1)); // Several open completions.
            assert_eq!(test(&cfg, &maps, "ghbdtn"), None); // A complete word.
        } else {
            assert_eq!(test(&cfg, &maps, "ghbd"), None); // Multiple completions.
        }
        assert_eq!(test(&cfg, &maps, "ghju"), Some(1));
        maps.push(layout(2, "ru+mac", "ru"));
        assert_eq!(test(&cfg, &maps, "ghju"), None); // Two possible targets.
        cfg.layouts.pairs.push(["us".into(), "=ru".into()]);
        assert_eq!(test(&cfg, &maps, "ghju"), Some(1));
        cfg.rules.entries.push(Rule::keep("ghjuhfvvf".into()));
        assert_eq!(test(&cfg, &maps, "ghju"), None); // A later exact rule is possible.
        cfg.rules.entries[0] = Rule {
            pattern: "gh".into(),
            prefix: true,
            target: Some("ru".into()),
            enabled: true,
        };
        assert_eq!(test(&cfg, &maps, "ghju"), None);
        cfg.rules.entries.clear();
        cfg.detection.allow_retype = false;
        assert_eq!(test(&cfg, &maps, "ghju"), None);
        cfg.detection.allow_retype = true;
        cfg.detection.return_layout_after_retype = true;
        assert_eq!(test(&cfg, &maps, "ghju"), None);
    }

    fn replay(policy: Policy) -> Replay {
        let maps = [layout(0, "us", "en"), layout(1, "ru", "ru")];
        let cfg = Config::default();
        let mut dicts = Dictionaries::new();
        for (map, list) in maps.iter().zip(WORDS) {
            dicts.insert(map.id, list.split_whitespace().map(str::to_owned).collect());
        }
        Replay {
            roles: KeyRoles::from_layouts(&maps),
            maps,
            model: Model::new(policy, WORDS),
            detector: Detector::new(dicts, cfg.detection.min_word_len),
            cfg,
        }
    }

    fn fixtures() -> (Vec<Token>, Vec<Token>, Vec<Token>) {
        let mut synthetic = Vec::new();
        let mut held = Vec::new();
        let mut control = Vec::new();
        for lang in 0..2 {
            let mut fixed: HashSet<_> = PHRASES[lang]
                .split_whitespace()
                .chain(LITERALS[lang].split_whitespace())
                .map(str::to_lowercase)
                .collect();
            for source in 0..2 {
                for word in WORDS[lang]
                    .split_whitespace()
                    .filter(|w| !fixed.contains(*w))
                {
                    add(&mut synthetic, word, source, lang);
                }
                for word in PHRASES[lang].split_whitespace() {
                    add(&mut held, word, source, lang);
                }
            }
            for literal in LITERALS[lang].split_whitespace() {
                add(&mut held, literal, lang, lang);
            }
            for word in control::PROSE[lang].split_whitespace() {
                if fixed.insert(word.to_lowercase()) {
                    for source in 0..2 {
                        add(&mut control, word, source, lang);
                    }
                }
            }
            for literal in control::PRESERVE[lang].split_whitespace() {
                if fixed.insert(literal.to_lowercase()) {
                    add(&mut control, literal, lang, lang);
                }
            }
        }
        (synthetic, held, control)
    }

    // Same physical keys, source layout and cadence, followed by an identifier
    // suffix. This tests indistinguishability, not an expected user error rate.
    fn identifiers(control: &[Token], maps: &[Layout]) -> Vec<Token> {
        control
            .iter()
            .filter(|t| t.source != t.intended)
            .map(|t| {
                let keys = encode(&maps[t.intended], &t.word);
                let rendered = retype_word(&keys, &maps[t.source].map).unwrap();
                assert_eq!(encode(&maps[t.source], &rendered), keys);
                Token {
                    word: rendered + "_1",
                    source: t.source,
                    intended: t.source,
                    phase: t.phase,
                }
            })
            .collect()
    }

    pub fn run() {
        println!("Offline US/RU replay, built-in dictionaries, no injection. All sets use simulated typing.");
        println!("Simulated gaps: 80 ms, every fifth gap 200 ms, phase staggered per token. Pause: {PAUSE_MS} ms.");
        let (synthetic, held, control) = fixtures();
        for policy in [Policy::Original, Policy::Strict, Policy::Open] {
            let replay = replay(policy);
            checks(&replay);
            let (entries, bytes) = replay.model.size();
            println!("\n{policy:?} index: entries={entries} retained_bytes={bytes} (excludes shared strings and allocator overhead)");
            report(
                "Synthetic dictionary tokens (original examples excluded)",
                &mut replay.measure(&synthetic, 0),
            );
            report(
                "Original hand-written tokens and literals",
                &mut replay.measure(&held, 0),
            );
            let mut primary = replay.measure(&control, 0);
            report(
                "Second control set (distinct words and literals)",
                &mut primary,
            );
            let mut phases = vec![(primary.two_ahead, primary.new_false)];
            for shift in 1..5 {
                let stats = replay.measure(&control, shift);
                phases.push((stats.two_ahead, stats.new_false));
            }
            println!("  same control set by gap phase (>=2_keys_ahead, new_false): {phases:?}");
            let stress = replay.measure(&identifiers(&control, &replay.maps), 0);
            println!("  paired identifier stress: preserve={} boundary_false={} early_false={} new_false={}",
                stress.samples, stress.false_edits, stress.early_false, stress.new_false);
        }
    }

    #[test]
    fn reproduces_original_benchmark_before_comparing_alternatives() {
        let replay = replay(Policy::Original);
        checks(&replay);
        let (synthetic, held, _) = fixtures();
        let counts = |set: &[Token]| {
            let s = replay.measure(set, 0);
            (
                s.wrong,
                s.fixed,
                s.false_edits,
                s.two_ahead,
                s.new_false,
                s.cancellations,
            )
        };
        assert_eq!(counts(&synthetic), (542, 499, 0, 44, 0, 431));
        assert_eq!(counts(&held), (98, 56, 1, 7, 2, 71));
    }

    #[test]
    fn identical_prefix_and_pause_lead_to_the_same_action_before_a_suffix() {
        let sample = [Token {
            word: "программа".into(),
            source: 0,
            intended: 1,
            phase: 2, // The pause follows the fourth key.
        }];
        for policy in [Policy::Strict, Policy::Open] {
            let replay = replay(policy);
            checks(&replay);
            let literal = identifiers(&sample, &replay.maps);
            assert_eq!(replay.measure(&sample, 0).two_ahead, 1);
            assert_eq!(replay.measure(&literal, 0).new_false, 1);
            // Shift the pause. The fifth key now arrives within 150 ms.
            let fast = replay.measure(&sample, 1);
            assert!(fast.cancellations > 0);
            assert_eq!(fast.early, 0);
            assert_eq!(fast.combined, 1);
        }
    }
}
