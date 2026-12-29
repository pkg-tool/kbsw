//! Interface language, independent of keyboards and correction dictionaries.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

// The build script supplies one entry per catalog, ordered by native name.
// Only explicit languages index LANGUAGES. System is a saved preference.
macro_rules! languages {
    ($($variant:ident => ($code:literal, $name:literal),)+) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub enum Language {
            $(#[serde(rename = $code)] $variant,)+
            #[default]
            #[serde(rename = "auto")]
            System,
        }

        pub const LANGUAGES: &[Language] = &[$(Language::$variant,)+];
        pub const CODES: &[&str] = &["auto", $($code,)+];

        impl Language {
            pub fn code(self) -> &'static str {
                match self {
                    $(Self::$variant => $code,)+
                    Self::System => "auto",
                }
            }

            pub fn from_code(code: &str) -> Option<Self> {
                // IPC normalizes the entire command, including regional
                // tags such as en-GB. Always return the catalog's own code.
                if code.eq_ignore_ascii_case("auto") {
                    return Some(Self::System);
                }
                LANGUAGES.iter().copied().find(|lang| lang.code().eq_ignore_ascii_case(code))
            }

            pub fn native_name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)+
                    Self::System => system_language().native_name(),
                }
            }
        }
    };
}

include!(concat!(env!("OUT_DIR"), "/catalog.rs"));

/// Keep the OS error number for diagnostics even when the interface and
/// the operating system use different languages. Preserve custom errors
/// and uncommon system messages that may contain more specific guidance.
pub fn io_error(error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    let Some(code) = error.raw_os_error() else {
        return error.to_string();
    };
    let reason = match error.kind() {
        ErrorKind::NotFound => text::os_not_found(),
        ErrorKind::PermissionDenied => text::os_no_permission(),
        ErrorKind::IsADirectory => text::os_is_directory(),
        ErrorKind::NotADirectory => text::os_not_directory(),
        ErrorKind::AlreadyExists => text::os_already_exists(),
        ErrorKind::ReadOnlyFilesystem => text::os_read_only(),
        ErrorKind::StorageFull => text::os_full(),
        ErrorKind::ConnectionRefused => text::os_refused(),
        ErrorKind::ConnectionReset => text::os_reset(),
        ErrorKind::AddrInUse => text::os_address_in_use(),
        ErrorKind::BrokenPipe => text::os_broken_pipe(),
        ErrorKind::TimedOut => text::os_timeout(),
        ErrorKind::WouldBlock => text::os_would_block(),
        _ => return error.to_string(),
    };
    text::os_error(code, reason)
}

static ACTIVE: AtomicUsize = AtomicUsize::new(Language::English as usize);
static SYSTEM: OnceLock<Language> = OnceLock::new();

// Hand-edited profiles accept the same spelling as the CLI. Serialization
// and STATUS always use the spelling from the catalog filename.
impl TryFrom<String> for Language {
    type Error = String;

    fn try_from(code: String) -> Result<Self, Self::Error> {
        Self::from_code(&code).ok_or_else(|| text::config_language(CODES.join(", ")))
    }
}

impl Language {
    pub fn is_system(&self) -> bool {
        *self == Self::System
    }

    pub fn resolve(self) -> Self {
        if self.is_system() {
            system_language()
        } else {
            self
        }
    }

    pub fn apply(self) {
        ACTIVE.store(self.resolve() as usize, Ordering::Relaxed);
    }
}

/// The effective code sent in STATUS, including when the preference is auto.
pub fn current() -> Language {
    LANGUAGES[ACTIVE.load(Ordering::Relaxed)]
}

/// A GUI application launched by Finder can lack a shell locale. Use the same
/// ordered system preferences in the GUI, the service and its command line tools.
pub fn use_system_languages(preferences: &str) {
    if !preferences.trim().is_empty() {
        let _ = SYSTEM.set(preferred(preferences));
    }
}

pub fn system_language() -> Language {
    *SYSTEM.get_or_init(|| {
        ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|key| std::env::var(key).ok().filter(|s| !s.trim().is_empty()))
            .map_or(Language::English, |s| preferred(&s))
    })
}

// Try each complete locale before its parents. A fallback to English must
// wait until all preferences, including subsequent languages, have been tried.
fn preferred(preferences: &str) -> Language {
    for entry in preferences.split(':') {
        let tag = entry
            .trim()
            .split(['.', '@'])
            .next()
            .unwrap_or("")
            .replace('_', "-");
        let mut candidate = tag.as_str();
        loop {
            if let Some(lang) = Language::from_code(candidate).filter(|lang| !lang.is_system()) {
                return lang;
            }
            let Some((parent, _)) = candidate.rsplit_once('-') else {
                break;
            };
            candidate = parent;
        }
    }
    Language::English
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn check_system_errors() {
        use std::io::{Error, ErrorKind};
        for (code, reason) in [
            (libc::ENOENT, text::os_not_found()),
            (libc::EACCES, text::os_no_permission()),
            (libc::EISDIR, text::os_is_directory()),
            (libc::ENOTDIR, text::os_not_directory()),
            (libc::EEXIST, text::os_already_exists()),
            (libc::EROFS, text::os_read_only()),
            (libc::ENOSPC, text::os_full()),
            (libc::ECONNREFUSED, text::os_refused()),
            (libc::ECONNRESET, text::os_reset()),
            (libc::EADDRINUSE, text::os_address_in_use()),
            (libc::EPIPE, text::os_broken_pipe()),
            (libc::ETIMEDOUT, text::os_timeout()),
            (libc::EAGAIN, text::os_would_block()),
        ] {
            assert_eq!(
                io_error(&Error::from_raw_os_error(code)),
                text::os_error(code, reason)
            );
        }
        let custom = Error::new(ErrorKind::NotFound, "missing profile");
        assert_eq!(io_error(&custom), "missing profile");
        let other = Error::from_raw_os_error(libc::ELOOP);
        assert_eq!(io_error(&other), other.to_string());
    }

    #[test]
    fn locale_order_and_variants() {
        for value in ["ru", "ru@work", "qzz:ru:de", ":ru", "auto:ru"] {
            assert_eq!(preferred(value), Language::Russian, "{value}");
        }
        for value in ["en:ru", "C", "POSIX", "qzz_QZ", "qzz", ""] {
            assert_eq!(preferred(value), Language::English, "{value}");
        }
        for value in ["de@euro", "de:ru:en", " qzz : de : ru"] {
            assert_eq!(preferred(value), Language::German, "{value}");
        }
        // A newly added regional catalog must supersede its parent.
        for (locale, region, parent) in [
            ("ru_RU.UTF-8", "ru-RU", Language::Russian),
            ("RU-ru", "ru-RU", Language::Russian),
            ("en_GB", "en-GB", Language::English),
            ("de_DE.UTF-8", "de-DE", Language::German),
            ("de-AT", "de-AT", Language::German),
            ("DE_ch", "de-CH", Language::German),
        ] {
            assert_eq!(
                preferred(locale),
                Language::from_code(region).unwrap_or(parent),
                "{locale}"
            );
        }
        for &language in LANGUAGES {
            let extended = format!("{}-x-test.UTF-8:en", language.code().replace('-', "_"));
            assert_eq!(preferred(&extended), language);
        }
    }

    #[test]
    fn automatic_locale_precedence() {
        use std::{env, process::Command};

        // Each child process has its own user preferences and locale cache.
        const EXPECTED: &str = "KBD53_TEST_LOCALE";
        if let Ok(expected) = env::var(EXPECTED) {
            Language::default().apply();
            assert_eq!(current().code(), expected);
            return;
        }
        for (language, all, messages, lang, expected) in [
            ("de:ru:en", "C", "en", "en", "de"),
            ("qzz:ru:en", "de", "en", "en", "ru"),
            ("", "en", "ru", "ru", "en"),
            ("", "", "ru.UTF-8", "en", "ru"),
            ("", "", "de", "ru", "de"),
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
    fn profile_uses_the_same_codes_as_the_command_line() {
        for &code in CODES {
            assert_eq!(
                Language::try_from(code.to_ascii_uppercase())
                    .unwrap()
                    .code(),
                code
            );
        }
        let error = Language::try_from("unknown-locale".to_owned()).unwrap_err();
        assert!(error.contains(&CODES.join(", ")));
        assert!(!error.contains("unknown-locale"));
    }

    #[test]
    fn preference_also_changes_formatted_messages() {
        assert!(Language::default().is_system());
        for &language in LANGUAGES {
            assert_eq!(Language::from_code(language.code()), Some(language));
            assert_eq!(
                Language::from_code(&language.code().to_ascii_uppercase()),
                Some(language)
            );
            assert!(!language.native_name().is_empty());
            assert!(!language.is_system());
            assert_eq!(language.resolve(), language);
            language.apply();
            assert_eq!(current(), language);
            #[cfg(unix)]
            check_system_errors();
        }
        assert_eq!(Language::from_code("auto"), Some(Language::System));
        assert_eq!(Language::from_code("xx"), None);
        use_system_languages("qzz:de:ru");
        assert_eq!(Language::System.resolve(), Language::German);
        Language::System.apply();
        assert_eq!(current(), Language::German);
        assert_eq!(text::panel_shift_shortcut("F12"), "Umschalt+F12");
        Language::Russian.apply();
        assert_eq!(text::panel_shift_shortcut("F12"), "Shift+F12");
        Language::English.apply();
        assert_eq!(text::mac_menu_settings(), "Settings…");
        Language::System.apply();
        assert_eq!(current().native_name(), "Deutsch");
    }
}
