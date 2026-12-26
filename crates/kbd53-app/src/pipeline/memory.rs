//! Session-local app preferences. Restoration is possible only on a fresh
//! activation, with a second check in the compositor. It never submits text.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use kbd53_config::AppsConfig;
use kbd53_platform::layout::LayoutMemory;

use super::{sync_layout_context, Focus, OrchState};

const MAX_APPS: usize = 64;
const DEADLINE: Duration = Duration::from_millis(100);
// Clients can publish their input field a frame after the window becomes
// active. Only layout restoration waits. Shortcut policy changes immediately.
const FIELD_DELAY: Duration = Duration::from_millis(32);

struct Return {
    app: String,
    observed: Instant,
    serial: u64,
}

#[derive(Default)]
pub(super) struct AppLayouts {
    watching: bool,
    support: LayoutMemory,
    // Use full stable source IDs. Numeric slots belong to a single map.
    recent: VecDeque<(String, String)>,
    arrival: Option<Return>,
    restore: Option<Return>,
}

impl AppLayouts {
    pub(super) fn new(watching: bool) -> Self {
        Self {
            watching,
            ..Self::default()
        }
    }

    pub(super) fn status(&self, enabled: bool) -> &'static str {
        match self.support {
            LayoutMemory::Available if enabled => "on",
            LayoutMemory::Available => "off",
            LayoutMemory::SystemManaged => "system",
            LayoutMemory::Unavailable => "unavailable",
        }
    }

    pub(super) fn clear(&mut self) {
        self.recent.clear();
        self.arrival = None;
        self.restore = None;
    }

    pub(super) fn ready(&self) -> Option<Instant> {
        self.restore.as_ref().map(|r| r.observed + FIELD_DELAY)
    }

    fn remember(&mut self, app: &str, source: &str) {
        if self
            .recent
            .back()
            .is_some_and(|(id, name)| id == app && name == source)
        {
            return;
        }
        self.recent.retain(|(id, _)| id != app);
        if self.recent.len() >= MAX_APPS {
            self.recent.pop_front();
        }
        self.recent.push_back((app.to_owned(), source.to_owned()));
    }
}

impl OrchState {
    pub(super) fn check_memory_support(&mut self) {
        let memory = &mut self.memory;
        memory.support = if memory.watching && self.window.identifies_apps() {
            self.layout_ctl.layout_memory()
        } else {
            LayoutMemory::Unavailable
        };
        if !self.cfg.apps.remember_layout || memory.support != LayoutMemory::Available {
            memory.clear();
        }
    }

    fn memory_active(&self) -> bool {
        self.cfg.apps.remember_layout
            && self.memory.support == LayoutMemory::Available
            && !self.blocked()
    }

    /// Call only after observing input or after a whole operation has
    /// succeeded. A temporary layout inside a replacement is never learned.
    pub(super) fn remember_source(&mut self) {
        if !self.memory_active() || !self.layout_known || self.last_toggle.is_some() {
            return;
        }
        let Some(app) = &self.focus.app else { return };
        if !AppsConfig::usable_id(&app.0) || AppsConfig::is_settings(&app.0) {
            return;
        }
        if let Some(layout) = self.layouts.iter().find(|l| l.id == self.current_layout) {
            self.memory.remember(&app.0, &layout.display_name);
        }
    }

    // The idle check can win a race against a focus signal. Record the
    // transition once, but only a real notification may request a switch.
    pub(super) fn observe_foreground(&mut self, focus: Focus) {
        if self.focus.app != focus.app || focus.restricted {
            self.memory.restore = None;
            self.memory.arrival = focus
                .app
                .as_ref()
                .filter(|_| {
                    self.memory_active()
                        && self.app_id().is_some()
                        && self.pending.is_none()
                        && self.last_toggle.is_none()
                        && self.held.is_empty()
                        && !focus.restricted
                })
                .filter(|app| self.memory.recent.iter().any(|(id, _)| id == &app.0))
                .map(|app| Return {
                    app: app.0.clone(),
                    observed: Instant::now(),
                    serial: self.processed,
                });
        }
        self.observe_focus(focus);
    }

    pub(super) fn on_activation(&mut self, when: Instant, serial: u64) {
        // Foreground policy takes precedence over remembering a layout,
        // including on failure or when GNOME takes ownership mid-session.
        self.check_foreground();
        let support = self.memory.support;
        self.check_memory_support();
        if self.memory.support != support {
            self.publish_controls();
        }
        let Some(mut arrival) = self.memory.arrival.take() else {
            return;
        };
        arrival.observed = arrival.observed.min(when);
        if self.memory_active() && arrival.serial == serial {
            self.memory.restore = Some(arrival);
        }
    }

    pub(super) fn restore_app_layout(&mut self) {
        let Some(Return {
            app,
            observed: when,
            serial,
        }) = self.memory.restore.take()
        else {
            return;
        };
        if self.processed != serial
            || self.pending.is_some()
            || !self.held.is_empty()
            || self.last_toggle.is_some()
        {
            return;
        }
        self.check_foreground();
        if !self.memory_active() || self.app_id() != Some(&app) {
            return;
        }
        let Some((_, name)) = self.memory.recent.iter().find(|(id, _)| *id == app) else {
            return;
        };
        let mut matches = self.layouts.iter().filter(|l| l.display_name == *name);
        let Some(target) = matches.next() else { return };
        if matches.next().is_some() || self.layout_ctl.check_layouts().is_err() {
            return;
        }
        let (target, name) = (target.id, name.clone());
        let Ok((focus, Some(expected))) = self.window.context() else {
            return;
        };
        if self.focus != focus
            || name == expected
            || !self.layouts.iter().any(|l| l.display_name == expected)
            || when.elapsed() >= DEADLINE
            || self.latest.load(Ordering::Acquire) != serial
        {
            return;
        }
        // The backend verifies the token, source and physical input again
        // inside its activation handler. No retries, sleeps or fallback keys.
        let accepted = matches!(
            self.layout_ctl
                .restore_layout(focus.token, &expected, &name),
            Ok(true)
        );
        tracing::debug!(
            accepted,
            elapsed_ms = when.elapsed().as_millis(),
            "application layout request"
        );
        if accepted && matches!(self.layout_ctl.current(), Ok(current) if current == target) {
            sync_layout_context(self, target);
            self.layout_known = true;
            self.statistics.switches_done += 1;
        }
    }
}
