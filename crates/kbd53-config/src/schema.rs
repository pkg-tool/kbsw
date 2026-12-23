//! TOML configuration. See examples/config.toml.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub general: GeneralConfig,
    pub detection: DetectionConfig,
    pub layouts: LayoutsConfig,
    pub rules: RulesConfig,
    pub apps: AppsConfig,
    // Older versions wrote these tables. Autostart now uses XDG directly.
    #[serde(rename = "model", skip_serializing)]
    pub legacy_model: Option<toml::Table>,
    #[serde(rename = "autostart", skip_serializing)]
    pub legacy_autostart: Option<toml::Table>,
    pub ipc: IpcConfig,
}

impl Config {
    /// Semantic validation. Syntax is checked by serde.
    pub fn validate(&self) -> Result<(), String> {
        if self.detection.min_word_len == 0 || self.detection.max_word_len > 256 {
            return Err("word lengths must be within 1..=256".into());
        }
        if self.detection.switch_settle_ms > 2000 {
            return Err("detection.switch_settle_ms must be <= 2000".into());
        }
        if self.detection.min_word_len > self.detection.max_word_len {
            return Err(format!(
                "detection.min_word_len ({}) > detection.max_word_len ({})",
                self.detection.min_word_len, self.detection.max_word_len
            ));
        }
        if self.detection.idle_reset_ms == 0 {
            return Err("detection.idle_reset_ms must be > 0".into());
        }
        if !matches!(
            self.general.log_level.as_str(),
            "trace" | "debug" | "info" | "warn" | "error"
        ) {
            return Err(format!(
                "general.log_level must be one of trace|debug|info|warn|error (got {:?})",
                self.general.log_level
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hotkey {
    #[serde(alias = "pause")]
    #[cfg_attr(
        target_os = "macos",
        serde(rename = "F15", alias = "f15", alias = "Pause")
    )]
    Pause,
    #[serde(alias = "f12")]
    F12,
    #[serde(alias = "doubleshift", alias = "double-shift")]
    DoubleShift,
    #[serde(rename = "off", alias = "Off")]
    Off,
}

impl Hotkey {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pause => {
                if cfg!(target_os = "macos") {
                    "F15"
                } else {
                    "Pause"
                }
            }
            Self::F12 => "F12",
            Self::DoubleShift => "DoubleShift",
            Self::Off => "off",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct GeneralConfig {
    pub log_level: String,
    pub paused: bool,
    pub auto: bool,
    pub hotkey: Hotkey,
    /// Repeat the previous-word command in system layout order.
    pub cycle_word: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            log_level: "info".into(),
            paused: false,
            auto: true,
            hotkey: if cfg!(target_os = "macos") {
                Hotkey::DoubleShift
            } else {
                Hotkey::Pause
            },
            cycle_word: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DetectionConfig {
    pub max_word_len: usize,
    pub min_word_len: usize,
    pub idle_reset_ms: u64,
    pub allow_retype: bool,
    pub return_layout_after_retype: bool,
    /// Upper bound for the desktop to confirm a new keyboard layout.
    pub switch_settle_ms: u64,
}

impl Default for DetectionConfig {
    fn default() -> Self {
        Self {
            max_word_len: 64,
            min_word_len: 3,
            idle_reset_ms: 2000,
            allow_retype: true,
            return_layout_after_retype: false,
            switch_settle_ms: 250,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LayoutsConfig {
    /// Layout pairs that auto-switching is allowed to use. Empty =
    /// every system-installed layout is eligible.
    pub pairs: Vec<[String; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RulesConfig {
    /// Languages whose dictionaries should be loaded. The actual paths
    /// are resolved at the app layer relative to
    /// `$XDG_DATA_HOME/kbd53/dicts/`.
    pub dictionaries: Vec<String>,
}

impl Default for RulesConfig {
    fn default() -> Self {
        Self {
            dictionaries: vec!["en".into(), "ru".into(), "de".into()],
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AppsConfig {
    /// `application_id` / `WM_CLASS` of apps where kbd53 stays silent.
    pub blocklist: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct IpcConfig {
    /// Path to the unix socket. Empty = `$XDG_RUNTIME_DIR/kbd53.sock`.
    pub socket: PathBuf,
}
