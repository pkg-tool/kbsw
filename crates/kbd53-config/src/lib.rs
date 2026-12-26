//! kbd53 TOML configuration.
//!
//! The schema and a sample config are documented in examples/config.toml.
//! Source priority:
//! 1. The path passed explicitly (CLI `--config`).
//! 2. `$XDG_CONFIG_HOME/kbd53/config.toml`.
//! 3. `$HOME/.config/kbd53/config.toml`.
//!
//! If no file is present the built-in defaults are used.

#![forbid(unsafe_code)]

mod save;
pub mod schema;

use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use thiserror::Error;
use tracing::{debug, info};

pub use save::{
    set_apps, set_auto, set_case_hotkey, set_cycle_word, set_hotkey, set_language, set_layouts,
    set_rules,
};
pub use schema::{
    AppMode, AppsConfig, Config, DetectionConfig, GeneralConfig, Hotkey, IpcConfig, LayoutsConfig,
    Rule, RulesConfig,
};

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    // Both TOML parsers keep the input in their error, including private
    // patterns. Retain only the location, even in Debug and Error::source.
    #[error("failed to parse config at {path}{location}")]
    Parse { path: PathBuf, location: String },

    #[error("config validation failed: {0}")]
    Validation(String),
}

/// Default location of the config file.
#[must_use]
fn default_path() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(dir.join("kbd53/config.toml"))
}

// clap emits help before it returns any parsed flags. Look up only the
// profile path at this stage, leaving validation to clap and load().
fn command_path(args: impl IntoIterator<Item = OsString>) -> Option<PathBuf> {
    let mut args = args.into_iter();
    while let Some(value) = args.next() {
        if value == "--" {
            break;
        }
        if value == "--config" {
            return args.next().map(PathBuf::from);
        }
        if let Some(path) = value.as_bytes().strip_prefix(b"--config=") {
            return Some(PathBuf::from(std::ffi::OsStr::from_bytes(path)));
        }
    }
    None
}

/// Pick a language for help and the initial frame. Don't open special
/// files or block recovery commands on an invalid profile.
pub fn init_language() {
    command_path(std::env::args_os().skip(1))
        .or_else(default_path)
        .filter(|path| path.is_file())
        .and_then(|path| load(Some(&path)).ok())
        .map(|config| config.general.language)
        .unwrap_or_default()
        .apply();
}

/// Load config either from an explicit path or from the default
/// location. Only an absent default file uses `Config::default()`.
/// A broken link or unreadable profile may contain application exclusions.
pub fn load(explicit: Option<&Path>) -> Result<Config, ConfigError> {
    let path = match explicit {
        Some(p) => p.to_path_buf(),
        None => match default_path() {
            Some(p) => p,
            None => {
                info!("no XDG_CONFIG_HOME / HOME — using built-in defaults");
                return Ok(Config::default());
            }
        },
    };

    let bytes = match std::fs::read_to_string(&path) {
        Ok(bytes) => bytes,
        Err(source)
            if explicit.is_none()
                && source.kind() == ErrorKind::NotFound
                && std::fs::symlink_metadata(&path)
                    .is_err_and(|e| e.kind() == ErrorKind::NotFound) =>
        {
            debug!(path = %path.display(), "config file does not exist, using defaults");
            return Ok(Config::default());
        }
        Err(source) => return Err(ConfigError::Io { path, source }),
    };
    let cfg = parse(&path, &bytes)?;
    info!(path = %path.display(), "loaded config");
    Ok(cfg)
}

fn parse(path: &Path, text: &str) -> Result<Config, ConfigError> {
    let cfg: Config = toml::from_str(text).map_err(|err| parse_error(path, text, err.span()))?;
    cfg.validate().map_err(ConfigError::Validation)?;
    Ok(cfg)
}

fn parse_error(path: &Path, text: &str, span: Option<std::ops::Range<usize>>) -> ConfigError {
    let mut location = String::new();
    if let Some(before) = span.and_then(|s| text.get(..s.start)) {
        let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
        let start = before.rsplit('\n').next().unwrap_or_default();
        let column = start.chars().count() + 1;
        location = format!(" at line {line}, column {column}");
        // Even a key may carry user text. Only report known setting names.
        let key = start
            .rsplit_once('=')
            .and_then(|(lhs, _)| lhs.rsplit(['.', '{', ',']).next().map(str::trim));
        if let Some(field) = key.filter(|k| {
            matches!(
                *k,
                "pattern"
                    | "target"
                    | "enabled"
                    | "prefix"
                    | "entries"
                    | "suggest_exceptions"
                    | "dictionaries"
                    | "pairs"
                    | "manual"
                    | "auto"
                    | "hotkey"
                    | "case_hotkey"
                    | "language"
                    | "paused"
                    | "log_level"
                    | "cycle_word"
                    | "min_word_len"
                    | "max_word_len"
                    | "idle_reset_ms"
                    | "allow_retype"
                    | "return_layout_after_retype"
                    | "switch_settle_ms"
                    | "blocklist"
                    | "manual_only"
                    | "remember_layout"
                    | "socket"
            )
        }) {
            location.push_str(&format!(" ({field})"));
        }
    }
    ConfigError::Parse {
        path: path.to_owned(),
        location,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_uses_the_cli_profile_before_rendering_help() {
        let path = PathBuf::from(std::ffi::OsStr::from_bytes(b"work \xff.toml"));
        let mut joined = OsString::from("--config=");
        joined.push(&path);
        assert_eq!(
            command_path([joined, "--help".into()]).as_ref(),
            Some(&path)
        );
        assert_eq!(
            command_path(["--config".into(), path.clone().into()]),
            Some(path)
        );
        assert_eq!(command_path(["--".into(), "--config=skip".into()]), None);
        assert_eq!(command_path(["--config".into()]), None);
    }

    #[test]
    fn defaults_validate() {
        Config::default()
            .validate()
            .expect("defaults must validate");
    }

    #[test]
    fn example_keeps_the_platform_defaults() {
        let cfg: Config = toml::from_str(include_str!("../../../examples/config.toml")).unwrap();
        cfg.validate().unwrap();
        assert_eq!(cfg.general, GeneralConfig::default());
        for key in [Hotkey::Pause, Hotkey::F12, Hotkey::DoubleShift, Hotkey::Off] {
            let configured: GeneralConfig =
                toml::from_str(&format!("hotkey = \"{}\"", key.name())).unwrap();
            assert_eq!(configured.hotkey, key);
        }
    }

    #[test]
    fn parses_minimal_toml() {
        let src = r#"
            [general]
            log_level = "debug"

            [detection]
            min_word_len = 4
            max_word_len = 32
        "#;
        let cfg: Config = toml::from_str(src).expect("parse");
        assert!(!cfg.general.cycle_word);
        assert_eq!(cfg.general.log_level, "debug");
        assert_eq!(cfg.detection.min_word_len, 4);
        assert_eq!(cfg.detection.max_word_len, 32);
        cfg.validate().expect("validate");
    }

    #[test]
    fn rejects_inverted_word_length_bounds() {
        let cfg = Config {
            detection: DetectionConfig {
                min_word_len: 10,
                max_word_len: 4,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn toggles_preserve_comments_old_tables_and_custom_settings() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        let original = "# note\n[detection]\nswitch_settle_ms = 800\n[autostart]\nmanaged = false\n[model]\nenabled = false\n";
        std::fs::write(&path, original).unwrap();
        set_auto(Some(&path), false).unwrap();
        set_cycle_word(Some(&path), true).unwrap();
        set_hotkey(Some(&path), Hotkey::DoubleShift).unwrap();
        let config = load(Some(&path)).unwrap();
        assert_eq!(config.general.hotkey, Hotkey::DoubleShift);
        assert!(config.general.cycle_word);
        assert!(!config.general.auto);
        assert_eq!(config.detection.switch_settle_ms, 800);
        set_cycle_word(Some(&path), false).unwrap();
        assert!(!load(Some(&path)).unwrap().general.cycle_word);
        let saved = std::fs::read_to_string(path).unwrap();
        assert!(saved.contains(original));
        assert!(!saved.contains("cycle_word"));
    }

    #[test]
    fn malformed_user_settings_are_not_overwritten() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        for invalid in ["[general", "[detection]\nmin_word_len = 0"] {
            std::fs::write(&path, invalid).unwrap();
            assert!(set_auto(Some(&path), true).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
        }
    }
}
