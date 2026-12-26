//! Language for messages. Independent of input sources and dictionaries.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

static ENGLISH: AtomicBool = AtomicBool::new(false);
static SYSTEM_ENGLISH: OnceLock<bool> = OnceLock::new();

/// Finder launches GUI apps without a shell locale. Use the same ordered
/// preferences in the GUI, the service and its command line tools.
pub fn use_system_languages(preferences: &str) {
    if !preferences.is_empty() {
        let _ = SYSTEM_ENGLISH.set(prefer_english(preferences));
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "auto")]
    System,
    #[serde(rename = "ru")]
    Russian,
    #[serde(rename = "en")]
    English,
}

impl Language {
    pub fn is_system(&self) -> bool {
        *self == Self::System
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::System => "auto",
            Self::Russian => "ru",
            Self::English => "en",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "auto" => Some(Self::System),
            "ru" => Some(Self::Russian),
            "en" => Some(Self::English),
            _ => None,
        }
    }

    pub fn apply(self) {
        let english = match self {
            Self::Russian => false,
            Self::English => true,
            Self::System => *SYSTEM_ENGLISH.get_or_init(system_english),
        };
        ENGLISH.store(english, Ordering::Relaxed);
    }
}

fn system_english() -> bool {
    ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|s| !s.is_empty()))
        .is_none_or(|value| prefer_english(&value))
}

fn prefer_english(preferences: &str) -> bool {
    for locale in preferences.split(':') {
        let language = locale
            .trim()
            .split(['-', '_', '.', '@'])
            .next()
            .unwrap_or("");
        if language.eq_ignore_ascii_case("ru") {
            return false;
        }
        if language.eq_ignore_ascii_case("en") {
            return true;
        }
    }
    true
}

pub fn is_english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub fn tr<'a>(ru: &'a str, en: &'a str) -> &'a str {
    if is_english() {
        en
    } else {
        ru
    }
}

/// Keep both sets of placeholders checked by the compiler.
#[macro_export]
macro_rules! tr_format {
    ($ru:literal, $en:literal $($args:tt)*) => {
        if $crate::is_english() {
            format!($en $($args)*)
        } else {
            format!($ru $($args)*)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_order_and_variants() {
        for value in ["ru_RU.UTF-8", "ru", "RU-ru", "ru@work", "de:ru:en", ":ru"] {
            assert!(!prefer_english(value), "{value}");
        }
        for value in ["en:ru", "C", "en_GB", "de_DE", "rue", ""] {
            assert!(prefer_english(value), "{value}");
        }
    }

    #[test]
    fn automatic_locale_precedence() {
        use std::{env, process::Command};

        // Each process caches its own system language on first use.
        const EXPECTED: &str = "KBD53_TEST_LOCALE";
        if let Ok(expected) = env::var(EXPECTED) {
            Language::default().apply();
            assert_eq!(tr("ru", "en"), expected);
            return;
        }
        for (language, all, messages, lang, expected) in [
            ("de:ru:en", "en", "en", "en", "ru"),
            ("", "en_GB", "ru", "ru", "en"),
            ("", "", "ru_RU.UTF-8", "en", "ru"),
            ("", "", "", "ru", "ru"),
            ("", "", "", "", "en"),
        ] {
            let child = Command::new(env::current_exe().unwrap())
                .args(["--exact", "tests::automatic_locale_precedence"])
                .env("LANGUAGE", language)
                .env("LC_ALL", all)
                .env("LC_MESSAGES", messages)
                .env("LANG", lang)
                .env(EXPECTED, expected)
                .output()
                .unwrap();
            let output = String::from_utf8_lossy(&child.stdout);
            assert!(
                child.status.success() && output.contains("1 passed"),
                "{output}"
            );
        }
    }

    #[test]
    fn preference_also_changes_formatted_messages() {
        assert!(Language::default().is_system());
        for language in [Language::System, Language::English, Language::Russian] {
            assert_eq!(Language::from_code(language.code()), Some(language));
        }
        assert_eq!(Language::from_code("fr"), None);
        use_system_languages("ru:en");
        Language::System.apply();
        assert!(!is_english());
        let id = 42;
        for (language, expected) in [(Language::English, "en 42"), (Language::Russian, "ru 42")] {
            assert!(!language.is_system());
            language.apply();
            assert_eq!(tr("ru", "en"), language.code());
            assert_eq!(tr_format!("ru {id}", "en {id}"), expected);
            assert_eq!(tr_format!("ru {n}", "en {n}", n = id), expected);
        }
    }
}
