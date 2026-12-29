//! A separate test process keeps the language choice local to this test.

use kbd53_app::sources::{preview, summary, Source};
use kbd53_config::{Config, Rule};
use kbd53_core::rules::Dictionaries;
use kbd53_core::{Layout, LayoutId, LayoutMap};
use kbd53_i18n::{text, Language};

#[test]
fn diagnostics_preserve_ids_and_previews_localize_layouts_without_changing_words() {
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
        "Manual — Привет · Russian (Mac)\nAutomatic — Привет · Russian (Mac)\nRule — Russian (Mac)"
    );
    Language::Russian.apply();
    assert_eq!(
        preview(&cfg),
        "Вручную — Привет · Русская (Mac)\nАвтоматически — Привет · Русская (Mac)\nПравило — Русская (Mac)"
    );
    assert_eq!(
        preview::describe(&cfg, &layouts, &Dictionaries::new(), LayoutId(0), "привет"),
        text::preview_unsupported("Английская")
    );
    cfg.detection.return_layout_after_retype = true;
    assert!(preview(&cfg).contains(&text::preview_return("Английская")));
    cfg.detection.return_layout_after_retype = false;
    cfg.detection.allow_retype = false;
    assert!(preview(&cfg).contains(&text::preview_switch("Русская (Mac)")));
    cfg.detection.allow_retype = true;
    Language::German.apply();
    let report = summary(&sources, &cfg);
    assert!(report.contains("Aktive Belegung — us."));
    assert!(report.contains("Fehlende Wörterbücher — us, ru+mac"));
    assert!(report.contains("Paare für die Autokorrektur — us ↔ ru+mac."));
    assert!(!report.contains(&rule.pattern));
    assert_eq!(
        preview(&cfg),
        "Manuell — Привет · Russisch (Mac)\nAutomatisch — Привет · Russisch (Mac)\nRegel — Russisch (Mac)"
    );
    cfg.rules.entries.push(Rule {
        prefix: true,
        ..Rule::keep("ghb".into())
    });
    assert!(preview(&cfg).ends_with("Automatisch — unverändert\nRegel — wie eingegeben"));
    assert_eq!(
        preview::warning(&cfg, &layouts, &rule).as_deref(),
        Some("Ein geschützter Wortanfang hat Vorrang.")
    );
    Language::English.apply();
    assert!(preview(&cfg).ends_with("Automatic — unchanged\nRule — keep as typed"));
    assert_eq!(
        preview::warning(&cfg, &layouts, &rule).as_deref(),
        Some("A protected prefix takes priority.")
    );
    Language::Russian.apply();
    assert!(preview(&cfg).ends_with("Автоматически — без изменений\nПравило — оставить как есть"));
    assert!(summary(&sources, &cfg).contains("Автоисправление (пары): us ↔ ru+mac."));
}
