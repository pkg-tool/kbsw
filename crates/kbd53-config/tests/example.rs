use kbd53_config::{load, Hotkey};

#[test]
fn uncommented_examples_use_matching_pairs_and_rule_targets() {
    let file = tempfile::NamedTempFile::new().unwrap();
    for (skip, from, to) in [
        ("# macOS", "us", "ru+mac"),
        (
            "# Linux",
            "com.apple.keylayout.ABC",
            "com.apple.keylayout.Russian",
        ),
    ] {
        // Single hashes mark optional settings. Double hashes introduce prose.
        let text = include_str!("../../../examples/config.toml")
            .lines()
            .filter(|line| !line.ends_with(skip))
            .map(|line| line.strip_prefix("# ").unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(file.path(), text).unwrap();
        let cfg = load(Some(file.path())).unwrap();
        assert_eq!(cfg.general.hotkey, Hotkey::DoubleShift);
        assert_eq!(cfg.general.case_hotkey, Hotkey::F12);
        assert!(cfg.general.short_words);
        assert_eq!(cfg.layouts.manual, [from, to]);
        assert_eq!(cfg.layouts.pairs, [[format!("={from}"), format!("={to}")]]);
        assert!(cfg.rules.suggest_exceptions);
        let [keep, prefix, use_layout] = cfg.rules.entries.as_slice() else {
            panic!("expected three example rules");
        };
        assert!(keep.enabled && keep.target.is_none() && !keep.prefix);
        assert!(prefix.prefix && !prefix.enabled);
        assert_eq!(use_layout.target.as_deref(), Some(to));
        assert!(!cfg.apps.blocklist.is_empty() && !cfg.apps.manual_only.is_empty());
        assert_eq!(cfg.apps.remember_layout, from == "us");
    }
}
