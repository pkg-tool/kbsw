//! A separate test process keeps the interface language local to this test.
#![cfg(target_os = "linux")]

use std::error::Error;
use std::io;

use kbd53_i18n::Language;
use kbd53_linux::keymap::build_for_code;
use kbd53_platform::PlatformError;

#[test]
fn startup_errors_translate_explanations_and_keep_system_details() {
    let device = PlatformError::io("open(/dev/uinput)", io::Error::other("EACCES"));
    for (language, malformed, keymap, io_error) in [
        (
            Language::Russian,
            "Некорректные данные",
            "имя раскладки XKB",
            "Ошибка ввода-вывода",
        ),
        (
            Language::German,
            "Ungültige Systemdaten",
            "Ungültiger XKB-Name",
            "Ein-/Ausgabefehler",
        ),
        (
            Language::English,
            "malformed input from system:",
            "invalid XKB name",
            "i/o error during",
        ),
    ] {
        language.apply();
        let invalid = build_for_code("us,ru").unwrap_err().to_string();
        assert!(invalid.starts_with(malformed), "{invalid}");
        assert!(invalid.contains(keymap), "{invalid}");
        assert!(invalid.ends_with(r#""us,ru""#), "{invalid}");

        let message = device.to_string();
        assert!(message.starts_with(io_error), "{message}");
        assert!(message.contains("open(/dev/uinput)"), "{message}");
        assert!(message.ends_with("EACCES"), "{message}");
        assert_eq!(device.source().unwrap().to_string(), "EACCES");
    }
}
