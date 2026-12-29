//! One owner of the input history, current focus, and pending edit.

mod apps;
mod commands;
mod edit;
mod memory;
mod runtime;
mod suggestions;
#[cfg(all(test, target_os = "linux"))]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use kbd53_config::{Config, Hotkey};
use kbd53_core::buffer::KeystrokeBuffer;
use kbd53_core::detector::{Decision, Detector};
use kbd53_core::layout::{Layout, LayoutId};
use kbd53_core::{EventKind, KeyEvent, ModState, RawKeyEvent, ReplacementUnit, Word};
use kbd53_i18n::text;
use kbd53_platform::window::{Focus, SelectionGesture, Shortcuts};
use kbd53_platform::{
    ActiveAppObserver, InputInjector, InputSource, LayoutController, PlatformError,
};
use thiserror::Error;
use tracing::{debug, warn};

use crate::correction::{auto_layouts, build_buffer, is_literal, manual_layouts};
use crate::dictionary;

use edit::{apply_switch, undo, LastWord, Undo};

const SENTENCE_IDLE: Duration = Duration::from_secs(15);
const TOGGLE_GRACE: Duration = Duration::from_millis(250);
// A pair of physical toggles may end in the initial group. Give the
// compositor two frames to process them before accepting the same group.
const TOGGLE_SETTLE: Duration = Duration::from_millis(34);
// Several complete shortcuts can arrive before a desktop finishes switching
// layouts. Wait for a brief gap before editing a word in cycle mode.
const CYCLE_QUIET: Duration = Duration::from_millis(40);
const PAUSE: u32 = 119;
const F12: u32 = 88;
const CAPS_LOCK: u32 = 58;
const RIGHT_OPTION: u32 = 100;
const KEY_A: u32 = 30;
const BACKSPACE: u32 = 14;
const MAX_SENTENCE: usize = 256;
const EDIT_DEADLINE: Duration = Duration::from_millis(750);

#[derive(Debug, Error)]
pub enum RunError {
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error(transparent)]
    Config(#[from] kbd53_config::ConfigError),
    #[error(transparent)]
    Ipc(#[from] crate::ipc::IpcError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub struct Dependencies {
    /// Ordered search paths for external dictionaries. Built-ins are always
    /// available, including in an isolated session with no external files.
    pub dictionary_dirs: Vec<PathBuf>,
    pub input: Box<dyn InputSource>,
    pub injector: Box<dyn InputInjector>,
    pub layout: Box<dyn LayoutController>,
    pub window: Box<dyn ActiveAppObserver>,
    pub config_path: Option<PathBuf>,
    pub socket_path: PathBuf,
    pub version: &'static str,
    pub layout_toggle_keys: Vec<u32>,
}

pub use runtime::{run, run_daemon};

#[derive(Default)]
struct Statistics {
    events_seen: u64,
    words_seen: u64,
    switches_done: u64,
    corrections: u64,
}

enum Action {
    Auto(edit::AutoEdit, Duration),
    Word(usize),
    Case,
    Undo { queued_words: usize },
}

struct ModifierTap {
    code: u32,
    when: Instant,
    released: bool,
    second: bool,
}

struct Pending {
    action: Action,
    when: Instant,
    ready: Option<Instant>,
    // A repeat may arrive after a switch but before the first Backspace.
    // Keep the keyboard used to interpret the original selection and undo.
    original_keyboard: Option<LayoutId>,
}

impl Pending {
    fn new(action: Action, when: Instant) -> Self {
        Self {
            action,
            when,
            ready: None,
            original_keyboard: None,
        }
    }

    fn expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.when) > EDIT_DEADLINE
    }

    fn schedule_after_release(
        &mut self,
        release: Instant,
        previous: Option<Instant>,
        deferred: bool,
    ) {
        let Action::Auto(_, cadence) = self.action else {
            return;
        };
        // A short Space after a long letter can look like a pause. Check
        // the real gap before Space as well as the estimated one after it.
        let before = previous.map_or(cadence, |up| self.when.saturating_duration_since(up));
        let after = cadence.saturating_sub(release.saturating_duration_since(self.when));
        self.ready = Some(release + auto_delay(before.min(after), release.elapsed(), deferred));
    }
}

// Switching through a compositor shortcut costs another 30–65 ms on IBus.
// An asynchronous input method can also need a pause after deletion.
// Even after slow typing the next key can follow Space almost immediately.
// Leave room for that key. For sustained typing wait for a break instead
// of starting a switch near the expected next press.
fn auto_delay(gap: Duration, elapsed: Duration, deferred: bool) -> Duration {
    let (burst, quiet) = if deferred { (180, 100) } else { (130, 80) };
    let pause = Duration::from_millis(burst);
    // Queueing and desktop calls eat into the predicted gap. Deadlines
    // still start at key-up. Avoid committing right on the next press.
    if gap.saturating_sub(elapsed) < pause {
        pause.max(gap + Duration::from_millis(30))
    } else {
        Duration::from_millis(quiet)
    }
}

/// A reset loses knowledge of the text before the caret. An inserted
/// space is a word boundary, but does not make the field empty.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RunStart {
    Unknown,
    Cleared,
    AfterSpace,
}

struct OrchState {
    cfg: Config,
    dictionary_dirs: Vec<PathBuf>,
    memory: memory::AppLayouts,
    layouts: Vec<Layout>,
    current_layout: LayoutId,
    focus: Focus,
    window: Box<dyn ActiveAppObserver>,
    paused: bool,
    statistics: Statistics,
    buffer: KeystrokeBuffer,
    detector: Detector,
    // STATUS only. Cache one sample per layout and mode until policy or dictionaries change.
    examples: HashMap<(LayoutId, bool, bool), &'static str>,
    injector: Box<dyn InputInjector>,
    layout_ctl: Box<dyn LayoutController>,
    config_path: Option<PathBuf>,
    version: &'static str,
    last_toggle: Option<Instant>,
    toggle_count: usize,
    // A system shortcut, click or focus change can change the layout
    // outside this process. A prediction needs a known starting group.
    layout_known: bool,
    layouts_changed: bool,
    layout_toggle_keys: Vec<u32>,
    last_word: Option<LastWord>,
    // Linux PRIMARY can outlive a highlight. Retain the gesture time, never
    // the selected text, until a manual shortcut asks for the current range.
    pointer_down: Option<Instant>,
    selection_gesture: Option<SelectionGesture>,
    hint: Option<(Instant, &'static str)>,
    editing: Option<(Instant, u64)>,
    suggestions: suggestions::Suggestions,
    // An ordinary Caps Lock tap temporarily makes the old case unreliable.
    // A second tap with no intervening input restores it.
    caps_interrupted: bool,
    sentence_units: Vec<ReplacementUnit>,
    run_start: RunStart,
    // Earlier strokes can still be corrected manually after a typing pause.
    short_floor: usize,
    sentence_last_event: Option<Instant>,
    last_release: Option<Instant>,
    // A physical key can arrive while a desktop call is in progress. Never
    // erase at the old caret once the reader has seen another press or click.
    latest: Arc<AtomicU64>,
    focus_events: Arc<AtomicU64>,
    session_changes: Receiver<()>,
    last_session_change: Option<Instant>,
    processed: u64,
    held: HashSet<u32>,
    input_since: Instant,
    wait_release: bool,
    modifier_tap: Option<ModifierTap>,
    pending: Option<Pending>,
    // The correction interrupted by the next key and where it ended in sentence_units.
    overlap: Option<(usize, edit::AutoEdit)>,
    undo: Option<Undo>,
}

impl OrchState {
    fn manual_layouts(&self) -> impl Iterator<Item = &Layout> + Clone {
        manual_layouts(&self.cfg, &self.layouts)
    }

    fn manual_enabled(&self, source: LayoutId) -> bool {
        let mut layouts = self.manual_layouts();
        layouts.clone().any(|l| l.id == source) && layouts.nth(1).is_some()
    }

    fn hint(&mut self, kind: &'static str, message: &'static str) -> String {
        self.hint = Some((Instant::now(), kind));
        self.publish_controls();
        message.to_owned()
    }

    fn clear_hint(&mut self) {
        if self.hint.take().is_some() {
            self.publish_controls();
        }
    }

    fn shortcut(key: Hotkey) -> Option<u32> {
        match key {
            Hotkey::Pause => Some(PAUSE),
            Hotkey::F12 => Some(F12),
            Hotkey::DoubleShift | Hotkey::DoubleRightOption | Hotkey::Off => None,
        }
    }

    fn shortcut_keys(&self) -> Shortcuts {
        if self.blocked() {
            Shortcuts::default()
        } else {
            Shortcuts {
                word: Self::shortcut(self.cfg.general.hotkey),
                case: Self::shortcut(self.cfg.general.case_hotkey),
            }
        }
    }

    fn publish_controls(&mut self) {
        self.window.controls_changed(self.shortcut_keys());
    }

    fn unavailable_shortcuts(&self) -> Shortcuts {
        let wanted = self.shortcut_keys();
        if wanted == Shortcuts::default() {
            return wanted;
        }
        let active = self.window.active_shortcuts(wanted);
        Shortcuts {
            word: wanted.word.filter(|&code| active.word != Some(code)),
            case: wanted.case.filter(|&code| active.case != Some(code)),
        }
    }

    fn status_hint(&self, missing: Shortcuts) -> &'static str {
        if self.layouts_changed {
            return "layouts-changed";
        }
        // Explain the user's latest action first. The binding warning
        // remains visible next to its key and returns when the hint expires.
        if let Some((_, hint)) = self.hint {
            hint
        } else if missing.word.is_some() {
            "word-unavailable"
        } else if missing.case.is_some() {
            "case-unavailable"
        } else {
            self.app_hint().unwrap_or("none")
        }
    }

    fn set_layouts_changed(&mut self, changed: bool) {
        if self.layouts_changed != changed {
            self.layouts_changed = changed;
            self.invalidate_context();
            self.memory.clear();
            self.publish_controls();
        }
    }

    fn check_layouts(&mut self) -> Result<(), PlatformError> {
        let result = self.layout_ctl.check_layouts();
        match result {
            Ok(()) => self.set_layouts_changed(false),
            Err(PlatformError::LayoutsChanged(_)) => self.set_layouts_changed(true),
            // A temporary desktop error alone cannot confirm a new keyboard.
            Err(_) => {}
        }
        result
    }

    fn cancel_edit(&mut self, error: PlatformError) {
        warn!(%error, "skipping correction");
        let queued = self.latest.load(Ordering::Acquire) != self.processed;
        if matches!(error, PlatformError::BeforeWrite(_))
            && !queued
            && self.session_changes.is_empty()
        {
            return;
        }
        if matches!(error, PlatformError::LayoutsChanged(_)) {
            self.set_layouts_changed(true);
        }
        let fragment = self.buffer.is_discarding() || queued;
        self.clear_history();
        if fragment {
            self.buffer.discard_until_space();
        }
    }

    fn clear_history(&mut self) {
        self.clear_sentence();
        self.last_word = None;
        self.pointer_down = None;
        self.selection_gesture = None;
        self.caps_interrupted = false;
        self.modifier_tap = None;
        self.pending = None;
        self.undo = None;
    }

    fn invalidate_context(&mut self) {
        self.clear_history();
        self.last_toggle = None;
        self.layout_known = false;
    }

    // Keyboard events and IPC use separate queues. Neither may carry
    // earlier typing across a pause, even if resume is dispatched first.
    fn discard_session_input(&mut self) {
        self.last_session_change = Some(Instant::now());
        self.invalidate_context();
        self.held.clear();
        self.hint = None;
        self.suggestions.clear();
        self.memory.clear();
    }

    fn reset_session(&mut self) {
        self.discard_session_input();
        // A panel click may preserve ordinary focus, never a login boundary.
        self.focus = self.window.focus().unwrap_or_else(|_| Focus {
            restricted: true,
            ..Focus::default()
        });
        self.publish_controls();
    }

    fn stale_session(&self, timestamp: Instant) -> bool {
        !self.session_changes.is_empty()
            || self
                .last_session_change
                .is_some_and(|since| timestamp < since)
    }

    fn clear_sentence(&mut self) {
        self.buffer.reset();
        self.sentence_units.clear();
        self.run_start = RunStart::Unknown;
        self.short_floor = 0;
        self.sentence_last_event = None;
        self.last_release = None;
        self.overlap = None;
    }

    fn has_history(&self) -> bool {
        !self.sentence_units.is_empty() || self.last_word.is_some() || self.undo.is_some()
    }

    fn manual_actions(&self) -> (bool, bool) {
        let ready = !self.blocked() && !self.caps_interrupted && !self.held.contains(&CAPS_LOCK);
        let word = self.last_word.as_ref().map_or_else(
            || {
                self.manual_enabled(self.current_layout)
                    && self
                        .sentence_units
                        .iter()
                        .any(|unit| unit.original.is_alphanumeric())
            },
            |word| word.eligible(self),
        );
        (ready && word, ready && self.undo.is_some())
    }

    // A layout change or an idle timer ends the automatic typing session,
    // but neither moves the caret. Never split a manual gesture at the timer.
    fn keep_last_word(&mut self) {
        let interrupted = self.sentence_units.is_empty() && self.buffer.is_discarding();
        if !self.sentence_units.is_empty() {
            self.last_word = LastWord::capture(self);
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| matches!(p.action, Action::Auto(..)))
        {
            self.pending = None;
        }
        self.clear_sentence();
        if interrupted {
            self.buffer.discard_until_space();
        }
    }

    fn expire(&mut self, now: Instant) {
        if self.editing.is_some_and(|(until, _)| now >= until) {
            self.guard_editor(false);
        }
        let offer_expired = self.suggestions.expire(now);
        if self.hint.is_some_and(|(since, _)| {
            now.saturating_duration_since(since) >= Duration::from_secs(8)
        }) {
            self.hint = None;
            self.publish_controls();
        } else if offer_expired {
            self.publish_controls();
        }
        if self
            .sentence_last_event
            .is_some_and(|t| now.saturating_duration_since(t) > SENTENCE_IDLE)
        {
            self.keep_last_word();
        }
        if self
            .undo
            .as_ref()
            .is_some_and(|edit| edit.phrase_expired(now))
        {
            self.undo = None;
        }
        if self.pending.as_ref().is_some_and(|p| p.expired(now)) {
            self.pending = None;
        }
    }

    fn confirm_toggle_burst(&self, age: Duration) -> bool {
        self.toggle_count > 1
            && age < TOGGLE_GRACE
            && self.layout_known
            && self.layouts.len() == 2
            && !self.layout_ctl.confirmation_window().is_zero()
    }

    fn refresh_context(&mut self) -> Result<bool, PlatformError> {
        if let Some(when) = self.last_toggle {
            // Read only after short bursts have settled. The input reader
            // continues counting new presses and can still veto a rewrite.
            if let Some(delay) = TOGGLE_SETTLE.checked_sub(when.elapsed()) {
                std::thread::sleep(delay);
            }
            // Two or more toggles can revisit a group. Check the predicted
            // final group before an intermediate reply can authorize an edit.
            if self.confirm_toggle_burst(when.elapsed()) {
                edit::confirm_layout(self, self.current_layout)?;
            }
        }
        let start = Instant::now();
        loop {
            let (focus, source) = self.window.context()?;
            let moved = self.observe_focus(focus);
            if self.blocked() {
                return Ok(moved);
            }
            let observed = match source {
                Some(code) => crate::sources::target_layout(&self.layouts, &code)
                    .map(|l| l.id)
                    .map_err(|_| PlatformError::Unavailable(text::input_source_missing().into()))?,
                None => self.layout_ctl.current()?,
            };
            if self.observe_layout(observed, Instant::now()) {
                return Ok(moved);
            }
            let budget = Duration::from_millis(self.cfg.detection.switch_settle_ms);
            if start.elapsed() >= budget || self.latest.load(Ordering::Acquire) != self.processed {
                return Err(PlatformError::Unavailable(
                    text::input_source_pending().into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    /// Reconcile desktop and physical input in order. A hardware toggle
    /// can reach evdev just before the compositor commits its new group.
    fn observe_layout(&mut self, observed: LayoutId, now: Instant) -> bool {
        if let Some(when) = self.last_toggle {
            if self.layout_known && now.saturating_duration_since(when) < TOGGLE_GRACE {
                if self.layouts.len() > 2 {
                    // A burst of hardware toggles can leave an intermediate
                    // group visible briefly. Use the order only to detect
                    // stale replies. The desktop supplies the actual target.
                    let start = self
                        .layouts
                        .iter()
                        .position(|l| l.id == self.current_layout);
                    if start.is_some_and(|start| {
                        self.layouts
                            .iter()
                            .cycle()
                            .skip(start)
                            .take(self.toggle_count % self.layouts.len())
                            .any(|l| l.id == observed)
                    }) {
                        return false;
                    }
                } else if self.current_layout != observed {
                    return true;
                }
            }
            self.last_toggle = None;
        }
        self.layout_known = true;
        if observed != self.current_layout {
            self.keep_last_word();
            sync_layout_context(self, observed);
        }
        true
    }

    fn queue_shortcut(&mut self, undo: bool, when: Instant) {
        // Accumulate completed gestures, not key repeats. Undo consumes
        // just the last queued step and ends the cycle.
        if let Some(pending) = self
            .pending
            .as_mut()
            .filter(|p| self.cfg.general.cycle_word && !p.expired(when))
        {
            match pending.action {
                Action::Word(steps) => {
                    pending.action = if undo {
                        Action::Undo {
                            queued_words: steps,
                        }
                    } else {
                        Action::Word(steps + 1)
                    };
                    return;
                }
                Action::Undo { .. } => return,
                Action::Case | Action::Auto(..) => {}
            }
        }
        let action = if undo {
            Action::Undo { queued_words: 0 }
        } else {
            Action::Word(1)
        };
        self.pending = Some(Pending::new(action, when));
    }

    fn case_modifier(&self, raw: &RawKeyEvent) -> bool {
        raw.raw_code == RIGHT_OPTION
            && self.cfg.general.case_hotkey == Hotkey::DoubleRightOption
            && match raw.kind {
                EventKind::Press => raw.modifiers == ModState::ALT,
                EventKind::Release => raw.modifiers.is_empty(),
                EventKind::Repeat => false,
            }
    }

    // Sharing a single pending tap means a different modifier cancels the
    // gesture. Never reserve or consume a modifier on the desktop.
    fn track_modifier_tap(&mut self, raw: &RawKeyEvent) {
        let prior = self.modifier_tap.take();
        let shift = matches!(raw.raw_code, 42 | 54)
            && self.cfg.general.hotkey == Hotkey::DoubleShift
            && !raw.modifiers.has_command();
        if !(shift || self.case_modifier(raw)) || self.blocked() {
            return;
        }
        let prior = prior.filter(|p| {
            p.code == raw.raw_code
                && raw.timestamp.saturating_duration_since(p.when) <= Duration::from_millis(330)
        });
        match raw.kind {
            EventKind::Press if self.held.is_empty() => {
                self.modifier_tap = Some(ModifierTap {
                    code: raw.raw_code,
                    when: raw.timestamp,
                    released: false,
                    second: prior.is_some_and(|p| p.released),
                });
            }
            EventKind::Release => {
                // A tap starts only with no other key held. Any intervening
                // key already took the pending tap at the top of this method.
                let Some(tap) = prior.filter(|p| !p.released) else {
                    return;
                };
                if !tap.second {
                    self.modifier_tap = Some(ModifierTap {
                        released: true,
                        when: raw.timestamp,
                        ..tap
                    });
                } else if shift {
                    self.queue_shortcut(tap.code == 54, raw.timestamp);
                } else if self.selection_gesture.is_some() {
                    self.pending = Some(Pending::new(Action::Case, raw.timestamp));
                }
            }
            _ => {}
        }
    }

    fn arm_selection(
        &mut self,
        start: Instant,
        end: Instant,
        key: Option<u32>,
    ) -> Result<(), PlatformError> {
        // GTK can keep one PRIMARY owner for Shift+arrow and a following
        // Select All. Reversing direction can collapse the range instead.
        let previous = self
            .selection_gesture
            .filter(|previous| key == Some(KEY_A) || (key.is_some() && previous.key == key));
        self.invalidate_context();
        if !self.paused {
            let focus = self.window.focus()?;
            let changed = self.observe_focus(focus);
            // In a terminal Ctrl+A may move to the beginning of a command.
            // A subsequent Backspace cannot prove that the line is empty.
            if !self.blocked() && !self.focus.app.as_ref().is_some_and(|app| app.is_terminal()) {
                let start = previous.filter(|_| !changed).map_or(start, |g| g.start);
                self.selection_gesture = Some(SelectionGesture { start, end, key });
            }
        }
        Ok(())
    }

    fn on_pointer(&mut self, raw: RawKeyEvent) -> Result<(), PlatformError> {
        self.pending = None;
        if raw.kind == EventKind::Press {
            if raw.raw_code == RawKeyEvent::TOUCHPAD {
                self.held.insert(raw.raw_code);
                // A tap may collapse an existing highlight. A physical
                // button on the same pad can still arm a new range on up.
                self.selection_gesture = None;
            } else {
                self.buffer.reset();
                if self.has_history() && self.window.on_panel(Some(raw.timestamp)) {
                    self.pointer_down = None;
                    return Ok(());
                }
                self.invalidate_context();
            }
            self.pointer_down = Some(raw.timestamp);
        } else {
            self.held.remove(&raw.raw_code);
            if let Some(start) = self.pointer_down.take() {
                // Pressing a button can focus a different application.
                // Bind to the field at the end of the drag.
                if !self.has_history() || !self.window.on_panel(Some(raw.timestamp)) {
                    self.arm_selection(start, raw.timestamp, None)?;
                }
            } else if raw.raw_code == RawKeyEvent::TOUCHPAD
                && self.has_history()
                && !self.window.on_panel(Some(raw.timestamp))
            {
                // A key interrupted a touch. The release may still move
                // the caret, but no longer identifies a selection gesture.
                self.invalidate_context();
            }
        }
        Ok(())
    }

    // evdev and the Mac event tap may already hold input when dictionaries
    // finish loading. Never assign those characters to the field we see now.
    fn receive_key(&mut self, raw: RawKeyEvent, now: Instant) -> Result<(), PlatformError> {
        self.statistics.events_seen += 1;
        // An old modifier press may have lost its release in the other
        // session. It must not latch a key in the new session.
        if self.stale_session(raw.timestamp) {
            return Ok(());
        }
        if raw.raw_code == 0 {
            self.held.clear();
            self.invalidate_context();
            return Ok(());
        }
        if raw.timestamp < self.input_since
            || now.saturating_duration_since(raw.timestamp) > EDIT_DEADLINE
        {
            self.discard_queued_key(&raw);
            return Ok(());
        }
        self.on_key(raw)
    }

    fn discard_queued_key(&mut self, raw: &RawKeyEvent) {
        let interrupted = self.buffer.is_discarding() || self.has_history();
        self.invalidate_context();
        // Even a discarded press must inhibit a rewrite until key-up.
        // Pointer scrolls may have no corresponding release.
        let fragment = if raw.kind == EventKind::Release {
            self.held.remove(&raw.raw_code);
            interrupted
        } else {
            if self.wait_release && raw.raw_code != RawKeyEvent::POINTER {
                self.held.insert(raw.raw_code);
            }
            match raw.raw_code {
                15 | 28 | 57 | 96 | 102..=109 | RawKeyEvent::POINTER | RawKeyEvent::TOUCHPAD => {
                    false
                }
                29 | 42 | 54 | 56 | 97 | RIGHT_OPTION | 125 | 126 | CAPS_LOCK | PAUSE | F12 => {
                    interrupted
                }
                _ => true,
            }
        };
        if fragment {
            self.buffer.discard_until_space();
        }
    }

    fn on_key(&mut self, raw: RawKeyEvent) -> Result<(), PlatformError> {
        self.track_modifier_tap(&raw);
        if matches!(raw.raw_code, RawKeyEvent::POINTER | RawKeyEvent::TOUCHPAD) {
            return self.on_pointer(raw);
        }
        if raw.kind == EventKind::Release {
            return self.on_release(raw);
        }
        self.pointer_down = None;
        if self.wait_release {
            self.held.insert(raw.raw_code);
            if let Some(pending) = &mut self.pending {
                pending.ready = None;
            }
        }
        if self.paused {
            return Ok(());
        }
        let bare =
            raw.kind == EventKind::Press && raw.modifiers.remove(ModState::CAPS_LOCK).is_empty();
        let toggle = self.layout_toggle_keys.contains(&raw.raw_code);
        if bare && (toggle || raw.raw_code == CAPS_LOCK) {
            return self.on_layout_key(toggle, raw.modifiers);
        }
        if self.caps_interrupted {
            self.clear_history();
        }
        // Shift with navigation (also Ctrl/Option + Shift) or Select All.
        // Tab can select a new field. Ctrl+D may create multiple cursors.
        let extend_range =
            matches!(raw.raw_code, 102..=109) && raw.modifiers.contains(ModState::SHIFT);
        let select_all =
            raw.raw_code == KEY_A && raw.modifiers == self.window.select_all_modifier();
        if extend_range || select_all {
            return self.arm_selection(raw.timestamp, raw.timestamp, Some(raw.raw_code));
        }
        // Ctrl or Command can start Select All on an existing range. The
        // next command key will either extend it or invalidate the context.
        if matches!(raw.raw_code, 29 | 97 | 125 | 126) && self.selection_gesture.is_some() {
            self.pending = None;
            return Ok(());
        }
        // A bare right Option may be the first half of the case shortcut.
        // A following command key will still invalidate the selection.
        if self.case_modifier(&raw) {
            return Ok(());
        }
        if raw.modifiers.has_command() || raw.raw_code == CAPS_LOCK {
            self.invalidate_context();
            return Ok(());
        }
        // Shift alone may introduce the undo shortcut. Preserve the last edit.
        if matches!(raw.raw_code, 42 | 54) {
            return Ok(());
        }
        self.on_press(raw)
    }

    fn on_release(&mut self, raw: RawKeyEvent) -> Result<(), PlatformError> {
        self.held.remove(&raw.raw_code);
        let previous = self.last_release.replace(raw.timestamp);
        if !self.held.is_empty() || !raw.modifiers.is_empty() {
            return Ok(());
        }
        let Some(pending) = &mut self.pending else {
            return Ok(());
        };
        match &pending.action {
            Action::Auto(edit, _) => {
                // Leave time for a typing burst before splitting a replacement
                // across two queues. Recheck the client before switching.
                let deferred = !self.layout_ctl.confirmation_window().is_zero()
                    || (edit.needs_unicode()
                        && !self.window.commit_delay().is_ok_and(|d| d.is_zero()));
                pending.schedule_after_release(raw.timestamp, previous, deferred);
            }
            Action::Word(_) if self.cfg.general.cycle_word => {
                // A new tap postpones the edit until the next quiet interval.
                pending.ready = Some(raw.timestamp + CYCLE_QUIET);
            }
            _ => return self.finish_pending(),
        }
        Ok(())
    }

    fn on_layout_key(&mut self, toggle: bool, modifiers: ModState) -> Result<(), PlatformError> {
        self.pending = None;
        if self.has_history() || self.selection_gesture.is_some() {
            let focus = self.window.focus()?;
            self.observe_focus(focus);
        }
        if toggle {
            // Compare desktop observations on the same clock, including
            // when the input backend delivers a batch of older events.
            self.observe_toggle(Instant::now());
        } else {
            self.keep_last_word();
            // Linux reports the physical key with CAPS_LOCK. Quartz
            // holds the key in `held` until the lock itself is off.
            if modifiers.contains(ModState::CAPS_LOCK) {
                self.caps_interrupted = !self.caps_interrupted
                    && (self.has_history() || self.selection_gesture.is_some());
            }
        }
        Ok(())
    }

    fn on_press(&mut self, raw: RawKeyEvent) -> Result<(), PlatformError> {
        let hotkey = Self::shortcut(self.cfg.general.hotkey) == Some(raw.raw_code);
        let case = Self::shortcut(self.cfg.general.case_hotkey) == Some(raw.raw_code)
            && raw.modifiers.is_empty();
        if (hotkey || case) && raw.kind == EventKind::Repeat {
            return Ok(());
        }
        if !hotkey && !case {
            self.defer_auto_edit();
        }
        self.refresh_context()?;
        if self.blocked() {
            self.clear_history();
            return Ok(());
        }
        self.remember_source();
        if hotkey || case {
            let missing = self.unavailable_shortcuts();
            if missing.word == Some(raw.raw_code) || missing.case == Some(raw.raw_code) {
                // This key can trigger an unrelated action in the focused app.
                // A failed grab must also veto Shift+key and selection reads.
                self.clear_history();
                return Ok(());
            }
        }
        if case {
            self.pending = Some(Pending::new(Action::Case, raw.timestamp));
        } else if hotkey {
            self.queue_shortcut(raw.modifiers.contains(ModState::SHIFT), raw.timestamp);
        } else {
            self.on_text_key(raw)?;
        }
        if self.pending.is_some() && self.held.is_empty() {
            self.finish_pending()?;
        }
        Ok(())
    }

    fn on_text_key(&mut self, raw: RawKeyEvent) -> Result<(), PlatformError> {
        self.undo = None;
        let selection = self.selection_gesture.take();
        if raw.raw_code == BACKSPACE && raw.kind == EventKind::Press && raw.modifiers.is_empty() {
            // refresh_context has already dropped gestures from other fields.
            self.on_backspace(
                raw.timestamp,
                selection.is_some_and(|gesture| gesture.key == Some(KEY_A)),
            );
            return Ok(());
        }
        if raw.kind == EventKind::Repeat || raw.raw_code == BACKSPACE {
            self.clear_history();
            self.buffer.discard_until_space();
            return Ok(());
        }
        self.expire(raw.timestamp);
        let event = decode_raw_event(&self.layouts, self.current_layout, raw);
        if let Some(mut word) = self.last_word.take() {
            if let Some(ch) = event.text.filter(|c| !c.is_control()) {
                let unit = ReplacementUnit::new(
                    event.raw_code,
                    event.modifiers.contains(ModState::SHIFT),
                    ch,
                );
                if word.append_separator(unit) {
                    self.last_word = Some(word);
                    return Ok(());
                }
                if let Some(prefix) = word.unfinished(self.current_layout) {
                    self.sentence_units = prefix;
                    self.short_floor = self.sentence_units.len();
                    self.buffer.discard_until_space();
                }
            }
        }
        self.buffer_key(&event)
    }

    fn on_backspace(&mut self, when: Instant, all_selected: bool) {
        // Removing the entire field starts a new run. An ordinary deletion
        // or a partial selection can leave an unknown prefix.
        if all_selected {
            self.clear_history();
            self.run_start = RunStart::Cleared;
            return;
        }
        if self.buffer.backspace(when) {
            self.sentence_units.pop();
            self.limit_short_history(when);
            self.short_floor = self.short_floor.min(self.sentence_units.len());
            self.sentence_last_event = Some(when);
            return;
        }
        // A pause or two layout toggles can end automatic detection while
        // the user is still editing the same unfinished word.
        self.keep_last_word();
        if !self.last_word.as_mut().is_some_and(LastWord::backspace) {
            self.clear_history();
            self.buffer.discard_until_space();
        }
    }

    fn buffer_key(&mut self, event: &KeyEvent) -> Result<(), PlatformError> {
        let previous_press = self.sentence_last_event;
        self.remember(event);
        let word = self.buffer.push(event);
        let mut edit = None;
        if let Some(word) = &word {
            self.statistics.words_seen += 1;
            edit = self.plan_word(word)?;
        }
        let space = edit.is_none() && event.text == Some(' ') && self.automatic();
        // An ambiguous letter is never enough to complete an automatic
        // edit. Keep the left word dormant until we know the right one.
        let awaiting_word = space && edit::can_bridge(self);
        if space && !awaiting_word {
            edit = edit::continue_at_space(self);
        }
        if word.is_some() && !awaiting_word {
            self.overlap = None;
        }
        if let Some(edit) = edit {
            let cadence = previous_press
                .map(|last| event.timestamp.saturating_duration_since(last))
                .unwrap_or_default();
            self.pending = Some(Pending::new(Action::Auto(edit, cadence), event.timestamp));
        }
        Ok(())
    }

    fn defer_auto_edit(&mut self) {
        if let Some(Pending {
            action: Action::Auto(edit, _),
            when,
            ..
        }) = self.pending.take()
        {
            if when.elapsed() <= EDIT_DEADLINE {
                self.overlap = Some((self.sentence_units.len(), edit));
            }
        }
    }

    fn plan_word(&mut self, word: &Word) -> Result<Option<edit::AutoEdit>, PlatformError> {
        if !self.automatic() {
            return Ok(None);
        }
        if is_literal(&self.sentence_units, word) {
            // The next correction must not pull a short argument into a
            // phrase. Retain the keystrokes for manual correction.
            self.short_floor = self.sentence_units.len();
            self.overlap = None;
            if self
                .detector
                .rules()
                .resolve_at_boundary(&word.text)
                .is_none()
            {
                return Ok(None);
            }
        }
        let from = find_layout(&self.layouts, word.layout)?;
        let candidates = auto_layouts(&self.cfg, &self.layouts, from);
        let (decision, spelling) = self.detector.decide_with_spelling(word, candidates);
        match decision {
            Decision::Switch {
                from,
                to,
                retype,
                backspaces,
            } => {
                let mut edit = edit::plan_switch(self, from, to, word, &retype, backspaces)?;
                if self.cfg.rules.suggest_exceptions {
                    if let Some(edit) = &mut edit {
                        edit.remember_word(spelling);
                    }
                }
                Ok(edit)
            }
            Decision::Keep => Ok(None),
        }
    }

    fn finish_pending(&mut self) -> Result<(), PlatformError> {
        if self.latest.load(Ordering::Acquire) != self.processed {
            debug!("correction deferred because input continued");
            // The next event may be another shortcut. Ordinary typing and
            // cursor movement discard the pending command in on_key.
            if !self.cfg.general.cycle_word
                || self
                    .pending
                    .as_ref()
                    .is_some_and(|p| matches!(p.action, Action::Auto(..)))
            {
                self.defer_auto_edit();
            } else if let Some(pending) = &mut self.pending {
                // A new release will set a fresh deadline. Do not keep
                // waking the timer while its press is still in the queue.
                pending.ready = None;
            }
            return Ok(());
        }
        let Some(mut pending) = self.pending.take() else {
            return Ok(());
        };
        if pending.expired(Instant::now()) {
            debug!("correction cancelled after deadline");
            return Ok(());
        }
        let when = pending.when;
        let result = match pending.action {
            Action::Word(steps) => {
                // A first Shift tap from the next gesture may already be up.
                let tap = self.modifier_tap.take();
                let keyboard = self.current_layout;
                let result = edit::apply_word_from(self, steps, pending.original_keyboard);
                self.modifier_tap = tap;
                if self.cfg.general.cycle_word && matches!(result, Err(PlatformError::InputQueued))
                {
                    // The input loop will combine another shortcut, or
                    // cancel the request on text, navigation or a click.
                    // Never replay a partial write or extend the deadline.
                    pending.original_keyboard.get_or_insert(keyboard);
                    pending.ready = None;
                    self.pending = Some(pending);
                    return Ok(());
                }
                result?
            }
            Action::Case => edit::change_case(self)?,
            Action::Undo { queued_words: 0 } => undo(self)?,
            Action::Undo { queued_words } => {
                edit::undo_queued(self, queued_words, pending.original_keyboard)?
            }
            Action::Auto(edit, _) if self.automatic() => {
                apply_switch(self, edit)?;
                "auto".into()
            }
            Action::Auto(..) => return Ok(()),
        };
        self.remember_source();
        debug!(%result, elapsed_ms = when.elapsed().as_millis(), "correction handled");
        Ok(())
    }

    fn observe_toggle(&mut self, now: Instant) {
        self.keep_last_word();
        self.toggle_count = if self
            .last_toggle
            .is_some_and(|when| now.saturating_duration_since(when) < TOGGLE_GRACE)
        {
            self.toggle_count.saturating_add(1)
        } else {
            1
        };
        self.last_toggle = Some(now);
        if !self.layout_known || self.layouts.len() != 2 {
            return;
        }
        if let Some(other) = self.layouts.iter().find(|l| l.id != self.current_layout) {
            sync_layout_context(self, other.id);
        }
    }

    // A longer, user-configured word timeout must not revive an old
    // prefix, including when the next key edits a word with Backspace.
    fn limit_short_history(&mut self, now: Instant) {
        let timeout = Duration::from_millis(self.cfg.detection.idle_reset_ms.min(2000));
        if self
            .sentence_last_event
            .is_some_and(|at| now.saturating_duration_since(at) > timeout)
        {
            self.short_floor = self.sentence_units.len();
            self.overlap = None;
        }
    }

    fn remember(&mut self, key: &KeyEvent) {
        let Some(ch) = key.text.filter(|c| !c.is_control()) else {
            self.sentence_units.clear();
            // Even Enter can submit a form or autofocus a nonempty field.
            self.run_start = RunStart::Unknown;
            self.short_floor = 0;
            self.overlap = None;
            self.sentence_last_event = None;
            return;
        };
        self.limit_short_history(key.timestamp);
        if self.sentence_units.len() >= MAX_SENTENCE {
            // Dropping half a word can turn its suffix into a short
            // neighbour of the next correction ("aaz ghbdtn" -> "aaя привет").
            self.run_start = RunStart::Unknown;
            if let Some(first) = self
                .sentence_units
                .iter()
                .position(|u| u.original.is_whitespace())
            {
                let removed = first + 1;
                self.sentence_units.drain(..removed);
                self.short_floor = self.short_floor.saturating_sub(removed);
                self.overlap = self
                    .overlap
                    .take()
                    .and_then(|(end, edit)| end.checked_sub(removed).map(|pos| (pos, edit)));
            } else if ch.is_whitespace() {
                // The separator closes a complete maximum-length word.
                // Let the detector finish it without pulling in a prefix.
                self.sentence_units.clear();
                self.short_floor = 0;
                self.overlap = None;
            } else {
                self.clear_sentence();
                self.buffer.discard_until_space();
            }
        }
        // After deleting a separator, a repeat or an overflow, the start
        // of this word is unknown. A known prefix retained across a pause
        // still allows manual correction of the complete word.
        if self.sentence_units.is_empty() && self.buffer.is_discarding() {
            return;
        }
        self.sentence_last_event = Some(key.timestamp);
        self.sentence_units.push(ReplacementUnit::new(
            key.raw_code,
            key.modifiers.contains(ModState::SHIFT),
            ch,
        ));
    }
}

fn find_layout(layouts: &[Layout], id: LayoutId) -> Result<&Layout, PlatformError> {
    layouts
        .iter()
        .find(|l| l.id == id)
        .ok_or_else(|| PlatformError::Unavailable(text::input_unknown_source(id.0)))
}

fn build_detector(cfg: &Config, layouts: &[Layout], dirs: &[PathBuf]) -> Detector {
    let dicts = dictionary::build(&cfg.rules.dictionaries, layouts, dirs);
    Detector::new(dicts, cfg.detection.min_word_len)
        .with_rules(crate::sources::word_rules(&cfg.rules, layouts))
}

fn sync_layout_context(state: &mut OrchState, id: LayoutId) {
    if state.current_layout != id && !state.cfg.layouts.pairs.is_empty() {
        let interrupted = state.sentence_units.is_empty() && state.buffer.is_discarding();
        state.buffer = build_buffer(&state.cfg, &state.layouts, id);
        if interrupted {
            state.buffer.discard_until_space();
        }
    }
    state.current_layout = id;
    state.injector.set_layout_context(&state.layouts, id);
}

fn decode_raw_event(layouts: &[Layout], current_layout: LayoutId, raw: RawKeyEvent) -> KeyEvent {
    let text = layouts
        .iter()
        .find(|l| l.id == current_layout)
        .and_then(|l| {
            l.map
                .decode(raw.raw_code, raw.modifiers.contains(ModState::SHIFT))
        });
    KeyEvent {
        raw_code: raw.raw_code,
        layout: current_layout,
        modifiers: raw.modifiers,
        kind: raw.kind,
        text,
        timestamp: raw.timestamp,
    }
}
