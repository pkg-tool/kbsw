//! A separate test process keeps the language choice local to this test.

use kbd53_app::sources::{preview, summary, Source};
use kbd53_config::{Config, Rule};
use kbd53_core::rules::Dictionaries;
use kbd53_core::{Layout, LayoutId, LayoutMap};
use kbd53_i18n::Language;

#[test]
fn translated_diagnostics_and_previews_preserve_ids_and_typed_words() {
    let layouts = [(0, "us", "en", "ghbdtn"), (1, "ru+mac", "ru", "привет")].map(
        |(id, name, language, letters)| {
            let mut map = LayoutMap::new();
            for (i, ch) in letters.chars().enumerate() {
                map.insert(i as u32, ch, ch.to_uppercase().next().unwrap());
            }
            map.insert(57, ' ', ' ');
            Layout {
                id: LayoutId(id),
                code: name.split('+').next().unwrap().into(),
                display_name: name.into(),
                language: language.into(),
                map,
            }
        },
    );
    let sources = layouts.each_ref().map(|l| Source {
        id: l.display_name.clone(),
        code: l.code.clone(),
        language: l.language.clone(),
        dictionary: false,
        current: l.id == LayoutId(0),
    });
    let mut cfg = Config::default();
    cfg.layouts.pairs = vec![["=us".into(), "=ru+mac".into()]];
    let rule = Rule {
        target: Some("ru+mac".into()),
        ..Rule::keep("ghbdtn".into())
    };
    cfg.rules.entries.push(rule.clone());
    let preview = |cfg: &Config| {
        preview::describe(cfg, &layouts, &Dictionaries::new(), LayoutId(0), "Ghbdtn")
    };

    Language::English.apply();
    let report = summary(&sources, &cfg);
    assert!(report.contains("Current layout: us."));
    assert!(report.contains("Missing dictionaries: us, ru+mac"));
    assert!(report.contains("Auto-correction pairs: us ↔ ru+mac."));
    assert!(!report.contains(&rule.pattern));
    assert_eq!(
        preview(&cfg),
        "Manual — Привет (ru+mac)\nAutomatic — Привет (ru+mac)\nRule — ru+mac"
    );
    cfg.rules.entries.push(Rule {
        prefix: true,
        ..Rule::keep("ghb".into())
    });
    assert!(preview(&cfg).ends_with("Automatic — unchanged\nRule — keep as typed"));
    assert_eq!(
        preview::warning(&cfg, &layouts, &rule).as_deref(),
        Some("A protected prefix takes priority.")
    );
    Language::Russian.apply();
    assert!(preview(&cfg).ends_with("Автоматически — без изменений\nПравило — оставить как есть"));
    assert!(summary(&sources, &cfg).contains("Автоисправление (пары): us ↔ ru+mac."));
}
