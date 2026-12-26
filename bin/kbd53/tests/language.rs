//! Exercise clap and configuration loading in a fresh CLI process per request.

use std::fs;
use std::path::Path;
use std::process::Command;

const RU: &str = "Перечитать настройки и словари";
const EN: &str = "Reload settings and dictionaries";

fn cli(home: &Path, lang: &str, language: &str, args: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_kbd53"))
        .env_clear()
        .current_dir(home)
        .env("HOME", home)
        .env("CFFIXED_USER_HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("XDG_RUNTIME_DIR", home)
        .env("LANG", lang)
        .env("LANGUAGE", language)
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stdout.contains("PrivateMarker") && !stderr.contains("PrivateMarker"));
    let expected = if success { 0 } else { 1 };
    assert_eq!(
        output.status.code(),
        Some(expected),
        "{args:?} {stdout} {stderr}"
    );
    if success {
        assert!(stderr.is_empty(), "{stderr}");
        stdout
    } else {
        assert!(stdout.is_empty(), "{stdout}");
        stderr
    }
}

#[test]
fn empty_profile_uses_system_language_then_obeys_saved_preferences() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    fs::create_dir(home.join("kbd53")).unwrap();
    let path = home.join("kbd53/config.toml");
    fs::write(&path, "").unwrap();
    let help = |lang, language| cli(home, lang, language, &["--help"], true);
    let default = help("en_US.UTF-8", "ru:en");
    assert!(default.contains(RU) || default.contains(EN));
    // macOS uses the system language list even when the shell sets LANG.
    #[cfg(target_os = "linux")]
    {
        assert!(help("ru_RU.UTF-8", "").contains(RU));
        assert!(help("en_US.UTF-8", "").contains(EN));
        assert!(default.contains(RU));
        assert!(help("ru_RU.UTF-8", "en:ru").contains(EN));
    }
    fs::write(&path, "[general]\nlanguage = 'auto'").unwrap();
    assert_eq!(help("en_US.UTF-8", "ru:en"), default);
    for (saved, locale, expected) in [("ru", "en", RU), ("en", "ru", EN)] {
        fs::write(&path, format!("[general]\nlanguage = '{saved}'\n")).unwrap();
        assert!(help(locale, locale).contains(expected));
    }
}

#[test]
fn explicit_profile_controls_help_and_errors_even_with_a_socket_override() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    fs::create_dir(home.join("kbd53")).unwrap();
    fs::write(home.join("kbd53/config.toml"), "[general]\nlanguage = 'ru'").unwrap();
    let config = "[general]\nlanguage = 'en'\n[ipc]\nsocket = 'profile.sock'\n";
    fs::write(home.join("custom file.toml"), config).unwrap();
    fs::write(home.join("stale.sock"), "OK paused=false\n").unwrap();
    let run = |args: &[&str], success| cli(home, "ru", "ru", args, success);
    assert!(run(&["--config", "custom file.toml", "--help"], true).contains(EN));
    let help = run(&["language", "--config=custom file.toml", "--help"], true);
    assert!(help.contains("Set the language") && help.contains("auto"));
    for action in ["status", "reload"] {
        let error = run(
            &[
                "--config=custom file.toml",
                "--socket",
                "stale.sock",
                action,
            ],
            false,
        );
        assert!(error.contains("No response from kbd53d") && error.contains("stale.sock"));
    }
    let error = run(&["status", "--socket", "missing.sock"], false);
    assert!(error.contains("Нет ответа от kbd53d") && error.contains("missing.sock"));
    assert_eq!(
        fs::read_to_string(home.join("custom file.toml")).unwrap(),
        config
    );
}

#[test]
fn invalid_profile_keeps_help_available_without_echoing_rule_contents() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let invalid = "[[rules.entries]]\npattern = 'PrivateMarker'\nprefix = 'PrivateMarker'\n";
    fs::write(home.join("broken.toml"), invalid).unwrap();
    let run = |action, success| {
        cli(
            home,
            "en",
            "",
            &["--config", "broken.toml", action],
            success,
        )
    };
    assert!(run("--help", true).contains("--config"));
    let error = run("status", false);
    assert!(error.contains("broken.toml") && error.contains("prefix"));
}
