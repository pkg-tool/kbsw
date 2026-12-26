//! TOML configuration. See examples/config.toml.

use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;

use kbd53_i18n::Language;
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
            return Err("detection.min_word_len must not exceed detection.max_word_len".into());
        }
        if self.detection.idle_reset_ms == 0 {
            return Err("detection.idle_reset_ms must be > 0".into());
        }
        if !matches!(
            self.general.log_level.as_str(),
            "trace" | "debug" | "info" | "warn" | "error"
        ) {
            return Err("general.log_level must be one of trace|debug|info|warn|error".into());
        }
        self.general.validate_keys()?;
        self.layouts.validate()?;
        self.rules.validate()?;
        self.apps.validate()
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
    #[serde(alias = "doublerightoption", alias = "double-right-option")]
    DoubleRightOption,
    #[serde(rename = "off", alias = "Off")]
    Off,
}

impl Hotkey {
    fn is_off(&self) -> bool {
        *self == Self::Off
    }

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
            Self::DoubleRightOption => "DoubleRightOption",
            Self::Off => "off",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct GeneralConfig {
    /// Language of the interface. Never restricts the keyboard layout list.
    #[serde(skip_serializing_if = "Language::is_system")]
    pub language: Language,
    pub log_level: String,
    pub paused: bool,
    pub auto: bool,
    pub hotkey: Hotkey,
    /// An independent selection-only command.
    #[serde(skip_serializing_if = "Hotkey::is_off")]
    pub case_hotkey: Hotkey,
    /// Repeat the previous-word command in system layout order.
    pub cycle_word: bool,
}

impl GeneralConfig {
    pub fn validate_keys(&self) -> Result<(), String> {
        if self.hotkey == Hotkey::DoubleRightOption {
            return Err(
                "DoubleRightOption is available only for general.case_hotkey on Mac".into(),
            );
        }
        if self.case_hotkey == Hotkey::DoubleShift {
            return Err("DoubleShift is reserved for general.hotkey".into());
        }
        if !cfg!(target_os = "macos") && self.case_hotkey == Hotkey::DoubleRightOption {
            return Err("DoubleRightOption requires macOS".into());
        }
        if self.case_hotkey != Hotkey::Off && self.hotkey == self.case_hotkey {
            return Err("general.hotkey and general.case_hotkey must use different keys".into());
        }
        Ok(())
    }
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: Language::System,
            log_level: "info".into(),
            paused: false,
            auto: true,
            hotkey: if cfg!(target_os = "macos") {
                Hotkey::DoubleShift
            } else {
                Hotkey::Pause
            },
            cycle_word: false,
            case_hotkey: Hotkey::Off,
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LayoutsConfig {
    /// Symmetric automatic pairs. A leading '=' selects only the full ID.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pairs: Vec<[String; 2]>,
    /// Exact source IDs for manual conversion. Empty means all layouts.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub manual: Vec<String>,
}

impl LayoutsConfig {
    /// Each layout is represented by (base code, full source ID).
    #[must_use]
    pub fn allows_pair(&self, from: (&str, &str), to: (&str, &str)) -> bool {
        self.pairs.is_empty()
            || self
                .pairs
                .iter()
                .any(|pair| Self::matches_pair(pair, from, to))
    }

    /// Resolve a stored pair when editing the current set of sources.
    #[must_use]
    pub fn matches_pair([a, b]: &[String; 2], from: (&str, &str), to: (&str, &str)) -> bool {
        (Self::matches_selector(from, a) && Self::matches_selector(to, b))
            || (Self::matches_selector(from, b) && Self::matches_selector(to, a))
    }

    #[must_use]
    pub fn matches_selector((code, id): (&str, &str), selector: &str) -> bool {
        match selector.strip_prefix('=') {
            Some(exact) => exact == id,
            None => selector == code || selector == id,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.manual.len() == 1 {
            return Err("layouts.manual must be empty or contain at least two layouts".into());
        }
        for selector in self.pairs.iter().flatten() {
            if !valid_id(selector.strip_prefix('=').unwrap_or(selector)) {
                return Err(
                    "layouts.pairs requires a layout code or an exact ID prefixed by '='".into(),
                );
            }
        }
        let mut seen = HashSet::new();
        for id in &self.manual {
            if !valid_id(id) || !seen.insert(id) {
                return Err("layouts.manual requires distinct full layout IDs".into());
            }
        }
        Ok(())
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.trim() == id && !id.starts_with('=') && !id.chars().any(char::is_control)
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub pattern: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prefix: bool,
    /// An absent target protects the word from automatic correction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default = "enabled", skip_serializing_if = "is_enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

fn is_enabled(value: &bool) -> bool {
    *value
}

impl Rule {
    #[must_use]
    pub fn keep(pattern: String) -> Self {
        Self {
            pattern,
            prefix: false,
            target: None,
            enabled: true,
        }
    }

    pub(crate) fn key(&self) -> (bool, String) {
        (self.prefix, self.pattern.to_lowercase())
    }
}

impl fmt::Debug for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rule")
            .field("prefix", &self.prefix)
            .field("has_target", &self.target.is_some())
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RulesConfig {
    /// Languages whose dictionaries should be loaded. The actual paths
    /// are resolved at the app layer relative to
    /// `$XDG_DATA_HOME/kbd53/dicts/`.
    pub dictionaries: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<Rule>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub suggest_exceptions: bool,
}

impl Default for RulesConfig {
    fn default() -> Self {
        Self {
            dictionaries: vec!["en".into(), "ru".into(), "de".into()],
            entries: Vec::new(),
            suggest_exceptions: false,
        }
    }
}

impl RulesConfig {
    pub fn validate(&self) -> Result<(), String> {
        let mut seen = HashSet::new();
        for (index, rule) in self.entries.iter().enumerate() {
            let min = if rule.prefix { 2 } else { 1 };
            if !(min..=256).contains(&rule.pattern.chars().count())
                || rule
                    .pattern
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(format!(
                    "rules.entries[{index}].pattern requires {min}..=256 characters without whitespace or controls"
                ));
            }
            if !seen.insert(rule.key()) {
                return Err(format!(
                    "rules.entries[{index}].pattern duplicates another rule"
                ));
            }
            if rule.target.as_deref().is_some_and(|id| !valid_id(id)) {
                return Err(format!(
                    "rules.entries[{index}].target requires a full layout ID"
                ));
            }
        }
        Ok(())
    }
}

/// A per-application policy. Global pause and protected fields still apply.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AppMode {
    #[default]
    Global,
    Manual,
    Off,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AppsConfig {
    /// Application IDs that disable correction and input history.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocklist: Vec<String>,
    /// Application IDs that allow only explicit corrections and undo.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub manual_only: Vec<String>,
    /// Keep confirmed source IDs in memory while this service is running.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub remember_layout: bool,
}

impl AppsConfig {
    #[must_use]
    pub fn is_settings(id: &str) -> bool {
        id.eq_ignore_ascii_case("io.github.kbd53.ui") || id.eq_ignore_ascii_case("kbd53-ui")
    }

    /// Unknown identity inherits the strongest configured restriction.
    /// Keep the legacy ASCII case-insensitive comparison for desktop IDs.
    #[must_use]
    pub fn mode(&self, app: Option<&str>) -> AppMode {
        if self.blocklist.is_empty() && self.manual_only.is_empty() {
            return AppMode::Global;
        }
        let app = app.filter(|id| Self::usable_id(id));
        let applies = |ids: &[String]| match app {
            Some(id) => ids.iter().any(|entry| entry.eq_ignore_ascii_case(id)),
            None => !ids.is_empty(),
        };
        if applies(&self.blocklist) {
            AppMode::Off
        } else if applies(&self.manual_only) {
            AppMode::Manual
        } else {
            AppMode::Global
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        // Old blocklists were unrestricted. Keep them intact, even if they
        // contain duplicates or overlap a new manual-only entry.
        if self.manual_only.iter().any(|id| !Self::usable_id(id)) {
            return Err("apps.manual_only requires valid application IDs".into());
        }
        Ok(())
    }

    #[must_use]
    pub fn usable_id(id: &str) -> bool {
        !id.is_empty() && id.trim() == id && !id.chars().any(char::is_control)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct IpcConfig {
    /// Path to the unix socket. Empty = `$XDG_RUNTIME_DIR/kbd53.sock`.
    pub socket: PathBuf,
}
