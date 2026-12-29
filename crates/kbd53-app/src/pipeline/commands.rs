//! Commands on the service thread. Only successful writes may change live preferences.

use std::time::Instant;

use kbd53_config::Hotkey;
use kbd53_core::LayoutId;
use kbd53_i18n::text;
use kbd53_platform::PlatformError;
use tracing::info;

use crate::ipc::{IpcKind, IpcRequest, IpcResponse, Setting};

use super::{build_buffer, build_detector, edit, OrchState, RunError};

impl OrchState {
    pub(super) fn handle_ipc(&mut self, req: IpcRequest) {
        // The socket and the session notification may be ready together.
        if self.session_changes.try_recv().is_ok() {
            self.reset_session();
        }
        if self.stale_session(req.received)
            && matches!(
                req.kind,
                IpcKind::Word
                    | IpcKind::Undo
                    | IpcKind::Case
                    | IpcKind::Convert
                    | IpcKind::Switch(_)
                    | IpcKind::SampleEmpty
                    | IpcKind::Offer(..)
            )
        {
            req.respond(IpcResponse::Err(text::input_context_changed().into()));
            return;
        }
        self.expire(Instant::now());
        // A restored keyboard list can be used again if it exactly matches
        // this session. Never enumerate sources on every character.
        if self.layouts_changed && !matches!(req.kind, IpcKind::Layouts | IpcKind::Quit) {
            let _ = self.check_layouts();
        }
        let reply = match req.kind {
            IpcKind::Status => IpcResponse::Ok(self.status()),
            IpcKind::ActiveApp => self.active_app(),
            IpcKind::Version => IpcResponse::Ok(self.version.to_owned()),
            IpcKind::Quit => IpcResponse::Ok("bye".into()),
            IpcKind::Editing(enabled) => {
                self.guard_editor(enabled);
                IpcResponse::Ok("updated".into())
            }
            IpcKind::SampleEmpty => {
                self.observe_empty_sample();
                IpcResponse::Ok("updated".into())
            }
            IpcKind::Set(setting) => {
                let result = self.set_preference(setting);
                if result.is_ok() {
                    self.publish_controls();
                }
                result.into()
            }
            IpcKind::Pause | IpcKind::Resume => {
                self.discard_session_input();
                self.paused = matches!(req.kind, IpcKind::Pause);
                if !self.paused {
                    self.check_foreground();
                }
                self.publish_controls();
                IpcResponse::Ok(if self.paused { "paused" } else { "resumed" }.into())
            }
            IpcKind::Reload => match self.reload() {
                Ok(()) => IpcResponse::Ok("reloaded".into()),
                Err(error) => IpcResponse::Err(text::ipc_reload(error)),
            },
            IpcKind::Offer(action, id) => self.offer_action(action, id).into(),
            IpcKind::Layouts => match self.check_layouts() {
                Ok(()) => IpcResponse::Ok(
                    self.layouts
                        .iter()
                        .map(|l| format!("{}={}", l.id.0, l.display_name))
                        .collect::<Vec<_>>()
                        .join(","),
                ),
                Err(e) => {
                    self.invalidate_context();
                    IpcResponse::Err(e.to_string())
                }
            },
            IpcKind::Switch(id) => {
                self.keep_last_word();
                match self.refresh_context().and_then(|_| edit::switch(self, id)) {
                    Ok(()) => {
                        self.remember_source();
                        IpcResponse::Ok("switched".into())
                    }
                    Err(e) => {
                        self.invalidate_context();
                        IpcResponse::Err(e.to_string())
                    }
                }
            }
            IpcKind::Word => self.run_edit(|state| edit::apply_word(state, 1)),
            IpcKind::Case => self.run_edit(edit::change_case),
            IpcKind::Convert => self.run_edit(edit::apply_convert),
            IpcKind::Undo => self.run_edit(edit::undo),
        };
        req.respond(reply);
    }

    fn run_edit(
        &mut self,
        edit: impl FnOnce(&mut Self) -> Result<String, PlatformError>,
    ) -> IpcResponse {
        match edit(self) {
            Ok(message) => {
                self.remember_source();
                IpcResponse::Ok(message)
            }
            Err(error) => {
                let message = error.to_string();
                self.cancel_edit(error);
                IpcResponse::Err(message)
            }
        }
    }

    fn set_preference(&mut self, setting: Setting) -> Result<String, String> {
        let path = self.config_path.as_deref();
        match setting {
            Setting::Hotkey(key) | Setting::CaseKey(key) => {
                // Check the running pair as well as the pair in the file.
                // The user may have edited the file since the last reload.
                let mut general = self.cfg.general.clone();
                let name = if matches!(setting, Setting::CaseKey(_)) {
                    general.case_hotkey = key;
                    general.validate_keys()?;
                    kbd53_config::set_case_hotkey(path, key)?;
                    "case_key"
                } else {
                    general.hotkey = key;
                    general.validate_keys()?;
                    kbd53_config::set_hotkey(path, key)?;
                    "hotkey"
                };
                self.clear_history();
                self.cfg.general = general;
                self.hint = None;
                Ok(format!("{name}={}", key.name()))
            }
            Setting::Auto(enabled) => {
                kbd53_config::set_auto(path, enabled)?;
                self.pending = None;
                self.overlap = None;
                if self.cfg.general.auto != enabled {
                    self.short_floor = self.sentence_units.len();
                    self.cfg.general.auto = enabled;
                }
                Ok(format!("auto={enabled}"))
            }
            Setting::ShortWords(enabled) => {
                kbd53_config::set_short_words(path, enabled)?;
                if self.cfg.general.short_words != enabled {
                    self.keep_last_word();
                    self.cfg.general.short_words = enabled;
                }
                Ok(format!("short_words={enabled}"))
            }
            Setting::Cycle(enabled) => {
                kbd53_config::set_cycle_word(path, enabled)?;
                if self.cfg.general.cycle_word != enabled {
                    self.clear_history();
                    self.cfg.general.cycle_word = enabled;
                }
                Ok(format!("cycle_word={enabled}"))
            }
            Setting::Language(language) => {
                // A language change keeps the word, undo and dictionaries.
                kbd53_config::set_language(path, language)?;
                self.cfg.general.language = language;
                language.apply();
                Ok(format!("language={}", language.code()))
            }
        }
    }

    pub(super) fn reload(&mut self) -> Result<(), RunError> {
        let cfg = kbd53_config::load(self.config_path.as_deref())?;
        if cfg.ipc.socket != self.cfg.ipc.socket {
            return Err(
                kbd53_config::ConfigError::Validation(text::ipc_socket_restart().into()).into(),
            );
        }
        let detector = build_detector(&cfg, &self.layouts, &self.dictionary_dirs);
        self.hint = None;
        let pause_changed = self.cfg.general.paused != cfg.general.paused;
        let app_policy_changed = self.cfg.apps != cfg.apps || pause_changed;
        if app_policy_changed {
            self.memory.clear();
        }
        if app_policy_changed || self.cfg.rules != cfg.rules {
            self.suggestions.clear();
        }
        self.invalidate_context();
        self.buffer = build_buffer(&cfg, &self.layouts, self.current_layout);
        self.detector = detector;
        self.examples.clear();
        if pause_changed {
            self.paused = cfg.general.paused;
        }
        if self.cfg.general.language != cfg.general.language {
            cfg.general.language.apply();
        }
        self.cfg = cfg;
        self.check_foreground();
        self.check_memory_support();
        self.publish_controls();
        self.input_since = Instant::now();
        info!("configuration and dictionaries reloaded");
        Ok(())
    }

    pub(super) fn input_example(
        &mut self,
        active: Option<LayoutId>,
        word_available: bool,
    ) -> &'static str {
        let Some(from) = self.layouts.iter().find(|l| Some(l.id) == active) else {
            return "none";
        };
        let automatic = self.automatic();
        if self.blocked()
            || (!automatic && (!word_available || self.cfg.general.hotkey == Hotkey::Off))
        {
            return "none";
        }
        let key = (
            from.id,
            automatic,
            !automatic && self.cfg.general.cycle_word,
        );
        self.examples.entry(key).or_insert_with(|| {
            crate::sources::preview::example_id(
                &self.cfg,
                &self.layouts,
                from,
                &self.detector,
                automatic,
            )
        })
    }

    fn status(&mut self) -> String {
        let active = self.layout_ctl.current().ok();
        if active.is_none() && !self.layouts_changed {
            let _ = self.check_layouts();
        }
        let missing = self.unavailable_shortcuts();
        let word_available = missing.word.is_none();
        let example = self.input_example(active, word_available);
        let app = self.focus.app.as_ref().map(|app| &app.0);
        let layout = self
            .layouts
            .iter()
            .find(|l| Some(l.id) == active)
            .map(|l| &l.display_name);
        let case_available = missing.case.is_none();
        let hint = self.status_hint(missing);
        let mode = self.mode_name();
        let shortcuts = !self.blocked();
        let app_ids = self.window.identifies_apps();
        let memory = self.memory.status(self.cfg.apps.remember_layout);
        let offer = self
            .suggestions
            .pending(Instant::now())
            .map_or(0, |(id, _)| id);
        let stats = &self.statistics;
        let (can_word, can_undo) = self.manual_actions();
        let scheduled = self
            .pending
            .as_ref()
            .is_some_and(|edit| edit.ready.is_some());
        let case = self.cfg.general.case_hotkey.name();
        let language = self.cfg.general.language.code();
        // The Mac service and Settings share a process. Report the
        // service's preference even if a UI update is still queued.
        let lang = self.cfg.general.language.resolve().code();
        let system_lang = kbd53_i18n::system_language().code();
        let short_words = self.cfg.general.short_words;
        // The layout and app use Rust's Option debug spelling in the legacy
        // protocol. Keep field order stable for desktop menus and older clients.
        format!(
            "paused={paused} layout={layout:?} app={app:?} events={events} words={words} \
             switches={switches} blocked={blocked} auto={auto} corrections={corrections} \
             hotkey={hotkey} can_word={can_word} can_undo={can_undo} panel={panel} \
             cycle_word={cycle_word} hint={hint} offer={offer} case_key={case} mode={mode} \
             shortcuts={shortcuts} app_ids={app_ids} memory={memory} language={language} \
             lang={lang} word_available={word_available} case_available={case_available} \
             scheduled={scheduled} system_lang={system_lang} example={example} short_words={short_words}",
            paused = self.paused,
            events = stats.events_seen,
            words = stats.words_seen,
            switches = stats.switches_done,
            blocked = self.blocked(),
            auto = self.cfg.general.auto,
            corrections = stats.corrections,
            hotkey = self.cfg.general.hotkey.name(),
            panel = self.window.has_panel(),
            cycle_word = self.cfg.general.cycle_word,
        )
    }
}
