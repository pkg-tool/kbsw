//! Resolve one policy for typing, reserved shortcuts, panel and manual edits.

use std::time::{Duration, Instant};

use kbd53_config::{AppMode, AppsConfig};

use super::{Focus, OrchState, PlatformError, RunStart};
use crate::ipc::IpcResponse;

impl OrchState {
    pub(super) fn app_id(&self) -> Option<&str> {
        self.focus
            .app
            .as_ref()
            .map(|app| app.0.as_str())
            .filter(|id| AppsConfig::usable_id(id))
    }

    fn app_mode(&self) -> AppMode {
        if let Some((_, token)) = self.editing {
            // IBus alone has no app ID. Bind protection to the input
            // context observed when the editor reported keyboard focus.
            if self.app_id().map_or_else(
                || !self.window.identifies_apps() && self.focus.token == token,
                AppsConfig::is_settings,
            ) {
                return AppMode::Off;
            }
        }
        self.cfg
            .apps
            .mode(self.focus.app.as_ref().map(|app| app.0.as_str()))
    }

    // The sample on the main page deliberately exercises live correction.
    // Rule patterns and previews on secondary pages must stay verbatim.
    // Expire the guard if the UI exits without sending the final update.
    pub(super) fn guard_editor(&mut self, enabled: bool) {
        if enabled {
            self.check_foreground();
        }
        let before = self.blocked();
        self.editing = enabled.then(|| (Instant::now() + Duration::from_secs(5), self.focus.token));
        if before != self.blocked() {
            self.invalidate_context();
            self.publish_controls();
        }
    }

    // The Settings test field knows when it is empty even on desktops
    // without IM offsets. An outdated message must never bless an existing
    // run or a different app. A real caret mismatch still vetoes the prefix.
    pub(super) fn observe_empty_sample(&mut self) {
        self.check_foreground();
        if self.app_id().is_some_and(AppsConfig::is_settings)
            && !self.blocked()
            && self.automatic()
            && !self.has_history()
            && !self.buffer.is_discarding()
        {
            self.run_start = RunStart::Cleared;
        }
    }

    pub(super) fn mode_name(&self) -> &'static str {
        match self.app_mode() {
            AppMode::Global => "global",
            AppMode::Manual => "manual",
            AppMode::Off => "off",
        }
    }

    pub(super) fn app_hint(&self) -> Option<&'static str> {
        if self.paused {
            return None;
        }
        if self.focus.restricted {
            return Some("restricted");
        }
        match (self.app_mode(), self.app_id().is_some()) {
            (AppMode::Off, true) => Some("app-off"),
            (AppMode::Off, false) => Some("unknown-off"),
            (AppMode::Manual, true) => Some("app-manual"),
            (AppMode::Manual, false) => Some("unknown-manual"),
            (AppMode::Global, _) => None,
        }
    }

    pub(super) fn blocked(&self) -> bool {
        self.paused
            || self.layouts_changed
            || !self.session_changes.is_empty()
            || self.focus.restricted
            || self.app_mode() == AppMode::Off
    }

    pub(super) fn automatic(&self) -> bool {
        self.cfg.general.auto
            && !self.paused
            && self.session_changes.is_empty()
            && !self.focus.restricted
            && self.app_mode() == AppMode::Global
    }

    pub(super) fn observe_focus(&mut self, focus: Focus) -> bool {
        if focus == self.focus {
            return false;
        }
        let previous = (self.blocked(), self.app_hint());
        // A click can give a field focus before button-up. Keep only the
        // physical press time, never an old selection or edit. The release
        // will bind a new gesture to the field that actually received it.
        let press = self.pointer_down;
        self.invalidate_context();
        self.focus = focus;
        if self.blocked() {
            self.hint = None;
        } else if !previous.0 {
            self.pointer_down = press;
        }
        if previous != (self.blocked(), self.app_hint()) {
            self.publish_controls();
        }
        true
    }

    // Desktop activation notifications must be handled even without text
    // history. A newly excluded window should receive its own F12.
    pub(super) fn check_foreground(&mut self) {
        let sample = self.window.focus();
        self.update_foreground(sample);
    }

    fn update_foreground(&mut self, sample: Result<Focus, PlatformError>) {
        let focus = match sample {
            Ok(focus) if focus.restricted && self.window.on_panel(None) => return,
            Ok(focus) => focus,
            Err(_) => Focus {
                restricted: true,
                ..Focus::default()
            },
        };
        self.observe_foreground(focus);
    }

    // Fall back to the idle check for field changes, lock/unlock, or
    // desktops without a complete stream of focus notifications.
    pub(super) fn check_idle_focus(&mut self) {
        if self.paused || !self.held.is_empty() || self.pending.is_some() {
            return;
        }
        if self.has_history()
            || self.selection_gesture.is_some()
            || self.focus.restricted
            || !self.cfg.apps.manual_only.is_empty()
            || !self.cfg.apps.blocklist.is_empty()
        {
            let sample = self.window.idle_focus();
            self.update_foreground(sample);
        }
    }

    /// The picker reads an ID only on request. Do not retain a list of
    /// visited applications or fall back to a window title.
    pub(super) fn active_app(&mut self) -> IpcResponse {
        if !self.window.identifies_apps() {
            return IpcResponse::Err(kbd53_i18n::text::ipc_app_ids().into());
        }
        self.check_foreground();
        if self.focus.restricted {
            return IpcResponse::Ok("id=".into());
        }
        IpcResponse::Ok(format!("id={}", self.app_id().unwrap_or_default()))
    }
}
