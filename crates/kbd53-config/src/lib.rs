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

pub mod schema;

use std::path::{Path, PathBuf};

use thiserror::Error;
use tracing::{debug, info};

pub use schema::{
    AppsConfig, Config, DetectionConfig, GeneralConfig, Hotkey, IpcConfig, LayoutsConfig,
    RulesConfig,
};

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse config at {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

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

/// Load config either from an explicit path or from the default
/// location. If the file does not exist we fall back to
/// `Config::default()` (logged at info level).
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

    if explicit.is_none() && !path.exists() {
        debug!(path = %path.display(), "config file does not exist, using defaults");
        return Ok(Config::default());
    }

    let bytes = std::fs::read_to_string(&path).map_err(|e| ConfigError::Io {
        path: path.clone(),
        source: e,
    })?;
    let cfg: Config = toml::from_str(&bytes).map_err(|e| ConfigError::Parse {
        path: path.clone(),
        source: e,
    })?;
    cfg.validate().map_err(ConfigError::Validation)?;
    info!(path = %path.display(), "loaded config");
    Ok(cfg)
}

/// Save an explicit UI preference without losing comments or unrelated keys.
pub fn set_auto(explicit: Option<&Path>, enabled: bool) -> Result<(), String> {
    set_general(explicit, "auto", toml_edit::value(enabled))
}

pub fn set_cycle_word(explicit: Option<&Path>, enabled: bool) -> Result<(), String> {
    // Omit the default so a user can switch back to a pre-9.1 daemon.
    let value = if enabled {
        toml_edit::value(true)
    } else {
        toml_edit::Item::None
    };
    set_general(explicit, "cycle_word", value)
}

pub fn set_hotkey(explicit: Option<&Path>, hotkey: Hotkey) -> Result<(), String> {
    set_general(explicit, "hotkey", toml_edit::value(hotkey.name()))
}

fn set_general(explicit: Option<&Path>, key: &str, value: toml_edit::Item) -> Result<(), String> {
    let path = explicit
        .map(PathBuf::from)
        .or_else(default_path)
        .ok_or("Не удалось определить путь к настройкам")?;
    let path = if path.is_symlink() {
        path.canonicalize().map_err(|e| e.to_string())?
    } else {
        path
    };
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let source = match std::fs::read_to_string(&path) {
        Ok(source) => source,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    let mut doc = source
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| e.to_string())?;
    if !doc.contains_key("general") {
        doc["general"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let general = doc["general"]
        .as_table_like_mut()
        .ok_or("general должен быть таблицей")?;
    if value.is_none() {
        general.remove(key);
    } else {
        general.insert(key, value);
    }
    let content = doc.to_string();
    let cfg: Config = toml::from_str(&content).map_err(|e| e.to_string())?;
    cfg.validate()?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut file, content.as_bytes()).map_err(|e| e.to_string())?;
    file.persist(&path).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
