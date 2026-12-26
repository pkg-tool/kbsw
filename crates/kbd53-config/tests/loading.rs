use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use kbd53_config::{load, set_auto, ConfigError};

#[test]
fn default_profile_discovery() {
    // Exercise the real resolver without changing HOME for parallel tests.
    const EXPECTED: &str = "KBD53_TEST_EXPECTED_PROFILE";
    if let Ok(expected) = env::var(EXPECTED) {
        kbd53_config::init_language();
        assert_eq!(
            kbd53_i18n::tr("ru", "en"),
            env::var("KBD53_TEST_LANG").unwrap()
        );
        let result = load(None);
        if expected == "io-error" {
            assert!(matches!(result, Err(ConfigError::Io { .. })));
        } else {
            assert_eq!(result.unwrap().general.log_level, expected);
        }
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let check = |xdg: &Path, expected: &str, language: &str| {
        let child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "default_profile_discovery"])
            .current_dir(home)
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", xdg)
            .env("LANGUAGE", "en")
            .env("KBD53_TEST_LANG", language)
            .env(EXPECTED, expected)
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && output.contains("1 passed"),
            "{xdg:?}: {output}"
        );
    };
    for (profile, level) in [(".config", "warn"), ("xdg", "debug")] {
        let folder = home.join(profile).join("kbd53");
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("config.toml"),
            format!("[general]\nlog_level = '{level}'\nlanguage = 'ru'"),
        )
        .unwrap();
    }
    check(&home.join("xdg"), "debug", "ru");
    check(Path::new("xdg"), "warn", "ru");
    check(&home.join("missing"), "info", "en");

    // An inaccessible profile must not silently discard the user's exclusions.
    let broken = home.join("broken");
    fs::create_dir(&broken).unwrap();
    fs::write(broken.join("kbd53"), "not a directory").unwrap();
    check(&broken, "io-error", "en");

    #[cfg(unix)]
    {
        let path = home.join("xdg/kbd53/config.toml");
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("missing.toml", &path).unwrap();
        check(&home.join("xdg"), "io-error", "en");
        assert!(set_auto(Some(&path), false).is_err());
        assert!(path.is_symlink());
    }
}

#[test]
fn explicit_missing_and_unreadable_files_are_not_default_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let file = Some(path.as_path());
    assert!(
        matches!(load(file), Err(ConfigError::Io { source, .. }) if source.kind() == ErrorKind::NotFound)
    );

    let invalid = b"[general]\n# SecretMarker\xff";
    fs::write(&path, invalid).unwrap();
    let Err(ConfigError::Io { source, .. }) = load(file) else {
        panic!("invalid UTF-8 must fail to load");
    };
    assert_eq!(source.kind(), ErrorKind::InvalidData);
    assert_eq!(set_auto(file, false).unwrap_err(), source.to_string());
    assert_eq!(fs::read(path).unwrap(), invalid);
}
