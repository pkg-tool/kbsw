use std::{error::Error, fs, io};

use kbd53_config::{load, set_apps, set_auto, AppsConfig};
use kbd53_i18n::Language;

// Keep changes to the process-wide language in a separate test binary.
#[test]
fn localized_errors_report_fields_without_private_values() {
    let dir = tempfile::tempdir().unwrap();
    for (language, read, location, length, reload) in [
        (
            Language::English,
            "failed to read config",
            "line 3, column 11",
            "2 to 256 characters",
            "Reload them",
        ),
        (
            Language::Russian,
            "Не удалось прочитать",
            "строка 3, столбец 11",
            "от 2 до 256 символов",
            "Загрузите настройки заново",
        ),
        (
            Language::German,
            "konnte nicht gelesen werden",
            "Zeile 3, Spalte 11",
            "2 bis 256 Zeichen",
            "Laden Sie sie",
        ),
    ] {
        language.apply();
        let path = dir.path().join(language.code());
        let file = Some(path.as_path());
        let error = load(file).unwrap_err();
        assert!(error.to_string().contains(read));
        let cause = error.source().unwrap().downcast_ref::<io::Error>().unwrap();
        assert_eq!(cause.kind(), io::ErrorKind::NotFound);
        assert!(cause.raw_os_error().is_some());
        assert!(error.to_string().contains(&kbd53_i18n::io_error(cause)));

        fs::write(&path, b"SecretMarker\xff").unwrap();
        let problem = load(file).unwrap_err();
        let encoding = kbd53_i18n::text::config_encoding();
        assert!(problem.to_string().contains(encoding));
        assert!(set_auto(file, false).unwrap_err().contains(encoding));
        assert!(!format!("{problem:?} {problem}").contains("SecretMarker"));
        assert_eq!(fs::read(&path).unwrap(), b"SecretMarker\xff");

        for (contents, field, detail) in [
            (
                "[[rules.entries]]\npattern = 'SecretMarker'\nenabled = 'SecretMarker'",
                "(enabled)",
                location,
            ),
            (
                "[[rules.entries]]\npattern = 'SecretMarker word'\nprefix = true",
                "rules.entries[0].pattern",
                length,
            ),
        ] {
            fs::write(&path, contents).unwrap();
            let error = load(file).unwrap_err();
            assert!(error.source().is_none());
            assert!(!format!("{error:?} {error}").contains("SecretMarker"));
            let message = error.to_string();
            assert!(
                message.contains(field) && message.contains(detail),
                "{message}"
            );
            assert_eq!(set_auto(file, false).unwrap_err(), message);
        }

        let changed = "[apps]\nmanual_only = ['SecretMarker']";
        fs::write(&path, changed).unwrap();
        let apps = AppsConfig::default();
        let message = set_apps(file, &apps, &apps).unwrap_err();
        assert!(message.contains(reload) && !message.contains("SecretMarker"));
        assert_eq!(fs::read_to_string(path).unwrap(), changed);
    }
}
