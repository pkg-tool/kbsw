//! One owner of the input history, current focus, and pending edit.

mod apps;
mod edit;
mod memory;
mod suggestions;
#[cfg(all(test, target_os = "linux"))]
mod tests;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, select, tick, Receiver, Sender};
use kbd53_config::{Config, Hotkey};
use kbd53_core::buffer::{BufferConfig, KeystrokeBuffer};
use kbd53_core::detector::{Decision, Detector};
use kbd53_core::layout::{KeyRoles, Layout, LayoutId};
use kbd53_core::rules::Dictionaries;
use kbd53_core::{EventKind, KeyEvent, ModState, RawKeyEvent, ReplacementUnit, Word};
use kbd53_platform::window::{Focus, SelectionGesture, Shortcuts};
use kbd53_platform::{
    ActiveAppObserver, InputInjector, InputSource, LayoutController, PlatformError,
};
use thiserror::Error;
use tracing::{debug, info, warn};

use crate::dictionary;
use crate::ipc::{IpcKind, IpcListener, IpcRequest, IpcResponse};
use crate::signals::{self, Signal};

use edit::{apply_convert, apply_switch, apply_word, undo, LastWord, Undo};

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

enum OrchEvent {
    Key { raw: RawKeyEvent, serial: u64 },
    InputError(PlatformError),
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

/// Run the application with an explicit signal stream. Tests use an inert stream.
pub fn run(deps: Dependencies, cfg: Config) -> Result<(), RunError> {
    run_loop(deps, cfg, crossbeam_channel::never(), false)
}

/// Install process-wide signal handlers only in the daemon, never in the client or tests.
pub fn run_daemon(deps: Dependencies, cfg: Config) -> Result<(), RunError> {
    let (tx, rx) = bounded(8);
    signals::install(tx)?;
    let fallback_indicator = !deps.window.has_panel();
    run_loop(deps, cfg, rx, fallback_indicator)
}

fn start_indicator(socket: PathBuf) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let indicator = exe.with_file_name("kbd53-indicator");
    if !indicator.is_file() {
        return;
    }
    // The optional AppIndicator exits on parent death or loss of the socket.
    let _ = std::thread::Builder::new()
        .name("kbd53-indicator".into())
        .spawn(move || {
            if let Err(e) = std::process::Command::new(indicator)
                .arg("--socket")
                .arg(socket)
                .status()
            {
                warn!(error = %e, "could not start tray indicator");
            }
        });
}

fn run_loop(
    mut deps: Dependencies,
    cfg: Config,
    signals: Receiver<Signal>,
    fallback_indicator: bool,
) -> Result<(), RunError> {
    let layouts = deps.layout.list()?;
    let latest = Arc::new(AtomicU64::new(0));
    let focus_events = Arc::new(AtomicU64::new(0));
    let observed = focus_events.clone();
    let counter = Arc::downgrade(&latest);
    // Subscribe before sampling focus. A foreground change while dictionaries
    // load must not leave the wrong app's shortcuts active until the first key.
    let (wake, mut changes) = bounded(1);
    let watching = deps.window.watch_focus(Box::new(move || {
        // A programmatic focus change can interrupt a multi-batch edit
        // without producing a single key or pointer event.
        observed.fetch_add(1, Ordering::Release);
        if let Some(counter) = counter.upgrade() {
            let _ = wake.try_send((Instant::now(), counter.load(Ordering::Acquire)));
        }
    }));
    if !watching {
        changes = crossbeam_channel::never();
    }
    let focus = deps.window.focus()?;
    // An IME may be active at login. While input is restricted we only
    // need a map to initialize the decoder. Every edit re-reads the source.
    let current = match deps.layout.current() {
        Err(_) if focus.restricted && !layouts.is_empty() => layouts[0].id,
        current => current?,
    };
    find_layout(&layouts, current)?;
    deps.injector.set_layout_context(&layouts, current);
    let (detector, dicts) = build_detector(&cfg, &layouts, &deps.dictionary_dirs);
    let buffer = build_buffer(&cfg, &layouts, current);
    let wait_release = deps.input.reports_releases();
    let (tx, rx) = bounded(256);
    let (ipc_tx, ipc_rx) = bounded(16);
    let listener = IpcListener::bind(&deps.socket_path)?;
    listener.spawn(ipc_tx)?;
    let input_since = Instant::now();
    let input = spawn_input_thread(deps.input, tx, &latest)?;
    if fallback_indicator {
        start_indicator(deps.socket_path);
    }
    let mut state = OrchState {
        paused: cfg.general.paused,
        memory: memory::AppLayouts::new(watching),
        dictionary_dirs: deps.dictionary_dirs,
        cfg,
        layouts,
        focus,
        current_layout: current,
        statistics: Statistics::default(),
        buffer,
        detector,
        injector: deps.injector,
        layout_ctl: deps.layout,
        window: deps.window,
        config_path: deps.config_path,
        version: deps.version,
        last_toggle: None,
        toggle_count: 0,
        layout_known: true,
        layouts_changed: false,
        layout_toggle_keys: deps.layout_toggle_keys,
        last_word: None,
        pointer_down: None,
        selection_gesture: None,
        hint: None,
        editing: None,
        suggestions: suggestions::Suggestions::default(),
        caps_interrupted: false,
        sentence_units: Vec::new(),
        sentence_last_event: None,
        last_release: None,
        dicts,
        latest,
        focus_events,
        processed: 0,
        held: HashSet::new(),
        input_since,
        wait_release,
        modifier_tap: None,
        pending: None,
        overlap: None,
        undo: None,
    };
    info!(?current, layouts = state.layouts.len(), "ready");
    state.check_memory_support();
    if changes.try_recv().is_ok() {
        state.check_foreground();
    }
    state.publish_controls();
    let timer = tick(Duration::from_millis(250));
    let focus_timer = tick(Duration::from_secs(1));
    loop {
        let ready = state.pending.as_ref().and_then(|pending| pending.ready);
        let deadline = ready.map_or_else(crossbeam_channel::never, crossbeam_channel::at);
        let restore = state
            .memory
            .ready()
            .map_or_else(crossbeam_channel::never, crossbeam_channel::at);
        select! {
            recv(restore) -> _ => state.restore_app_layout(),
            recv(deadline) -> _ => {
                if let Err(e) = state.finish_pending() {
                    state.cancel_edit(e);
                }
            },
            recv(rx) -> msg => match msg {
                Ok(OrchEvent::Key { raw, serial }) => {
                    state.processed = serial;
                    if let Err(e) = state.receive_key(raw, Instant::now()) {
                        state.cancel_edit(e);
                    }
                }
                Ok(OrchEvent::InputError(e)) => return Err(e.into()),
                Err(_) => break,
            },
            recv(ipc_rx) -> request => {
                let Ok(request) = request else { break };
                let quit = matches!(request.kind, IpcKind::Quit);
                state.handle_ipc(request);
                if quit { break; }
            },
            recv(signals) -> signal => match signal {
                Ok(Signal::Hup) => if let Err(e) = state.reload() {
                    warn!(error = %e, "reload failed");
                },
                Ok(Signal::Term) | Err(_) => break,
            },
            recv(timer) -> _ => state.expire(Instant::now()),
            recv(focus_timer) -> _ => state.check_idle_focus(),
            recv(changes) -> signal => {
                match signal {
                    Ok((when, serial)) => state.on_activation(when, serial),
                    Err(_) => {
                        changes = crossbeam_channel::never();
                        state.memory = memory::AppLayouts::default();
                        state.check_foreground();
                    }
                }
            }
        }
    }
    // Keep the socket and the session lock until the old input tap is gone.
    // Closing both receivers also unblocks a sender with a full queue.
    state.window.controls_changed(Shortcuts::default());
    drop(state);
    drop(rx);
    drop(ipc_rx);
    let _ = input.join();
    Ok(())
}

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
        let quiet = auto_delay(before.min(after), deferred);
        self.ready = Some(Instant::now() + quiet);
    }
}

// Switching through a compositor shortcut costs another 30–65 ms on IBus.
// An asynchronous input method can also need a pause after deletion.
// Even after slow typing the next key can follow Space almost immediately.
// Leave room for that key. For sustained typing wait for a break instead
// of starting a switch near the expected next press.
fn auto_delay(gap: Duration, deferred: bool) -> Duration {
    if deferred {
        let pause = Duration::from_millis(180);
        return if gap < pause {
            pause
        } else {
            Duration::from_millis(100)
        };
    }
    // At typing speed a single key interval is a poor prediction of the
    // next one. Keep rapid presses together even if the user slows down.
    if gap < Duration::from_millis(40) {
        Duration::from_millis(130)
    } else {
        Duration::ZERO
    }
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
    sentence_last_event: Option<Instant>,
    last_release: Option<Instant>,
    dicts: Dictionaries,
    // A physical key can arrive while a desktop call is in progress. Never
    // erase at the old caret once the reader has seen another press or click.
    latest: Arc<AtomicU64>,
    focus_events: Arc<AtomicU64>,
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
    // Keep platform order even when the configuration lists IDs differently.
    // Missing IDs must not turn a restricted list into "all layouts".
    fn manual_layouts(&self) -> impl Iterator<Item = &Layout> + Clone {
        let manual = &self.cfg.layouts.manual;
        self.layouts
            .iter()
            .filter(move |layout| manual.is_empty() || manual.contains(&layout.display_name))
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
        if matches!(error, PlatformError::LayoutsChanged(_)) {
            self.set_layouts_changed(true);
        }
        self.clear_history();
        if self.latest.load(Ordering::Acquire) != self.processed {
            self.buffer.discard_until_space();
        }
        warn!(%error, "skipping correction");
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

    fn clear_sentence(&mut self) {
        self.buffer.reset();
        self.sentence_units.clear();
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
                Some(code) => self
                    .layouts
                    .iter()
                    .find(|l| l.display_name == code)
                    .map(|l| l.id)
                    .ok_or_else(|| {
                        PlatformError::Unavailable("input source is absent or changing".into())
                    })?,
                None => self.layout_ctl.current()?,
            };
            if self.observe_layout(observed, Instant::now()) {
                return Ok(moved);
            }
            let budget = Duration::from_millis(self.cfg.detection.switch_settle_ms);
            if start.elapsed() >= budget || self.latest.load(Ordering::Acquire) != self.processed {
                return Err(PlatformError::Unavailable(
                    "input source is still changing".into(),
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
            self.held.remove(&raw.raw_code);
            let previous = self.last_release.replace(raw.timestamp);
            if self.held.is_empty() && raw.modifiers.is_empty() {
                if let Some(pending) = &mut self.pending {
                    if let Action::Auto(edit, _) = &pending.action {
                        // Allow the user to finish a burst before splitting
                        // a rewrite across two input queues. Recheck the
                        // actual client during preflight, before switching.
                        let deferred = !self.layout_ctl.confirmation_window().is_zero()
                            || (edit.needs_unicode()
                                && !self.window.commit_delay().is_ok_and(|d| d.is_zero()));
                        pending.schedule_after_release(raw.timestamp, previous, deferred);
                    } else if self.cfg.general.cycle_word
                        && matches!(pending.action, Action::Word(_))
                    {
                        // The first tap of another double Shift must also
                        // postpone the edit until the next quiet interval.
                        pending.ready = Some(raw.timestamp + CYCLE_QUIET);
                    } else {
                        self.finish_pending()?;
                    }
                }
            }
            return Ok(());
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
                if raw.modifiers.contains(ModState::CAPS_LOCK) {
                    self.caps_interrupted = !self.caps_interrupted
                        && (self.has_history() || self.selection_gesture.is_some());
                }
            }
            return Ok(());
        }
        if self.caps_interrupted {
            self.clear_history();
        }
        // Shift with navigation (also Ctrl/Option + Shift) or Select All.
        // Tab can select a new field. Ctrl+D may create multiple cursors.
        if matches!(raw.raw_code, 102..=109) && raw.modifiers.contains(ModState::SHIFT) {
            return self.arm_selection(raw.timestamp, raw.timestamp, Some(raw.raw_code));
        }
        if raw.raw_code == KEY_A && raw.modifiers == self.window.select_all_modifier() {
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
            self.undo = None;
            let selection = self.selection_gesture.take();
            if raw.raw_code == 14 && raw.kind == EventKind::Press && raw.modifiers.is_empty() {
                // Removing Select All starts a new field. A partial selection
                // or an ordinary deletion can leave an unknown word prefix.
                // refresh_context has already dropped gestures from other fields.
                if selection.is_some_and(|gesture| gesture.key == Some(KEY_A)) {
                    self.clear_history();
                    return Ok(());
                }
                if self.buffer.backspace(raw.timestamp) {
                    self.sentence_units.pop();
                    self.sentence_last_event = Some(raw.timestamp);
                    return Ok(());
                }
                // A pause or two layout toggles can end automatic detection
                // while the user is still editing the same unfinished word.
                self.keep_last_word();
                if self.last_word.as_mut().is_some_and(LastWord::backspace) {
                    return Ok(());
                }
            }
            if raw.kind == EventKind::Repeat || raw.raw_code == 14 {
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
                        self.buffer.discard_until_space();
                    }
                }
            }
            let previous_press = self.sentence_last_event;
            self.remember(&event);
            let word = self.buffer.push(&event);
            let mut edit = None;
            if let Some(word) = &word {
                self.statistics.words_seen += 1;
                edit = self.plan_word(word)?;
            }
            if edit.is_none() && event.text == Some(' ') && self.automatic() {
                edit = edit::continue_at_space(self);
            }
            if word.is_some() {
                self.overlap = None;
            }
            if let Some(edit) = edit {
                let cadence = previous_press
                    .map(|last| event.timestamp.saturating_duration_since(last))
                    .unwrap_or_default();
                self.pending = Some(Pending::new(Action::Auto(edit, cadence), event.timestamp));
            }
        }
        if self.pending.is_some() && self.held.is_empty() {
            self.finish_pending()?;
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

    fn plan_word(&self, word: &Word) -> Result<Option<edit::AutoEdit>, PlatformError> {
        if !self.automatic() {
            return Ok(None);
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
                if queued_words > 1 {
                    edit::apply_word_from(self, queued_words - 1, pending.original_keyboard)?;
                } else if let Some(keyboard) = pending.original_keyboard {
                    edit::switch(self, keyboard)?;
                }
                self.clear_history();
                "undone".into()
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

    fn remember(&mut self, key: &KeyEvent) {
        let Some(ch) = key.text.filter(|c| !c.is_control()) else {
            self.sentence_units.clear();
            self.overlap = None;
            self.sentence_last_event = None;
            return;
        };
        if self.sentence_units.len() >= MAX_SENTENCE {
            // Dropping half a word can turn its suffix into a short
            // neighbour of the next correction ("aaz ghbdtn" -> "aaя привет").
            if let Some(first) = self
                .sentence_units
                .iter()
                .position(|u| u.original.is_whitespace())
            {
                let removed = first + 1;
                self.sentence_units.drain(..removed);
                self.overlap = self
                    .overlap
                    .take()
                    .and_then(|(end, edit)| end.checked_sub(removed).map(|pos| (pos, edit)));
            } else if ch.is_whitespace() {
                // The separator closes a complete maximum-length word.
                // Let the detector finish it without pulling in a prefix.
                self.sentence_units.clear();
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

    fn reload(&mut self) -> Result<(), RunError> {
        let cfg = kbd53_config::load(self.config_path.as_deref())?;
        if cfg.ipc.socket != self.cfg.ipc.socket {
            return Err(kbd53_config::ConfigError::Validation(
                "restart kbd53d to change ipc.socket".into(),
            )
            .into());
        }
        let (detector, dicts) = build_detector(&cfg, &self.layouts, &self.dictionary_dirs);
        self.hint = None;
        if self.cfg.apps != cfg.apps || self.cfg.general.paused != cfg.general.paused {
            self.memory.clear();
        }
        if self.cfg.rules != cfg.rules
            || self.cfg.apps != cfg.apps
            || self.cfg.general.paused != cfg.general.paused
        {
            self.suggestions.clear();
        }
        self.invalidate_context();
        self.buffer = build_buffer(&cfg, &self.layouts, self.current_layout);
        self.detector = detector;
        self.dicts = dicts;
        if self.cfg.general.paused != cfg.general.paused {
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

    fn handle_ipc(&mut self, req: IpcRequest) {
        self.expire(Instant::now());
        // A restored keyboard list can be used again if it exactly matches
        // this session. Never enumerate sources on every character.
        if self.layouts_changed && !matches!(req.kind, IpcKind::Layouts | IpcKind::Quit) {
            let _ = self.check_layouts();
        }
        let update_controls = matches!(
            req.kind,
            IpcKind::Hotkey(_)
                | IpcKind::CaseKey(_)
                | IpcKind::Language(_)
                | IpcKind::Auto(_)
                | IpcKind::Cycle(_)
                | IpcKind::Pause
                | IpcKind::Resume
        );
        let reply = match req.kind {
            IpcKind::Status => {
                let active = self.layout_ctl.current().ok();
                if active.is_none() && !self.layouts_changed {
                    let _ = self.check_layouts();
                }
                let app = self.focus.app.as_ref().map(|app| &app.0);
                let layout = self
                    .layouts
                    .iter()
                    .find(|l| Some(l.id) == active)
                    .map(|l| &l.display_name);
                let missing = self.unavailable_shortcuts();
                let word_available = missing.word.is_none();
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
                let lang = kbd53_i18n::tr("ru", "en");
                IpcResponse::Ok(format!(
                    "paused={} layout={layout:?} app={app:?} events={} words={} switches={} blocked={} auto={} corrections={} hotkey={} can_word={can_word} can_undo={} panel={} cycle_word={} hint={hint} offer={offer} case_key={case} mode={mode} shortcuts={shortcuts} app_ids={app_ids} memory={memory} language={language} lang={lang} word_available={word_available} case_available={case_available} scheduled={scheduled}",
                    self.paused, stats.events_seen, stats.words_seen, stats.switches_done, self.blocked(), self.cfg.general.auto,
                    stats.corrections, self.cfg.general.hotkey.name(), can_undo, self.window.has_panel(), self.cfg.general.cycle_word
                ))
            }
            IpcKind::ActiveApp => self.active_app(),
            IpcKind::Language(language) => {
                // Changing the UI language must not reset a word or rebuild dictionaries.
                match kbd53_config::set_language(self.config_path.as_deref(), language) {
                    Ok(()) => {
                        self.cfg.general.language = language;
                        language.apply();
                        IpcResponse::Ok(format!("language={}", language.code()))
                    }
                    Err(error) => IpcResponse::Err(error),
                }
            }
            IpcKind::Editing(enabled) => {
                self.guard_editor(enabled);
                IpcResponse::Ok("updated".into())
            }
            IpcKind::Hotkey(key) | IpcKind::CaseKey(key) => {
                let mut general = self.cfg.general.clone();
                let case = matches!(req.kind, IpcKind::CaseKey(_));
                let name = if case {
                    general.case_hotkey = key;
                    "case_key"
                } else {
                    general.hotkey = key;
                    "hotkey"
                };
                let path = self.config_path.as_deref();
                match general.validate_keys().and_then(|_| {
                    if case {
                        kbd53_config::set_case_hotkey(path, key)
                    } else {
                        kbd53_config::set_hotkey(path, key)
                    }
                }) {
                    Ok(()) => {
                        self.clear_history();
                        self.cfg.general = general;
                        self.hint = None;
                        IpcResponse::Ok(format!("{name}={}", key.name()))
                    }
                    Err(e) => IpcResponse::Err(e),
                }
            }
            IpcKind::Auto(enabled) => {
                match kbd53_config::set_auto(self.config_path.as_deref(), enabled) {
                    Ok(()) => {
                        self.pending = None;
                        self.overlap = None;
                        self.cfg.general.auto = enabled;
                        IpcResponse::Ok(format!("auto={enabled}"))
                    }
                    Err(e) => IpcResponse::Err(e),
                }
            }
            IpcKind::Cycle(enabled) => {
                match kbd53_config::set_cycle_word(self.config_path.as_deref(), enabled) {
                    Ok(()) => {
                        if self.cfg.general.cycle_word != enabled {
                            self.clear_history();
                            self.cfg.general.cycle_word = enabled;
                        }
                        IpcResponse::Ok(format!("cycle_word={enabled}"))
                    }
                    Err(e) => IpcResponse::Err(e),
                }
            }
            IpcKind::Pause | IpcKind::Resume => {
                self.invalidate_context();
                self.hint = None;
                self.suggestions.clear();
                self.memory.clear();
                self.paused = matches!(req.kind, IpcKind::Pause);
                if !self.paused {
                    self.check_foreground();
                }
                IpcResponse::Ok(if self.paused { "paused" } else { "resumed" }.into())
            }
            IpcKind::Reload => match self.reload() {
                Ok(()) => IpcResponse::Ok("reloaded".into()),
                Err(e) => IpcResponse::Err(format!("reload: {e}")),
            },
            IpcKind::Version => IpcResponse::Ok(self.version.to_string()),
            IpcKind::Offer(action, id) => match self.offer_action(action, id) {
                Ok(message) => IpcResponse::Ok(message),
                Err(error) => IpcResponse::Err(error),
            },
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
                let result = self.refresh_context().and_then(|_| edit::switch(self, id));
                match result {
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
            IpcKind::Quit => IpcResponse::Ok("bye".into()),
            IpcKind::Word | IpcKind::Case | IpcKind::Convert | IpcKind::Undo => {
                let result = match req.kind {
                    IpcKind::Undo => undo(self),
                    IpcKind::Word => apply_word(self, 1),
                    IpcKind::Case => edit::change_case(self),
                    _ => apply_convert(self),
                };
                match result {
                    Ok(msg) => {
                        self.remember_source();
                        IpcResponse::Ok(msg)
                    }
                    Err(e) => {
                        self.clear_history();
                        warn!(error = %e, "skipping manual edit");
                        IpcResponse::Err(e.to_string())
                    }
                }
            }
        };
        if update_controls {
            self.publish_controls();
        }
        req.respond(reply);
    }
}

fn find_layout(layouts: &[Layout], id: LayoutId) -> Result<&Layout, PlatformError> {
    layouts
        .iter()
        .find(|l| l.id == id)
        .ok_or_else(|| PlatformError::Unavailable(format!("unknown input source {}", id.0)))
}

pub(crate) fn auto_layouts<'a>(
    cfg: &'a Config,
    layouts: &'a [Layout],
    from: &'a Layout,
) -> impl Iterator<Item = &'a Layout> {
    layouts.iter().filter(move |to| {
        to.id == from.id
            || cfg.layouts.allows_pair(
                (&from.code, &from.display_name),
                (&to.code, &to.display_name),
            )
    })
}

pub(crate) fn build_buffer(cfg: &Config, layouts: &[Layout], current: LayoutId) -> KeystrokeBuffer {
    let c = &cfg.detection;
    let roles = match layouts.iter().find(|l| l.id == current) {
        Some(source) if !cfg.layouts.pairs.is_empty() => {
            KeyRoles::from_layouts(auto_layouts(cfg, layouts, source))
        }
        _ => KeyRoles::from_layouts(layouts),
    };
    KeystrokeBuffer::new(
        BufferConfig {
            // Count every completed word. The detector applies min_word_len to
            // the actual candidate, including words surrounded by punctuation.
            min_word_len: 1,
            max_word_len: c.max_word_len,
            idle_reset: Duration::from_millis(c.idle_reset_ms),
        },
        roles,
    )
}

fn build_detector(cfg: &Config, layouts: &[Layout], dirs: &[PathBuf]) -> (Detector, Dictionaries) {
    let dicts = dictionary::build(&cfg.rules.dictionaries, layouts, dirs);
    (
        Detector::new(dicts.clone(), cfg.detection.min_word_len)
            .with_rules(crate::sources::word_rules(&cfg.rules, layouts)),
        dicts,
    )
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

fn spawn_input_thread(
    mut src: Box<dyn InputSource>,
    sink: Sender<OrchEvent>,
    latest: &Arc<AtomicU64>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    let latest = Arc::downgrade(latest);
    std::thread::Builder::new()
        .name("kbd53-input".into())
        .spawn(move || {
            while latest.strong_count() > 0 {
                match src.poll(Duration::from_millis(100)) {
                    Ok(Some(raw)) => {
                        let Some(counter) = latest.upgrade() else {
                            return;
                        };
                        let serial = if raw.kind == EventKind::Release {
                            counter.load(Ordering::Acquire)
                        } else {
                            counter.fetch_add(1, Ordering::AcqRel) + 1
                        };
                        if sink.send(OrchEvent::Key { raw, serial }).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        let _ = sink.send(OrchEvent::InputError(e));
                        return;
                    }
                }
            }
        })
}
