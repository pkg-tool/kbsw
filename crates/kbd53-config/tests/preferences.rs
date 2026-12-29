use kbd53_i18n::Language;
use std::error::Error;
use std::fs;

use kbd53_config::{
    load, set_apps, set_auto, set_layouts, set_rules, set_short_words, AppMode, AppsConfig, Config,
    Hotkey, LayoutsConfig, Rule, RulesConfig,
};

#[test]
fn short_words_is_opt_in_and_disabling_restores_the_legacy_profile() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let file = Some(path.as_path());
    set_short_words(file, false).unwrap();
    assert!(!path.exists());

    let original = "[general]\nauto = false # manual only\ncycle_word = true\n";
    fs::write(&path, original).unwrap();
    let previous = load(file).unwrap().general;
    assert!(!previous.short_words);
    set_short_words(file, true).unwrap();
    let enabled = load(file).unwrap().general;
    assert!(enabled.short_words && !enabled.auto && enabled.cycle_word);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("{original}short_words = true\n")
    );
    set_short_words(file, false).unwrap();
    assert_eq!(load(file).unwrap().general, previous);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);

    fs::write(&path, format!("{original}short_words = false\n")).unwrap();
    set_short_words(file, false).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn language_follows_the_desktop_unless_explicitly_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let file = Some(path.as_path());
    let original = "# legacy\n[general]\nauto = false # leave this alone\n";
    fs::write(&path, original).unwrap();
    assert_eq!(load(file).unwrap().general.language, Language::System);
    for language in kbd53_i18n::LANGUAGES
        .iter()
        .copied()
        .chain([Language::System])
    {
        kbd53_config::set_language(file, language).unwrap();
        let cfg = load(file).unwrap();
        assert_eq!(cfg.general.language, language);
        assert!(!cfg.general.auto);
        assert!(fs::read_to_string(&path).unwrap().starts_with(original));
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    for language in kbd53_i18n::LANGUAGES {
        let upper = language.code().to_ascii_uppercase();
        fs::write(&path, format!("{original}language = '{upper}'")).unwrap();
        assert_eq!(load(file).unwrap().general.language, *language);
        kbd53_config::set_language(file, *language).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains(language.code()));
    }
    fs::write(&path, format!("{original}language = 'private-token'")).unwrap();
    let error = load(file).unwrap_err().to_string();
    assert!(error.contains("language"));
    assert!(error.contains(&kbd53_i18n::CODES.join(", ")));
    assert!(!error.contains("private-token"));
}

#[test]
fn settings_identity_covers_bundle_and_executable_but_never_title_fragments() {
    for id in ["io.github.kbd53.ui", "KBD53-UI"] {
        assert!(AppsConfig::is_settings(id));
    }
    for id in ["", "kbd53", "editor-kbd53-ui", "io.github.kbd53.ui.test"] {
        assert!(!AppsConfig::is_settings(id));
    }
}

#[test]
fn detection_bounds_allow_a_fixed_word_length_and_the_maximum_delay() {
    let mut cfg = Config::default();
    cfg.detection.min_word_len = 256;
    cfg.detection.max_word_len = 256;
    cfg.detection.switch_settle_ms = 2000;
    cfg.validate().unwrap();
    cfg.detection.max_word_len = 257;
    assert!(cfg.validate().is_err());
    cfg.detection.max_word_len = 256;
    cfg.detection.switch_settle_ms = 2001;
    assert!(cfg.validate().is_err());
}

#[test]
fn export_omits_default_switches_and_restores_disabled_rules_and_case_keys() {
    let mut cfg = Config::default();
    cfg.rules.entries.push(Rule::keep("пример".into()));
    let saved = toml::to_string(&cfg).unwrap();
    assert!(!saved.contains("language"));
    assert!(!saved.contains("case_hotkey"));
    assert!(!saved.contains("short_words"));
    assert!(!saved.contains("enabled"));

    cfg.general.case_hotkey = Hotkey::F12;
    cfg.general.short_words = true;
    cfg.rules.entries[0].enabled = false;
    let restored: Config = toml::from_str(&toml::to_string(&cfg).unwrap()).unwrap();
    assert_eq!(restored.general, cfg.general);
    assert_eq!(restored.rules, cfg.rules);
}

#[test]
fn legacy_app_exclusions_take_precedence_and_unknown_ids_fail_closed() {
    let legacy: Config = toml::from_str("[apps]\nblocklist = ['Code', 'CODE', 'Code']").unwrap();
    legacy.validate().unwrap();
    assert!(legacy.apps.manual_only.is_empty());
    assert_eq!(legacy.apps.mode(Some("code")), AppMode::Off);
    assert_eq!(legacy.apps.mode(Some("code-insiders")), AppMode::Global);
    let mut apps = AppsConfig::default();
    let unknown = [None, Some(""), Some(" "), Some("bad\nname"), Some(" Code")];
    for id in unknown {
        assert_eq!(apps.mode(id), AppMode::Global);
    }
    apps.manual_only = vec!["code".into(), "Window Class".into()];
    apps.validate().unwrap();
    assert_eq!(apps.mode(Some("CODE")), AppMode::Manual);
    for id in unknown {
        assert_eq!(apps.mode(id), AppMode::Manual);
    }
    apps.blocklist = legacy.apps.blocklist;
    apps.validate().unwrap();
    assert_eq!(apps.mode(Some("code")), AppMode::Off);
    assert_eq!(apps.mode(Some("window class")), AppMode::Manual);
    assert_eq!(apps.mode(Some("other")), AppMode::Global);
    for id in unknown {
        assert_eq!(apps.mode(id), AppMode::Off);
    }
}

#[test]
fn save_app_modes_preserves_legacy_lists_and_refuses_stale_updates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let file = Some(path.as_path());
    let original = "# legacy\n[apps]\nblocklist = ['Code','CODE'] # private\n";
    fs::write(&path, original).unwrap();
    let old = load(file).unwrap().apps;
    let mut manual = old.clone();
    manual.manual_only.push("com.apple.TextEdit".into());
    manual.remember_layout = true;
    set_auto(file, false).unwrap();
    set_apps(file, &old, &manual).unwrap();
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with(original));
    assert_eq!(load(file).unwrap().apps, manual);
    assert!(set_apps(file, &old, &AppsConfig::default()).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    let mut blocked = manual.clone();
    blocked.blocklist.push("Terminal".into());
    set_apps(file, &manual, &blocked).unwrap();
    assert!(set_apps(file, &manual, &old).is_err());
    assert_eq!(load(file).unwrap().apps, blocked);
    assert!(fs::read_to_string(&path).unwrap().contains("# private"));
    set_apps(file, &blocked, &AppsConfig::default()).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("manual_only") && !text.contains("blocklist"));
    assert!(!text.contains("remember_layout"));
    assert!(!load(file).unwrap().general.auto);
}

#[test]
fn invalid_manual_app_ids_are_rejected_without_disclosing_the_id_or_writing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let defaults = AppsConfig::default();
    assert!(toml::to_string(&defaults).unwrap().is_empty());
    for id in ["", " ", "SecretMarker\0", "SecretMarker\nName"] {
        let mut cfg = Config::default();
        cfg.apps.manual_only.push(id.into());
        assert!(!cfg.validate().unwrap_err().contains("SecretMarker"));
        assert!(set_apps(Some(&path), &defaults, &cfg.apps).is_err());
    }
    assert!(!path.exists());
}

#[test]
fn legacy_pairs_match_variants_and_explicit_ids_match_only_that_source() {
    let us = ("us", "us");
    let ru = ("ru", "ru");
    let mac = ("ru", "ru+mac");
    let mut layouts = LayoutsConfig::default();
    assert!(layouts.allows_pair(us, mac));
    for (selector, plain, variant) in [
        ("ru", true, true),
        ("ru+mac", false, true),
        ("=ru", true, false),
        ("=ru+mac", false, true),
    ] {
        layouts.pairs = vec![["us".into(), selector.into()]];
        for (target, allowed) in [(ru, plain), (mac, variant)] {
            assert_eq!(layouts.allows_pair(us, target), allowed);
            assert_eq!(layouts.allows_pair(target, us), allowed);
        }
        assert!(!layouts.allows_pair(ru, mac));
    }
}

#[test]
fn invalid_exact_selectors_and_conflicting_selection_shortcuts_are_rejected() {
    use kbd53_config::{set_case_hotkey, set_hotkey};
    let mut cfg = Config::default();
    for selector in ["", "=", "==ru", "= ru", "ru ", "ru\n"] {
        cfg.layouts.pairs = vec![["us".into(), selector.into()]];
        assert!(cfg.validate().is_err(), "{selector:?}");
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.toml");
    let path = Some(file.as_path());
    set_hotkey(path, Hotkey::Pause).unwrap();
    for invalid in [Hotkey::DoubleShift, Hotkey::Pause] {
        assert!(set_case_hotkey(path, invalid).is_err());
    }
    set_case_hotkey(path, Hotkey::F12).unwrap();
    assert!(set_hotkey(path, Hotkey::F12).is_err());
    let general = load(path).unwrap().general;
    assert_eq!(
        (general.hotkey, general.case_hotkey),
        (Hotkey::Pause, Hotkey::F12)
    );
    set_case_hotkey(path, Hotkey::Off).unwrap();
    assert!(!fs::read_to_string(file).unwrap().contains("case_hotkey"));
}

#[test]
fn right_option_is_a_mac_only_selection_shortcut() {
    use kbd53_config::{set_case_hotkey, set_hotkey};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.toml");
    let path = Some(file.as_path());
    let key = Hotkey::DoubleRightOption;
    assert_eq!(key.name(), "DoubleRightOption");
    set_hotkey(path, Hotkey::DoubleShift).unwrap();
    let original = fs::read_to_string(&file).unwrap();
    assert!(set_hotkey(path, key).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    let saved = set_case_hotkey(path, key);
    #[cfg(target_os = "macos")]
    {
        saved.unwrap();
        let general = load(path).unwrap().general;
        assert_eq!(general.hotkey, Hotkey::DoubleShift);
        assert_eq!(general.case_hotkey, key);
        set_case_hotkey(path, Hotkey::Off).unwrap();
        assert!(!fs::read_to_string(&file).unwrap().contains("case_hotkey"));
    }
    #[cfg(not(target_os = "macos"))]
    {
        assert!(saved.is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
    }
}

#[test]
fn manual_ids_are_distinct_exact_names_and_independent_of_pairs() {
    let mut layouts = LayoutsConfig::default();
    for invalid in [
        vec!["us"],
        vec!["ru", "ru"],
        vec!["us", ""],
        vec!["us", "=ru"],
    ] {
        layouts.manual = invalid.into_iter().map(String::from).collect();
        assert!(layouts.validate().is_err());
    }
    layouts.manual = vec!["ru".into(), "ru+mac".into()];
    layouts.validate().unwrap();
    assert!(layouts.allows_pair(("us", "us"), ("de", "de")));
}

#[test]
fn pattern_validation_counts_unicode_and_includes_disabled_duplicates() {
    let mut cfg = Config::default();
    for invalid in ["", "a b", "a\u{00a0}b", "ab\0", &"ю".repeat(257)] {
        cfg.rules.entries = vec![Rule::keep(invalid.into())];
        assert!(cfg.validate().is_err());
    }
    cfg.rules.entries = vec![Rule::keep("ю".repeat(256)), Rule::keep("Ёж".into())];
    cfg.validate().unwrap();
    let mut rule = Rule::keep("ёж".into());
    rule.enabled = false;
    cfg.rules.entries.push(rule);
    assert!(cfg.validate().is_err());
    cfg.rules.entries[2].prefix = true;
    cfg.validate().unwrap();
    cfg.rules.entries[2].pattern = "ю".into();
    assert!(cfg.validate().is_err());
    cfg.rules.entries[2].prefix = false;
    cfg.rules.entries[2].target = Some(String::new());
    assert!(cfg.validate().is_err());
}

#[test]
fn save_new_preferences_and_remove_all_new_keys_when_restoring_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("custom/config.toml");
    let file = Some(path.as_path());
    let rules = RulesConfig {
        dictionaries: vec!["en".into(), "de".into()],
        entries: vec![
            Rule::keep("ё\"ж\\#".into()),
            Rule {
                pattern: "test".into(),
                prefix: true,
                target: Some("com.apple.keylayout.ABC".into()),
                enabled: false,
            },
        ],
        suggest_exceptions: true,
    };
    let layouts = LayoutsConfig {
        pairs: vec![["us".into(), "=ru".into()]],
        manual: vec!["ru+mac".into(), "us".into()],
    };
    set_rules(file, &RulesConfig::default(), &rules).unwrap();
    set_layouts(file, &LayoutsConfig::default(), &layouts).unwrap();
    let saved = load(file).unwrap();
    assert_eq!(saved.rules, rules);
    assert_eq!(saved.layouts, layouts);
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("enabled = true") && !text.contains("prefix = false"));
    set_layouts(file, &layouts, &LayoutsConfig::default()).unwrap();
    let mut disabled = rules.clone();
    disabled.dictionaries.clear();
    set_rules(file, &rules, &disabled).unwrap();
    assert_eq!(load(file).unwrap().rules, disabled);
    set_rules(file, &disabled, &RulesConfig::default()).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    for key in [
        "pairs",
        "manual",
        "entries",
        "suggest_exceptions",
        "dictionaries",
    ] {
        assert!(!text.contains(key));
    }
    let saved = load(file).unwrap();
    assert_eq!(saved.rules, RulesConfig::default());
    assert_eq!(saved.layouts, LayoutsConfig::default());
}

#[test]
fn stale_writers_cannot_revert_another_change_in_the_same_section() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let file = Some(path.as_path());
    let original = "[rules]\ndictionaries = ['de']\n[layouts]\npairs = [['us','ru']]\n";
    fs::write(&path, original).unwrap();
    let saved = load(file).unwrap();
    let mut rules = saved.rules.clone();
    rules.entries.push(Rule::keep("abc".into()));
    assert!(set_rules(file, &RulesConfig::default(), &rules).is_err());
    let mut layouts = saved.layouts.clone();
    layouts.manual = vec!["us".into(), "de".into()];
    assert!(set_layouts(file, &LayoutsConfig::default(), &layouts).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    set_layouts(file, &saved.layouts, &layouts).unwrap();
    set_rules(file, &saved.rules, &rules).unwrap();
    let cfg = load(file).unwrap();
    assert_eq!(cfg.layouts, layouts);
    assert_eq!(cfg.rules, rules);
}

#[cfg(unix)]
#[test]
fn edits_follow_a_relative_symlink_and_preserve_unrelated_keys_and_comments() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("actual.toml");
    let link = dir.path().join("config.toml");
    std::os::unix::fs::symlink("actual.toml", &link).unwrap();
    fs::write(&real, "# notes\n[layouts]\npairs = [\n# pair\n['us','ru']\n] # either way\n[model]\nx = 4\n[[rules.entries]]\npattern = 'hello' # name\n").unwrap();
    let file = Some(link.as_path());
    let cfg = load(file).unwrap();
    let mut rules = cfg.rules.clone();
    rules.entries[0].enabled = false;
    let mut layouts = cfg.layouts.clone();
    layouts.pairs[0][1] = "=ru".into();
    set_rules(file, &cfg.rules, &rules).unwrap();
    set_layouts(file, &cfg.layouts, &layouts).unwrap();
    assert!(link.is_symlink());
    let text = fs::read_to_string(&real).unwrap();
    for part in [
        "# notes",
        "# pair",
        "# name",
        "# either way",
        "[model]\nx = 4",
    ] {
        assert!(text.contains(part));
    }
    assert_eq!(load(file).unwrap().rules, rules);
}

#[test]
fn both_inline_and_dotted_tables_support_new_entries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let file = Some(path.as_path());
    for original in [
        "rules = { dictionaries = [] }\n",
        "rules.dictionaries = []\n",
        "[rules]\nentries = [{pattern='a'}] # note\n",
    ] {
        fs::write(&path, original).unwrap();
        let current = load(file).unwrap().rules;
        let mut rules = current.clone();
        rules.entries.push(Rule::keep("z".into()));
        set_rules(file, &current, &rules).unwrap();
        assert_eq!(load(file).unwrap().rules, rules);
    }
}

#[test]
fn comments_follow_retained_rules_through_removal_and_reordering() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let file = Some(path.as_path());
    for original in [
        "[[rules.entries]]\npattern='one' # remove\n[[rules.entries]]\npattern='two' # second\n[[rules.entries]]\npattern='three' # third\n",
        "[rules]\nentries = [\n# remove\n{pattern='one'},\n# second\n{pattern='two'},\n# third\n{pattern='three'}\n]\n",
    ] {
        fs::write(&path, original).unwrap();
        let current = load(file).unwrap().rules;
        let mut rules = current.clone();
        rules.entries.remove(0);
        rules.entries.reverse();
        rules.entries[0].pattern = "THREE".into();
        rules.entries[0].target = Some("ru+mac".into());
        rules.entries[0].enabled = false;
        rules.suggest_exceptions = true;
        set_rules(file, &current, &rules).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("# remove"));
        assert!(text.find("# third").unwrap() < text.find("# second").unwrap());
        assert_eq!(load(file).unwrap().rules, rules);
        let mut keep = rules.clone();
        keep.entries[0].target = None;
        set_rules(file, &rules, &keep).unwrap();
        assert_eq!(load(file).unwrap().rules, keep);
    }
}

#[test]
fn toml_errors_do_not_expose_input_in_display_debug_or_sources() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let file = Some(path.as_path());
    for invalid in [
        "[[rules.entries]]\npattern = 'SecretMarker",
        "[[rules.entries]]\npattern = 'SecretMarker'\nprefix = 'bad'",
        "[rules]\nentries = [{pattern='ёж', enabled='SecretMarker'}]",
        "[rules]\nSecretMarker = true",
        "[model]\nSecretMarker = ]",
        "[ipc]\nsocket = ['/private/SecretMarker.sock']",
        "[general]\nhotkey = 'SecretMarker'",
        "[general]\nshort_words = 'SecretMarker'",
    ] {
        fs::write(&path, invalid).unwrap();
        let err = load(file).unwrap_err();
        if invalid.contains("prefix") {
            assert!(err.to_string().contains("prefix"));
        }
        if invalid.contains("short_words") {
            assert!(err.to_string().contains("short_words"));
        }
        if invalid.contains("enabled") {
            assert!(
                err.to_string().contains("line 2, column 35 (enabled)"),
                "{err}"
            );
        }
        assert!(err.to_string().contains("line 2") || err.to_string().contains("line 3"));
        assert!(err.source().is_none());
        assert!(!format!("{err:?} {err}").contains("SecretMarker"));
        assert!(!set_auto(file, false).unwrap_err().contains("SecretMarker"));
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
    }
}

#[test]
fn debug_reports_rule_state_without_pattern_or_target() {
    let mut cfg = Config::default();
    let mut rule = Rule::keep("SecretPattern".into());
    rule.target = Some("SecretTarget".into());
    cfg.rules.entries.push(rule);
    let debug = format!("{cfg:?}");
    assert!(debug.contains("has_target: true"));
    assert!(!debug.contains("SecretPattern") && !debug.contains("SecretTarget"));
}
