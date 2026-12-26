//! Preferences are edited against a snapshot. All OS and file access runs
//! on the controls worker. A frame only reads the draft and cached maps.

#[cfg(target_os = "linux")]
use crate::system::ExtensionReason;
use kbd53_app::{dictionary, ipc, sources};
use kbd53_config::{AppsConfig, Config, LayoutsConfig, Rule, RulesConfig};
use kbd53_core::{rules::Dictionaries, Layout, LayoutId};
use kbd53_i18n::tr;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Layouts,
    Rules,
    Apps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Discard {
    Back,
    Reload,
    Close,
}

pub enum Save {
    Layouts(LayoutsConfig, LayoutsConfig),
    Rules(RulesConfig, RulesConfig),
    Apps(AppsConfig, AppsConfig),
}

pub enum Event {
    Open(Box<Editor>),
    Reviewed(u64, String),
    Picked(String),
    Saved,
}

#[derive(Default)]
pub struct Registry {
    pub method: &'static str,
    pub layouts: Vec<Layout>,
    pub current: Option<LayoutId>,
    pub note: Option<String>,
    #[cfg(target_os = "linux")]
    extension_reason: Option<ExtensionReason>,
}

impl Registry {
    #[cfg(target_os = "linux")]
    fn new(method: &'static str, controller: &dyn kbd53_platform::LayoutController) -> Self {
        match controller.list() {
            Ok(layouts) => Self {
                method,
                layouts,
                current: controller.current().ok(),
                ..Self::default()
            },
            Err(e) => Self::unavailable(method, e.to_string()),
        }
    }

    fn unavailable(method: &'static str, message: String) -> Self {
        Self {
            method,
            note: Some(message),
            ..Self::default()
        }
    }

    #[cfg(target_os = "linux")]
    fn read() -> Self {
        use kbd53_linux::layout;
        match layout::create() {
            Ok(desktop) => {
                let mut snapshot = Self::new(desktop.method, &*desktop.layout);
                if desktop.method == "GNOME shortcut + IBus" {
                    snapshot.note = Some(
                        tr(
                            "Без расширения GNOME доступны только две системные раскладки XKB. Выбор пары здесь этот предел не меняет.",
                            "Without the GNOME extension, only two system XKB layouts are available. Choosing a pair here does not change that limit.",
                        )
                        .into(),
                    );
                }
                snapshot
            }
            Err(error) => {
                let mut snapshot = Self::unavailable("Linux", error.to_string());
                if std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
                    && std::env::var("XDG_CURRENT_DESKTOP")
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .contains("gnome")
                {
                    if let Ok(info) = layout::gnome::source_info() {
                        snapshot.method = "GNOME Wayland";
                        snapshot.extension_reason = ExtensionReason::for_sources(&info);
                        snapshot.layouts = info.layouts;
                    }
                }
                snapshot
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub fn read() -> Self {
        const NAME: &str = "macOS · TIS";
        match kbd53_macos::desktop::source_info() {
            Ok(info) => Self {
                method: NAME,
                layouts: info.layouts,
                current: info.current,
                note: info.setup_hint.map(str::to_owned),
            },
            Err(error) => Self::unavailable(NAME, error.to_string()),
        }
    }

    // TIS may return layouts in a new order after a switch. For previews
    // use exactly the order the running service uses until its next restart.
    fn apply_order(&mut self, reply: &str) -> bool {
        let Some(list) = reply.strip_prefix("OK ") else {
            return false;
        };
        let mut order = Vec::with_capacity(self.layouts.len());
        for item in list.split(',') {
            let Some((_, id)) = item.split_once('=') else {
                return false;
            };
            if order.contains(&id) || !self.layouts.iter().any(|l| l.display_name == id) {
                return false;
            }
            order.push(id);
        }
        if order.len() != self.layouts.len() {
            return false;
        }
        self.layouts
            .sort_by_key(|l| order.iter().position(|&id| l.display_name == id));
        true
    }
}

pub struct Editor {
    pub page: Page,
    pub cfg: Config,
    original_layouts: LayoutsConfig,
    original_rules: RulesConfig,
    original_apps: AppsConfig,
    pub picked: Option<String>,
    pub registry: Registry,
    pub sources: Vec<sources::Source>,
    dictionaries: Dictionaries,
    pub sample: String,
    pub source: LayoutId,
    preview: Option<String>,
    pub advanced: bool,
    pub rule: Rule,
    pub editing: Option<usize>,
    pub review: Option<(u64, String)>,
    pub discard: Option<Discard>,
}

impl Editor {
    pub fn open(page: Page, cfg: Config, running: bool) -> Self {
        let mut registry = if page == Page::Apps {
            Registry::default()
        } else {
            Registry::read()
        };
        // A service using the previous two sources can no longer supply
        // the order. A restart prompt would hide the required setup step.
        #[cfg(target_os = "linux")]
        if let Some(reason) = registry.extension_reason {
            let button = tr(
                "Кнопка «Включить…» на главном экране.",
                "Use Enable… on the main screen.",
            );
            registry.note = Some(format!("{} {button}", reason.instructions(running)));
            return Self::from_registry(page, cfg, registry);
        }
        if running && page != Page::Apps {
            let order = ipc::send(&ipc::socket_path(&cfg), "LAYOUTS");
            if !order.is_ok_and(|reply| registry.apply_order(&reply)) {
                registry.note = Some(
                    tr(
                        "Список клавиатур изменился или недоступен. Перезапустите службу перед исправлением.",
                        "The keyboard list changed or is unavailable. Restart the service before fixing text.",
                    )
                    .into(),
                );
            }
        }
        Self::from_registry(page, cfg, registry)
    }

    fn from_registry(page: Page, cfg: Config, registry: Registry) -> Self {
        let layouts = &registry.layouts;
        let sources = sources::describe(layouts, registry.current, &cfg);
        let dictionaries = dictionary::build(
            &cfg.rules.dictionaries,
            layouts,
            &dictionary::default_dirs(),
        );
        let source = layouts
            .iter()
            .find(|l| l.code == "us")
            .or_else(|| layouts.iter().find(|l| Some(l.id) == registry.current))
            .or_else(|| layouts.first());
        let sample = if source.is_some_and(|l| l.language == "ru") {
            "руддщ"
        } else {
            "ghbdtn"
        };
        let source = source.map_or(LayoutId(0), |l| l.id);
        Self {
            page,
            original_layouts: cfg.layouts.clone(),
            original_rules: cfg.rules.clone(),
            original_apps: cfg.apps.clone(),
            picked: None,
            cfg,
            registry,
            sources,
            dictionaries,
            sample: sample.into(),
            source,
            preview: None,
            advanced: false,
            rule: Rule::keep(String::new()),
            editing: None,
            review: None,
            discard: None,
        }
    }

    pub fn changed(&self) -> bool {
        self.cfg.layouts != self.original_layouts
            || self.cfg.rules != self.original_rules
            || self.cfg.apps != self.original_apps
    }

    pub fn dirty(&self) -> bool {
        self.changed() || self.has_rule_draft()
    }

    // Intercept window close while edits or a rule draft are unsaved.
    pub fn confirm_close(&mut self) -> bool {
        if self.dirty() {
            self.discard = Some(Discard::Close);
            false
        } else {
            true
        }
    }

    pub fn save(&self) -> Box<Save> {
        Box::new(match self.page {
            Page::Layouts => Save::Layouts(self.original_layouts.clone(), self.cfg.layouts.clone()),
            Page::Rules => Save::Rules(
                self.original_rules.clone(),
                self.rules_with_draft()
                    .unwrap_or_else(|| self.cfg.rules.clone()),
            ),
            Page::Apps => Save::Apps(self.original_apps.clone(), self.cfg.apps.clone()),
        })
    }

    pub fn invalidate(&mut self) {
        self.preview = None;
        self.discard = None;
    }

    pub fn preview(&mut self) -> &str {
        if self.preview.is_none() {
            let draft;
            let cfg = match self.rules_with_draft() {
                Some(rules) => {
                    draft = Config {
                        rules,
                        ..self.cfg.clone()
                    };
                    &draft
                }
                None => &self.cfg,
            };
            self.preview = Some(sources::preview::describe(
                cfg,
                &self.registry.layouts,
                &self.dictionaries,
                self.source,
                &self.sample,
            ));
        }
        self.preview.as_deref().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kbd53_core::LayoutMap;

    fn sample_layouts() -> Vec<Layout> {
        [(0, "us", "en", "ghbdtn"), (1, "ru", "ru", "привет")]
            .into_iter()
            .map(|(id, code, language, letters)| {
                let mut map = LayoutMap::new();
                for (i, ch) in letters.chars().enumerate() {
                    map.insert(i as u32, ch, ch.to_uppercase().next().unwrap());
                }
                map.insert(57, ' ', ' ');
                Layout {
                    id: LayoutId(id),
                    code: code.into(),
                    language: language.into(),
                    display_name: code.into(),
                    map,
                }
            })
            .collect()
    }

    fn test_editor(mut cfg: Config) -> Editor {
        // The native registry needs the AppKit main loop. Unit tests run
        // on worker threads and should never inspect the user's desktop.
        cfg.rules.dictionaries.clear();
        let registry = Registry {
            layouts: sample_layouts(),
            ..Registry::default()
        };
        Editor::from_registry(Page::Rules, cfg, registry)
    }

    #[test]
    fn saving_and_previewing_a_rule_draft_leaves_the_editor_untouched() {
        let mut cfg = Config::default();
        cfg.rules.entries.push(Rule::keep("existing".into()));
        let mut editor = test_editor(cfg);
        editor
            .dictionaries
            .insert(LayoutId(1), ["привет".into()].into());

        editor.editing = Some(0);
        editor.rule = Rule::keep("ghbdtn".into());
        assert!(editor.preview().ends_with("Правило — оставить как есть"));
        let Save::Rules(old, candidate) = *editor.save() else {
            panic!("expected Rules save payload");
        };
        assert_eq!(old.entries, [Rule::keep("existing".into())]);
        assert_eq!(candidate.entries, [Rule::keep("ghbdtn".into())]);
        // Simulating a failed save: draft, row 0, editing slot and sample stay intact.
        assert_eq!(editor.cfg.rules.entries, [Rule::keep("existing".into())]);
        assert_eq!(editor.editing, Some(0));
        assert_eq!(editor.rule, Rule::keep("ghbdtn".into()));
        assert_eq!(editor.sample, "ghbdtn");

        // An invalid draft must never affect preview or replace saved rules.
        editor.rule = Rule {
            prefix: true,
            ..Rule::keep("g".into())
        };
        editor.invalidate();
        assert!(editor.preview().contains("привет (ru)"));
        assert!(!editor.preview().contains("Правило —"));
    }

    #[test]
    fn new_rule_draft_applies_to_save_and_preview_without_committing() {
        let mut editor = test_editor(Config::default());
        editor
            .dictionaries
            .insert(LayoutId(1), ["привет".into()].into());
        editor.source = LayoutId(0);
        editor.sample = "ghbdtn".into();
        editor.rule = Rule::keep("ghbdtn".into());

        assert!(editor.preview().ends_with("Правило — оставить как есть"));
        let Save::Rules(old, candidate) = *editor.save() else {
            panic!("expected Rules save payload");
        };
        assert!(old.entries.is_empty());
        assert_eq!(candidate.entries, [Rule::keep("ghbdtn".into())]);
        assert!(editor.cfg.rules.entries.is_empty());
        assert_eq!(editor.rule.pattern, "ghbdtn");
    }

    #[test]
    fn close_requests_confirmation_only_when_dirty() {
        let mut editor = test_editor(Config::default());
        assert!(editor.confirm_close());
        assert_eq!(editor.discard, None);

        editor.rule = Rule::keep("ghbdtn".into());
        assert!(!editor.confirm_close());
        assert_eq!(editor.discard, Some(Discard::Close));
        assert_eq!(editor.rule.pattern, "ghbdtn");

        editor.invalidate();
        assert_eq!(editor.discard, None);
        assert_eq!(editor.rule.pattern, "ghbdtn");

        editor.rule = Rule::keep(String::new());
        assert!(editor.confirm_close());

        editor.cfg.rules.suggest_exceptions = !editor.cfg.rules.suggest_exceptions;
        assert!(!editor.confirm_close());
        assert_eq!(editor.discard, Some(Discard::Close));
    }
}
