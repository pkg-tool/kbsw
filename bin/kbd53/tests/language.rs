//! Exercise clap and configuration loading in a fresh CLI process per request.

use std::fs;
use std::path::Path;
use std::process::Command;

const RU: &str = "Перечитать настройки и словари";
const EN: &str = "Reload settings and dictionaries";
const DE: &str = "Einstellungen und Wörterbücher neu laden";

fn cli(home: &Path, lang: &str, language: &str, args: &[&str], success: bool) -> String {
    run_cli(home, lang, language, args, if success { 0 } else { 1 })
}

fn run_cli(home: &Path, lang: &str, language: &str, args: &[&str], expected: i32) -> String {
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
    assert_eq!(
        output.status.code(),
        Some(expected),
        "{args:?} {stdout} {stderr}"
    );
    if expected == 0 {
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
    // The user's preferred language may be any installed catalog, including
    // a regional one added after these tests were written.
    assert!(kbd53_i18n::LANGUAGES.iter().any(|language| {
        language.apply();
        default.contains(kbd53_i18n::text::cli_reload())
    }));
    // macOS uses the system language list even when the shell sets LANG.
    #[cfg(target_os = "linux")]
    {
        assert!(help("ru.UTF-8", "").contains(RU));
        assert!(help("en.UTF-8", "").contains(EN));
        assert!(help("de.UTF-8", "").contains(DE));
        assert!(default.contains(RU));
        assert!(help("ru.UTF-8", "en:ru").contains(EN));
    }
    fs::write(&path, "[general]\nlanguage = 'auto'").unwrap();
    assert_eq!(help("en_US.UTF-8", "ru:en"), default);
    for (saved, locale, expected) in [("ru", "en", RU), ("en", "ru", EN), ("de", "ru", DE)] {
        fs::write(&path, format!("[general]\nlanguage = '{saved}'\n")).unwrap();
        assert!(help(locale, locale).contains(expected));
        assert_eq!(run_cli(home, locale, locale, &[], 2), help(locale, locale));
    }
}

#[test]
fn localized_help_and_argument_errors_follow_the_explicit_profile() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let codes = kbd53_i18n::CODES.join(", ");
    for (code, usage, commands, help, invalid, range) in [
        (
            "en",
            "Usage",
            "Commands",
            "Show help.",
            "Invalid value",
            "numeric layout ID",
        ),
        (
            "ru",
            "Использование",
            "Команды",
            "Показать справку.",
            "Недопустимое значение",
            "номер раскладки",
        ),
        (
            "de",
            "Aufruf",
            "Befehle",
            "Hilfe anzeigen.",
            "Ungültiger Wert",
            "Belegungsnummer",
        ),
    ] {
        fs::write(
            home.join("my settings.toml"),
            format!("[general]\nlanguage = '{code}'"),
        )
        .unwrap();
        let run = |args: &[&str], status| {
            let mut all = vec!["--config=my settings.toml"];
            all.extend_from_slice(args);
            run_cli(home, "en", "ru", &all, status)
        };
        let main = run(&["--help"], 0);
        assert!(main.contains(&format!("{usage}: kbd53 [")));
        assert!(main.contains(commands) && main.contains(help));
        assert_eq!(main, run(&["-h"], 0));
        let missing = run(&[], 2);
        assert!(missing.contains("language") && missing.contains("--help"));
        let language = run(&["help", "language"], 0);
        assert_eq!(language, run(&["language", "--help"], 0));
        assert!(language.contains(&codes) && language.contains("--config"));
        let short_words = run(&["short-words", "--help"], 0);
        assert!(short_words.contains("on, off") && short_words.contains(usage));
        assert!(run(&["short-words", "yes"], 2).contains(invalid));
        let bad = run(&["language", "xx"], 2);
        assert!(bad.contains(invalid) && bad.contains(&codes) && bad.contains("xx"));
        let id = run(&["switch", "abc"], 2);
        assert!(id.contains(invalid) && id.contains(range) && id.contains("abc"));
        let typo = run(&["statu"], 2);
        assert!(typo.contains("status") && typo.contains("--help"));
        let startup = run(&["autostart", "-h"], 0);
        assert!(startup.contains("on, off, status") && startup.contains("— status"));
        for output in [main, language, short_words, bad, id, typo, startup] {
            for fragment in [
                "Print help",
                "Print version",
                "possible values:",
                "default:",
                "For more information",
            ] {
                assert!(!output.contains(fragment), "{output}");
            }
        }
    }
}

#[test]
fn short_words_sends_the_selected_mode_to_the_profile_socket() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let profile = "[general]\nlanguage = 'de'\n[ipc]\nsocket = 'test.sock'\n";
    fs::write(dir.path().join("profile"), profile).unwrap();
    let socket = UnixListener::bind(dir.path().join("test.sock")).unwrap();
    let worker = std::thread::spawn(move || {
        for expected in ["SHORT-WORDS ON", "SHORT-WORDS OFF"] {
            let (mut client, _) = socket.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&client).read_line(&mut line).unwrap();
            assert_eq!(line, format!("{expected}\n"));
            writeln!(client, "OK saved").unwrap();
        }
    });
    for mode in ["on", "off"] {
        let args = ["--config", "profile", "short-words", mode];
        assert_eq!(cli(dir.path(), "en", "ru", &args, true), "OK saved\n");
    }
    worker.join().unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("profile")).unwrap(),
        profile
    );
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
    assert!(run(&["--help", "--config=custom file.toml"], true).contains(EN));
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
    // Valid codes reach the private, inactive socket. Bad values fail in clap.
    for code in kbd53_i18n::CODES {
        let code = code.to_ascii_uppercase();
        let error = run(&["--socket", "stale.sock", "language", &code], false);
        assert!(error.contains("Нет ответа от kbd53d"));
        assert!(error.contains("выберите язык в настройках kbd53"));
    }
    assert_eq!(
        fs::read_to_string(home.join("kbd53/config.toml")).unwrap(),
        "[general]\nlanguage = 'ru'"
    );
    assert_eq!(
        fs::read_to_string(home.join("custom file.toml")).unwrap(),
        config
    );
}

#[test]
fn missing_file_and_service_report_the_system_error_in_the_profile_language() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    for (code, missing) in [
        ("en", "File or directory not found"),
        ("de", "Datei oder Ordner nicht gefunden"),
        ("ru", "Файл или каталог не найден"),
    ] {
        fs::write(
            home.join("profile"),
            format!("[general]\nlanguage = '{code}'"),
        )
        .unwrap();
        let run = |args: &[&str]| cli(home, "en", "en", args, false);
        let output = run(&[
            "--config",
            "profile",
            "--socket",
            "absent.sock",
            "language",
            "de",
        ]);
        assert!(
            output.contains(missing) && output.contains("absent.sock"),
            "{output}"
        );
        assert!(!output.contains("No such file or directory"));
        // With no readable profile, diagnostics follow the system preference.
        #[cfg(target_os = "linux")]
        {
            let output = cli(
                home,
                "en",
                code,
                &["--config", "absent.toml", "status"],
                false,
            );
            assert!(
                output.contains(missing) && output.contains("absent.toml"),
                "{output}"
            );
        }
    }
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
    // A readable language choice still applies when another field is invalid.
    let profile = format!("[general]\nlanguage = 'de'\n{invalid}");
    fs::write(home.join("broken.toml"), &profile).unwrap();
    assert!(run("--help", true).contains(DE));
    let error = run("status", false);
    assert!(error.contains("Fehler beim Einlesen") && error.contains("prefix"));
    assert!(!error.contains("PrivateMarker"));
    assert_eq!(
        fs::read_to_string(home.join("broken.toml")).unwrap(),
        profile
    );
}
