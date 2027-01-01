//! Preferences are edited against a snapshot. All OS and file access runs
//! on the controls worker. A frame only reads the draft and cached maps.

#[cfg(target_os = "linux")]
use crate::system::ExtensionReason;
use kbd53_app::{dictionary, ipc, sources};
use kbd53_config::{AppsConfig, Config, LayoutsConfig, Rule, RulesConfig};
use kbd53_core::{rules::Dictionaries, Layout, LayoutId};
use kbd53_i18n::{text, Language};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Layouts,
    Rules,
    Apps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Correction,
    Editor(Page),
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Discard {
    Navigate(Destination),
    Reload,
    Close,
    #[cfg(target_os = "macos")]
    Quit,
}

pub enum Save {
    Layouts(LayoutsConfig, LayoutsConfig),
    Rules(RulesConfig, RulesConfig),
    Apps(AppsConfig, AppsConfig),
}

pub enum Event {
    Open(Box<Editor>),
    Layouts(Box<LayoutSnapshot>),
    ActiveLayout(Option<LayoutId>),
    Reviewed(u64, String),
    Picked(String),
    Saved,
}

pub struct LayoutSnapshot {
    pub registry: Registry,
    pub sources: Vec<sources::Source>,
    pub dictionaries: Option<Dictionaries>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Note {
    Unavailable(Language, String),
    LayoutsChanged,
    #[cfg(target_os = "linux")]
    Ibus,
    #[cfg(target_os = "linux")]
    Extension(ExtensionReason, bool),
    #[cfg(target_os = "macos")]
    Setup,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct LayoutEntry {
    pub(crate) id: LayoutId,
    pub(crate) display_name: String,
    code: String,
    language: String,
}

pub(crate) fn layout_entries(layouts: &[Layout]) -> Vec<LayoutEntry> {
    layouts
        .iter()
        .map(|l| LayoutEntry {
            id: l.id,
            display_name: l.display_name.clone(),
            code: l.code.clone(),
            language: l.language.clone(),
        })
        .collect()
}

#[derive(Default)]
pub struct Registry {
    pub method: &'static str,
    pub layouts: Vec<Layout>,
    pub current: Option<LayoutId>,
    note: Option<Note>,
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

    pub(crate) fn unavailable(method: &'static str, message: String) -> Self {
        Self {
            method,
            note: Some(Note::Unavailable(kbd53_i18n::current(), message)),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(layouts: Vec<Layout>, current: Option<LayoutId>) -> Self {
        Self {
            method: "test",
            layouts,
            current,
            ..Self::default()
        }
    }

    #[cfg(target_os = "linux")]
    fn read_with_controller() -> (Self, Option<Box<dyn kbd53_platform::LayoutController>>) {
        use kbd53_linux::layout;
        match layout::create() {
            Ok(desktop) => {
                let mut snapshot = Self::new(desktop.method, &*desktop.layout);
                if desktop.method == "GNOME shortcut + IBus" {
                    snapshot.note = Some(Note::Ibus);
                }
                (snapshot, Some(desktop.layout))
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
                (snapshot, None)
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
                note: info.setup_hint.map(|_| Note::Setup),
            },
            Err(error) => Self::unavailable(NAME, error.to_string()),
        }
    }

    fn finish_snapshot(&mut self, socket: Option<&std::path::Path>) {
        // A service using the previous two sources can no longer supply
        // the order. A restart prompt would hide the required setup step.
        #[cfg(target_os = "linux")]
        if let Some(reason) = self.extension_reason {
            self.note = Some(Note::Extension(reason, socket.is_some()));
            return;
        }
        if let Some(socket) = socket.filter(|_| !matches!(self.note, Some(Note::Unavailable(..)))) {
            let order = ipc::send(socket, "LAYOUTS");
            if !order.is_ok_and(|reply| self.apply_order(&reply)) {
                self.note = Some(Note::LayoutsChanged);
            }
        }
    }

    pub(crate) fn snapshot_with_controller(
        socket: Option<&std::path::Path>,
        keep_controller: bool,
    ) -> (Self, Option<Box<dyn kbd53_platform::LayoutController>>) {
        #[cfg(target_os = "linux")]
        let (mut registry, controller) = Self::read_with_controller();
        #[cfg(target_os = "macos")]
        let (mut registry, controller) = {
            let _ = keep_controller;
            (Self::read(), None)
        };
        registry.finish_snapshot(socket);
        #[cfg(target_os = "linux")]
        let controller = keep_controller.then_some(controller).flatten();
        (registry, controller)
    }

    pub(crate) fn note_key(&self) -> Option<Note> {
        self.note.clone()
    }

    // A snapshot can outlive a language change. Keep the desktop data and
    // rebuild only the message, without repeating OS calls in the UI thread.
    pub fn note(&self) -> Option<String> {
        match self.note.as_ref()? {
            // A platform error is a snapshot and can include OS text. When
            // the language changes, show a fresh route to the diagnostics.
            Note::Unavailable(language, message) if *language == kbd53_i18n::current() => {
                Some(message.clone())
            }
            Note::Unavailable(..) => Some(text::layouts_read_failed().into()),
            Note::LayoutsChanged => Some(text::layouts_restart().into()),
            #[cfg(target_os = "linux")]
            Note::Ibus => Some(text::layouts_extension_limit().into()),
            #[cfg(target_os = "linux")]
            Note::Extension(reason, running) => {
                let button = text::extension_start_instructions();
                Some(format!("{} {button}", reason.instructions(*running)))
            }
            #[cfg(target_os = "macos")]
            Note::Setup => kbd53_macos::desktop::setup_hint(&self.layouts).map(str::to_owned),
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

#[derive(PartialEq, Eq)]
enum SampleOrigin {
    Suggested,
    Rule,
    Typed,
}

// Layouts belong to the editor snapshot. A draft can change every frame
// without affecting warnings on the saved rows.
#[derive(Default)]
pub(crate) struct RuleWarnings {
    language: Language,
    rows: Vec<Option<&'static str>>,
}

impl RuleWarnings {
    pub fn rows(&mut self, cfg: &Config, layouts: &[Layout]) -> &[Option<&'static str>] {
        let language = kbd53_i18n::current();
        if self.language != language || self.rows.len() != cfg.rules.entries.len() {
            self.rows = sources::preview::rule_warnings(cfg, layouts);
            self.language = language;
        }
        &self.rows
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
    sample_origin: SampleOrigin,
    pub source: LayoutId,
    preview: Option<(Language, String)>,
    pub advanced: bool,
    pub rule: Rule,
    pub(crate) rule_warnings: RuleWarnings,
    pub editing: Option<usize>,
    pub review: Option<(u64, String)>,
    pub discard: Option<Discard>,
}

impl Editor {
    pub fn open(page: Page, cfg: Config, running: bool) -> Self {
        let registry = if page == Page::Apps {
            Registry::default()
        } else {
            let socket = running.then(|| ipc::socket_path(&cfg));
            Registry::snapshot_with_controller(socket.as_deref(), false).0
        };
        Self::from_registry(page, cfg, registry)
    }

    pub(crate) fn from_registry(page: Page, cfg: Config, registry: Registry) -> Self {
        let layouts = &registry.layouts;
        let sources = sources::describe(layouts, registry.current, &cfg);
        let dictionaries = dictionary::build(
            &cfg.rules.dictionaries,
            layouts,
            &dictionary::default_dirs(),
        );
        let source = layouts
            .iter()
            .find(|l| Some(l.id) == registry.current)
            .or_else(|| layouts.first());
        let source = source.map_or(LayoutId(0), |l| l.id);
        let mut editor = Self {
            page,
            original_layouts: cfg.layouts.clone(),
            original_rules: cfg.rules.clone(),
            original_apps: cfg.apps.clone(),
            picked: None,
            cfg,
            registry,
            sources,
            dictionaries,
            sample: String::new(),
            sample_origin: SampleOrigin::Suggested,
            source,
            preview: None,
            advanced: false,
            rule: Rule::keep(String::new()),
            rule_warnings: RuleWarnings::default(),
            editing: None,
            review: None,
            discard: None,
        };
        editor.suggest_sample(true);
        editor
    }

    pub fn changed(&self) -> bool {
        self.cfg.layouts != self.original_layouts
            || self.cfg.rules != self.original_rules
            || self.cfg.apps != self.original_apps
    }

    pub fn dirty(&self) -> bool {
        self.changed() || self.has_rule_draft()
    }

    // Keep the intended destination until the user saves or discards edits.
    pub fn confirm_leave(&mut self, next: Discard) -> bool {
        if self.dirty() {
            self.discard = Some(next);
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

    pub fn set_active(&mut self, current: Option<LayoutId>) {
        if self.page != Page::Layouts {
            return;
        }
        // describe() preserves registry order. OS IDs can distinguish rows
        // even when two keyboards have the same display name.
        self.registry.current = current;
        for (source, layout) in self.sources.iter_mut().zip(&self.registry.layouts) {
            source.current = Some(layout.id) == current;
        }
    }

    pub fn sync_active_layout(&mut self, status: Option<&crate::control::Status>) {
        if self.page != Page::Layouts {
            return;
        }
        // Keep the fresh OS snapshot while the service reports stale layouts.
        let Some(status) = status.filter(|s| !s.layouts_changed) else {
            return;
        };
        let current = sources::target_layout(&self.registry.layouts, &status.code)
            .ok()
            .filter(|_| !status.code.is_empty())
            .map(|l| l.id);
        self.set_active(current);
    }

    pub fn apply_layouts(&mut self, snapshot: LayoutSnapshot) {
        if self.page != Page::Layouts {
            return;
        }
        fn identity(l: &Layout) -> (LayoutId, &str, &str, &str) {
            (l.id, &l.display_name, &l.code, &l.language)
        }
        let same = self.registry.layouts.iter().map(identity).eq(snapshot
            .registry
            .layouts
            .iter()
            .map(identity));
        let previous = self
            .registry
            .layouts
            .iter()
            .find(|l| l.id == self.source)
            .map(|l| l.display_name.clone());
        self.registry = snapshot.registry;
        self.sources = snapshot.sources;
        if let Some(dictionaries) = snapshot.dictionaries {
            self.dictionaries = dictionaries;
        }
        if same {
            return;
        }
        self.preview = None;
        self.rule_warnings.rows.clear();
        if let Some(layout) = previous.as_deref().and_then(|name| {
            self.registry
                .layouts
                .iter()
                .find(|l| l.display_name == name)
        }) {
            self.source = layout.id;
            return;
        }
        self.source = self
            .registry
            .layouts
            .iter()
            .find(|l| Some(l.id) == self.registry.current)
            .or_else(|| self.registry.layouts.first())
            .map_or(LayoutId(0), |l| l.id);
        self.suggest_sample(true);
    }

    pub fn invalidate(&mut self) {
        self.preview = None;
        self.discard = None;
        if self.page == Page::Layouts {
            self.suggest_sample(true);
        }
    }

    pub(crate) fn rule_entries_mut(&mut self) -> &mut Vec<Rule> {
        self.rule_warnings.rows.clear();
        self.invalidate();
        &mut self.cfg.rules.entries
    }

    fn suggest_sample(&mut self, try_other_sources: bool) {
        if self.sample_origin != SampleOrigin::Suggested || self.sources.is_empty() {
            return;
        }
        let (source, input) = sources::preview::suggested_example(
            &self.cfg,
            &self.registry.layouts,
            &self.dictionaries,
            self.source,
            try_other_sources,
        )
        .unwrap_or((self.source, ""));
        self.source = source;
        self.sample = input.to_owned();
    }

    pub(crate) fn sample_changed(&mut self, typed: bool) {
        self.preview = None;
        if typed {
            // Clearing the example is an edit too, even if a later input matches a default.
            self.sample_origin = SampleOrigin::Typed;
        } else {
            self.suggest_sample(false);
        }
    }

    pub(crate) fn preview_rule_pattern(&mut self) {
        if self.sample_origin != SampleOrigin::Typed {
            self.sample.clone_from(&self.rule.pattern);
            self.sample_origin = SampleOrigin::Rule;
        }
    }

    pub fn preview(&mut self) -> &str {
        let language = kbd53_i18n::current();
        if self
            .preview
            .as_ref()
            .is_none_or(|(lang, _)| *lang != language)
        {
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
            let text = sources::preview::describe(
                cfg,
                &self.registry.layouts,
                &self.dictionaries,
                self.source,
                &self.sample,
            );
            self.preview = Some((language, text));
        }
        self.preview.as_ref().map_or("", |(_, text)| text.as_str())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kbd53_core::LayoutMap;

    fn sample_layouts() -> [Layout; 3] {
        [
            (0, "us", "en", "qwertyuiopasdfghjklzxcvbnm"),
            (1, "ru", "ru", "йцукенгшщзфывапролдячсмить"),
            (2, "de", "de", "qwertzuiopasdfghjklyxcvbnm"),
        ]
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
    }

    pub(crate) fn test_editor(mut cfg: Config) -> Editor {
        // The native registry needs the AppKit main loop. Unit tests run
        // on worker threads and should never inspect the user's desktop.
        cfg.rules.dictionaries.clear();
        let [us, ru, _] = sample_layouts();
        let registry = Registry {
            layouts: vec![us, ru],
            ..Registry::default()
        };
        Editor::from_registry(Page::Rules, cfg, registry)
    }

    #[test]
    fn preview_examples_follow_the_keyboard_then_the_selected_pairs() {
        let mut cfg = Config::default();
        cfg.rules.dictionaries.clear();
        cfg.layouts.manual = vec!["us".into(), "ru".into()];
        let registry = Registry {
            layouts: sample_layouts().into(),
            current: Some(LayoutId(1)),
            ..Registry::default()
        };
        let mut editor = Editor::from_registry(Page::Layouts, cfg, registry);
        assert_eq!(editor.source, LayoutId(1));
        assert_eq!(editor.sample, "руддщ");
        assert!(editor.preview().contains("hello"));

        editor
            .dictionaries
            .insert(LayoutId(2), ["zeit".into()].into());
        editor
            .dictionaries
            .insert(LayoutId(0), ["keyboard".into()].into());
        editor.cfg.layouts.pairs = vec![["us".into(), "de".into()]];
        editor.cfg.layouts.manual = vec!["us".into(), "de".into()];
        editor.invalidate();
        assert_eq!(editor.source, LayoutId(0));
        assert_eq!(editor.sample, "yeit");
        assert!(editor.preview().contains("zeit"));

        editor.source = LayoutId(2);
        editor.sample_changed(false);
        assert_eq!(editor.sample, "kezboard");
        assert!(editor.preview().contains("keyboard"));
        editor.source = LayoutId(1);
        editor.sample_changed(false);
        assert_eq!(editor.source, LayoutId(1));
        assert!(editor.sample.is_empty());
    }

    #[test]
    fn preview_examples_never_overwrite_an_edit_clear_or_explicit_rule() {
        for value in ["", "custom", "ghbdtn"] {
            let mut editor = test_editor(Config::default());
            editor.sample = value.into();
            editor.sample_changed(true);
            editor.rule = Rule::keep("other".into());
            editor.preview_rule_pattern();
            editor.page = Page::Layouts;
            editor.source = LayoutId(1);
            editor.sample_changed(false);
            editor.invalidate();
            assert_eq!(editor.sample, value);
        }
        let mut editor = test_editor(Config::default());
        editor.rule = Rule::keep("ghbdtn".into());
        editor.preview_rule_pattern();
        editor.source = LayoutId(1);
        editor.sample_changed(false);
        assert_eq!(editor.sample, "ghbdtn");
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
        assert!(editor.preview().ends_with("Rule — keep as typed"));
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
        assert!(editor.preview().contains("привет · Russian"));
        assert!(!editor.preview().contains("Rule —"));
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

        assert!(editor.preview().ends_with("Rule — keep as typed"));
        let Save::Rules(old, candidate) = *editor.save() else {
            panic!("expected Rules save payload");
        };
        assert!(old.entries.is_empty());
        assert_eq!(candidate.entries, [Rule::keep("ghbdtn".into())]);
        assert!(editor.cfg.rules.entries.is_empty());
        assert_eq!(editor.rule.pattern, "ghbdtn");
    }

    #[test]
    fn language_refresh_keeps_a_pending_discard() {
        crate::control::isolated_language_test(
            "editor::tests::language_refresh_keeps_a_pending_discard",
            || {
                let mut cfg = Config::default();
                cfg.rules.entries.push(Rule::keep("old".into()));
                let mut editor = test_editor(cfg);
                editor.registry.note = Some(Note::LayoutsChanged);
                editor.editing = Some(0);
                editor.rule = Rule::keep("ghbdtn".into());
                editor.sample = "ghbdtn ".into();
                editor.advanced = true;
                assert!(!editor.confirm_leave(Discard::Close));

                Language::English.apply();
                let failed = Registry::unavailable("test", "Cannot access layouts".into());
                assert_eq!(failed.method, "test");
                assert_eq!(failed.note().as_deref(), Some("Cannot access layouts"));
                let original = editor.preview().to_owned();
                assert!(original.ends_with("Rule — keep as typed"));
                assert!(editor
                    .registry
                    .note()
                    .unwrap()
                    .contains("Restart the service"));
                Language::Russian.apply();
                assert!(failed.note().unwrap().contains("диагностику"));
                assert!(editor.preview().ends_with("Правило — оставить как есть"));
                assert!(editor
                    .registry
                    .note()
                    .unwrap()
                    .contains("Перезапустите службу"));
                Language::English.apply();
                assert_eq!(editor.preview(), original);
                assert_eq!(editor.sample, "ghbdtn ");
                assert_eq!(editor.rule, Rule::keep("ghbdtn".into()));
                assert_eq!(editor.cfg.rules.entries, [Rule::keep("old".into())]);
                assert_eq!(editor.editing, Some(0));
                assert_eq!(editor.discard, Some(Discard::Close));
                assert!(editor.advanced && editor.dirty());
            },
        );
    }

    #[test]
    fn active_layout_sync_follows_service_without_masking_stale_or_ambiguous_states() {
        let [us, ru, de] = sample_layouts();
        let mut cfg = Config::default();
        cfg.rules.dictionaries.clear();
        let registry = Registry {
            layouts: vec![us.clone(), ru.clone()],
            current: Some(us.id),
            ..Registry::default()
        };
        let mut editor = Editor::from_registry(Page::Layouts, cfg, registry);
        editor.sample = "custom".into();
        editor.sample_changed(true);
        editor.cfg.layouts.manual = vec!["us".into(), "ru".into()];
        assert!(!editor.confirm_leave(Discard::Close));

        let parse = |layout: &str, flags: &str| {
            crate::control::Status::parse(&format!(
                "OK paused=false layout={layout} app=None events=1 auto=true corrections=0 hotkey=F12 {flags}"
            ))
            .unwrap()
        };
        editor.sync_active_layout(Some(&parse(r#"Some("ru")"#, "")));
        assert_eq!(editor.registry.current, Some(ru.id));
        assert_eq!(
            editor
                .sources
                .iter()
                .map(|s| (s.id.as_str(), s.current))
                .collect::<Vec<_>>(),
            [("us", false), ("ru", true)]
        );
        // Draft, typed sample, preview choice and discard modal stay intact.
        assert_eq!(editor.sample, "custom");
        assert_eq!(editor.source, us.id);
        assert_eq!(editor.cfg.layouts.manual, ["us", "ru"]);
        assert_eq!(editor.discard, Some(Discard::Close));

        // Unknown / IME layout clears the active badge.
        editor.sync_active_layout(Some(&parse("None", "")));
        assert_eq!(editor.registry.current, None);
        assert!(editor.sources.iter().all(|s| !s.current));

        // Restore via a fresh OS snapshot with a third layout active while
        // the service reports layouts-changed and cannot identify it.
        let fresh = Registry::for_test(vec![de.clone(), ru.clone(), us.clone()], Some(de.id));
        let sources = sources::describe(&fresh.layouts, fresh.current, &editor.cfg);
        editor.apply_layouts(LayoutSnapshot {
            registry: fresh,
            sources,
            dictionaries: None,
        });
        editor.sync_active_layout(Some(&parse("None", "hint=layouts-changed")));
        assert_eq!(editor.registry.current, Some(de.id));
        assert!(editor.sources[0].current);
        assert_eq!(editor.source, us.id);
        assert_eq!(editor.sample, "custom");
        assert_eq!(editor.discard, Some(Discard::Close));

        // Ambiguous duplicate display names never highlight a guessed row.
        let mut duplicate = us.clone();
        duplicate.id = LayoutId(8);
        editor.registry.layouts = vec![us, duplicate];
        editor.sources =
            sources::describe(&editor.registry.layouts, Some(LayoutId(0)), &editor.cfg);
        editor.set_active(Some(LayoutId(8)));
        assert!(!editor.sources[0].current && editor.sources[1].current);
        editor.sync_active_layout(Some(&parse(r#"Some("us")"#, "")));
        assert_eq!(editor.registry.current, None);
        assert!(editor.sources.iter().all(|s| !s.current));
    }

    #[test]
    fn preview_tracks_a_renumbered_keyboard_then_uses_the_active_one_if_removed() {
        let [mut us, mut ru, mut de] = sample_layouts();
        let mut editor = test_editor(Config::default());
        editor.page = Page::Layouts;
        editor.source = us.id;
        editor.sample = "custom".into();
        editor.sample_changed(true);
        let refresh = |editor: &mut Editor, layouts, active| {
            let registry = Registry::for_test(layouts, Some(active));
            editor.apply_layouts(LayoutSnapshot {
                sources: sources::describe(&registry.layouts, registry.current, &editor.cfg),
                registry,
                dictionaries: Some(Default::default()),
            });
        };

        // The system assigns IDs by position. Keep the chosen US preview.
        std::mem::swap(&mut us.id, &mut ru.id);
        refresh(&mut editor, vec![ru.clone(), us.clone()], ru.id);
        assert_eq!(editor.source, us.id);
        assert_eq!(editor.sample, "custom");

        // The chosen keyboard disappears. The active keyboard is not the first.
        de.id = us.id;
        let active = de.id;
        refresh(&mut editor, vec![ru, de], active);
        assert_eq!(editor.source, active);
        assert_eq!(editor.sample, "custom");
    }

    #[test]
    fn close_requests_confirmation_only_when_dirty() {
        let mut editor = test_editor(Config::default());
        assert!(editor.confirm_leave(Discard::Close));
        assert_eq!(editor.discard, None);

        editor.rule = Rule::keep("ghbdtn".into());
        assert!(!editor.confirm_leave(Discard::Close));
        assert_eq!(editor.discard, Some(Discard::Close));
        assert_eq!(editor.rule.pattern, "ghbdtn");

        editor.invalidate();
        assert_eq!(editor.discard, None);
        assert_eq!(editor.rule.pattern, "ghbdtn");

        editor.rule = Rule::keep(String::new());
        assert!(editor.confirm_leave(Discard::Close));

        editor.cfg.rules.suggest_exceptions = !editor.cfg.rules.suggest_exceptions;
        assert!(!editor.confirm_leave(Discard::Close));
        assert_eq!(editor.discard, Some(Discard::Close));
    }
}
