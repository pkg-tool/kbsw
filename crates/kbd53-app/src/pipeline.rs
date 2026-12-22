//! One owner of the input history, current focus, and pending edit.

mod edit;
#[cfg(test)]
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
use kbd53_platform::window::Focus;
use kbd53_platform::{
    ActiveAppObserver, InputInjector, InputSource, LayoutController, PlatformError,
};
use thiserror::Error;
use tracing::{debug, info, warn};

use crate::dictionary;
use crate::ipc::{IpcKind, IpcListener, IpcRequest, IpcResponse};
use crate::signals::{self, Signal};

use edit::{apply_convert, apply_switch, apply_word, undo, Undo};

const SENTENCE_IDLE: Duration = Duration::from_secs(15);
const TOGGLE_GRACE: Duration = Duration::from_millis(250);
const PAUSE: u32 = 119;
const F12: u32 = 88;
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
    let current = deps.layout.current()?;
    find_layout(&layouts, current)?;
    let focus = deps.window.focus()?;
    deps.injector.set_layout_context(&layouts, current);
    let (detector, dicts) = build_detector(&cfg, &layouts);
    let buffer = build_buffer(&cfg, &layouts);
    let latest = Arc::new(AtomicU64::new(0));
    let wait_release = deps.input.reports_releases();
    let (tx, rx) = bounded(256);
    let (ipc_tx, ipc_rx) = bounded(16);
    let listener = IpcListener::bind(&deps.socket_path)?;
    spawn_input_thread(deps.input, tx, &latest)?;
    listener.spawn(ipc_tx)?;
    if fallback_indicator {
        start_indicator(deps.socket_path);
    }
    let mut state = OrchState {
        paused: cfg.general.paused,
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
        layout_toggle_keys: deps.layout_toggle_keys,
        sentence_units: Vec::new(),
        sentence_last_event: None,
        dicts,
        latest,
        processed: 0,
        held: HashSet::new(),
        wait_release,
        shift: None,
        pending: None,
        overlap: None,
        undo: None,
    };
    info!(?current, layouts = state.layouts.len(), "ready");
    state.publish_controls();
    let timer = tick(Duration::from_millis(250));
    loop {
        let ready = state.pending.as_ref().and_then(|pending| pending.ready);
        let deadline = ready.map_or_else(crossbeam_channel::never, crossbeam_channel::at);
        select! {
            recv(deadline) -> _ => {
                if let Err(e) = state.finish_pending() {
                    state.cancel_edit(e);
                }
            },
            recv(rx) -> msg => match msg {
                Ok(OrchEvent::Key { raw, serial }) => {
                    state.processed = serial;
                    if let Err(e) = state.on_key(raw) {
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
            recv(timer) -> _ => state.expire(),
        }
    }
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
    Word,
    Undo,
}

struct ShiftTap {
    code: u32,
    when: Instant,
    released: bool,
    second: bool,
}

struct Pending {
    action: Action,
    when: Instant,
    ready: Option<Instant>,
}

impl Pending {
    fn new(action: Action, when: Instant) -> Self {
        Self {
            action,
            when,
            ready: None,
        }
    }

    fn schedule_after_release(&mut self, release: Instant) {
        let Action::Auto(_, cadence) = self.action else {
            return;
        };
        // A rolling sequence can leave less than two display frames for a
        // desktop round trip and replay. In that case wait one key interval.
        // With well-separated presses, start as soon as the keys are up.
        let held = release.saturating_duration_since(self.when);
        let gap = cadence.saturating_sub(held);
        let quiet = if gap < Duration::from_millis(40) {
            cadence.clamp(Duration::from_millis(48), Duration::from_millis(100))
        } else {
            Duration::ZERO
        };
        self.ready = Some(Instant::now() + quiet);
    }
}

struct OrchState {
    cfg: Config,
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
    last_toggle: Option<(LayoutId, Instant)>,
    layout_toggle_keys: Vec<u32>,
    sentence_units: Vec<ReplacementUnit>,
    sentence_last_event: Option<Instant>,
    dicts: Dictionaries,
    // A physical key can arrive while a desktop call is in progress. Never
    // erase at the old caret once the reader has seen another press or click.
    latest: Arc<AtomicU64>,
    processed: u64,
    held: HashSet<u32>,
    wait_release: bool,
    shift: Option<ShiftTap>,
    pending: Option<Pending>,
    // The correction interrupted by the next key and where it ended in sentence_units.
    overlap: Option<(usize, edit::AutoEdit)>,
    undo: Option<Undo>,
}

impl OrchState {
    fn shortcut(&self) -> Option<u32> {
        match self.cfg.general.hotkey {
            Hotkey::Pause => Some(PAUSE),
            Hotkey::F12 => Some(F12),
            Hotkey::DoubleShift | Hotkey::Off => None,
        }
    }

    fn publish_controls(&mut self) {
        let shortcut = self.shortcut().filter(|_| !self.paused);
        self.window.controls_changed(shortcut);
    }

    fn cancel_edit(&mut self, error: PlatformError) {
        self.clear_history();
        if self.latest.load(Ordering::Acquire) != self.processed {
            self.buffer.discard_until_space();
        }
        warn!(%error, "skipping correction");
    }

    fn clear_history(&mut self) {
        self.buffer.reset();
        self.sentence_units.clear();
        self.sentence_last_event = None;
        self.shift = None;
        self.pending = None;
        self.overlap = None;
        self.undo = None;
    }

    fn expire(&mut self) {
        if self
            .sentence_last_event
            .is_some_and(|t| t.elapsed() > SENTENCE_IDLE)
            || self
                .undo
                .as_ref()
                .is_some_and(|u| u.when.elapsed() > SENTENCE_IDLE)
            || self
                .pending
                .as_ref()
                .is_some_and(|p| p.when.elapsed() > EDIT_DEADLINE)
        {
            self.clear_history();
        }
    }

    fn refresh_context(&mut self) -> Result<bool, PlatformError> {
        let (focus, source) = self.window.context()?;
        let moved = focus != self.focus;
        if moved {
            self.clear_history();
            self.focus = focus;
            self.last_toggle = None;
        }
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
                    PlatformError::Unavailable("XKB source is absent or changing".into())
                })?,
            None => self.layout_ctl.current()?,
        };
        let previous = self.current_layout;
        self.observe_layout(observed);
        Ok(moved || previous != self.current_layout)
    }

    fn blocked(&self) -> bool {
        let excluded = &self.cfg.apps.blocklist;
        self.paused
            || self.focus.restricted
            || (!excluded.is_empty()
                && self
                    .focus
                    .app
                    .as_ref()
                    .is_none_or(|app| excluded.iter().any(|id| id.eq_ignore_ascii_case(&app.0))))
    }

    /// Reconcile desktop and physical input in order. A hardware toggle
    /// can reach evdev just before the compositor commits its new group.
    fn observe_layout(&mut self, observed: LayoutId) {
        if let Some((old, when)) = self.last_toggle {
            if old == observed && when.elapsed() < TOGGLE_GRACE {
                return;
            }
            self.last_toggle = None;
        }
        if observed != self.current_layout {
            self.clear_history();
            sync_layout_context(self, observed);
        }
    }

    // A chord or a long hold is never a tap. Left and right Shift
    // are intentionally separate so undo is available on small keyboards.
    fn track_shift(&mut self, raw: &RawKeyEvent) {
        let prior = self.shift.take();
        if self.cfg.general.hotkey != Hotkey::DoubleShift
            || !matches!(raw.raw_code, 42 | 54)
            || self.paused
            || raw.modifiers.has_command()
        {
            return;
        }
        let prior = prior.filter(|p| {
            p.code == raw.raw_code
                && raw.timestamp.saturating_duration_since(p.when) <= Duration::from_millis(330)
        });
        match raw.kind {
            EventKind::Press if self.held.is_empty() => {
                self.shift = Some(ShiftTap {
                    code: raw.raw_code,
                    when: raw.timestamp,
                    released: false,
                    second: prior.is_some_and(|p| p.released),
                });
            }
            EventKind::Release if self.held.len() == 1 => {
                let Some(tap) = prior.filter(|p| !p.released) else {
                    return;
                };
                if tap.second {
                    let action = if tap.code == 42 {
                        Action::Word
                    } else {
                        Action::Undo
                    };
                    self.pending = Some(Pending::new(action, raw.timestamp));
                } else {
                    self.shift = Some(ShiftTap {
                        released: true,
                        when: raw.timestamp,
                        ..tap
                    });
                }
            }
            _ => {}
        }
    }

    fn on_key(&mut self, raw: RawKeyEvent) -> Result<(), PlatformError> {
        self.statistics.events_seen += 1;
        self.track_shift(&raw);
        if raw.raw_code == 0 {
            self.held.clear();
            self.clear_history();
            return Ok(());
        }
        if raw.raw_code == RawKeyEvent::TOUCHPAD && raw.kind == EventKind::Press {
            self.held.insert(raw.raw_code);
            self.pending = None;
            return Ok(());
        }
        if matches!(raw.raw_code, RawKeyEvent::POINTER | RawKeyEvent::TOUCHPAD) {
            self.held.remove(&raw.raw_code);
            self.pending = None;
            self.buffer.reset();
            if (!self.sentence_units.is_empty() || self.undo.is_some()) && !self.window.on_panel() {
                self.clear_history();
            }
            return Ok(());
        }
        if raw.kind == EventKind::Release {
            self.held.remove(&raw.raw_code);
            if self.held.is_empty() && raw.modifiers.is_empty() {
                if let Some(pending) = &mut self.pending {
                    if matches!(pending.action, Action::Auto(..)) {
                        pending.schedule_after_release(raw.timestamp);
                    } else {
                        self.finish_pending()?;
                    }
                }
            }
            return Ok(());
        }
        if self.wait_release {
            self.held.insert(raw.raw_code);
            if let Some(pending) = &mut self.pending {
                pending.ready = None;
            }
        }
        if self.paused {
            return Ok(());
        }
        if raw.kind == EventKind::Press
            && raw.modifiers.remove(ModState::CAPS_LOCK).is_empty()
            && self.layout_toggle_keys.contains(&raw.raw_code)
        {
            self.observe_toggle();
            return Ok(());
        }
        if raw.modifiers.has_command() {
            self.clear_history();
            return Ok(());
        }
        // Shift alone may introduce the undo shortcut. Preserve the last edit.
        if matches!(raw.raw_code, 42 | 54) {
            return Ok(());
        }
        let hotkey = self.shortcut() == Some(raw.raw_code);
        if hotkey && raw.kind == EventKind::Repeat {
            return Ok(());
        }
        self.defer_auto_edit();
        if !hotkey && raw.raw_code == F12 {
            // Allow existing desktop bindings to invoke "kbd53 convert".
            self.held.remove(&raw.raw_code);
            self.buffer.reset();
            return Ok(());
        }
        self.refresh_context()?;
        if self.blocked() {
            self.clear_history();
            return Ok(());
        }
        if hotkey {
            let action = if raw.modifiers.contains(ModState::SHIFT) {
                Action::Undo
            } else {
                Action::Word
            };
            self.pending = Some(Pending::new(action, raw.timestamp));
        } else {
            self.undo = None;
            if raw.raw_code == 14
                && raw.kind == EventKind::Press
                && raw.modifiers.is_empty()
                && self.buffer.backspace(raw.timestamp)
            {
                self.sentence_units.pop();
                self.sentence_last_event = Some(raw.timestamp);
                return Ok(());
            }
            if raw.kind == EventKind::Repeat || raw.raw_code == 14 {
                self.clear_history();
                self.buffer.discard_until_space();
                return Ok(());
            }
            let event = decode_raw_event(&self.layouts, self.current_layout, raw);
            let previous_press = self.sentence_last_event;
            self.remember(&event);
            let word = self.buffer.push(&event);
            let mut edit = None;
            if let Some(word) = &word {
                self.statistics.words_seen += 1;
                edit = self.plan_word(word)?;
            }
            if edit.is_none() && event.text == Some(' ') {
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
        if !self.cfg.general.auto {
            return Ok(None);
        }
        let from = find_layout(&self.layouts, word.layout)?;
        let pairs = &self.cfg.layouts.pairs;
        let candidates = self.layouts.iter().filter(|l| {
            pairs.is_empty()
                || pairs.iter().any(|[a, b]| {
                    let matches = |l: &Layout, name: &str| l.code == name || l.display_name == name;
                    (matches(from, a) && matches(l, b)) || (matches(from, b) && matches(l, a))
                })
        });
        match self.detector.decide_in(word, candidates) {
            Decision::Switch {
                from,
                to,
                retype,
                backspaces,
            } => edit::plan_switch(self, from, to, word, &retype, backspaces),
            Decision::Keep => Ok(None),
        }
    }

    fn finish_pending(&mut self) -> Result<(), PlatformError> {
        if self.latest.load(Ordering::Acquire) != self.processed {
            debug!("correction deferred because input continued");
            self.defer_auto_edit();
            return Ok(());
        }
        let Some(Pending { action, when, .. }) = self.pending.take() else {
            return Ok(());
        };
        if when.elapsed() > EDIT_DEADLINE {
            debug!("correction cancelled after deadline");
            return Ok(());
        }
        let result = match action {
            Action::Word => apply_word(self)?,
            Action::Undo => undo(self)?,
            Action::Auto(edit, _) => {
                apply_switch(self, edit)?;
                "auto".into()
            }
        };
        debug!(%result, elapsed_ms = when.elapsed().as_millis(), "correction handled");
        Ok(())
    }

    fn observe_toggle(&mut self) {
        let Some(cur) = self
            .layouts
            .iter()
            .position(|l| l.id == self.current_layout)
        else {
            return;
        };
        let next = self.layouts[(cur + 1) % self.layouts.len()].id;
        self.clear_history();
        self.last_toggle = Some((self.current_layout, Instant::now()));
        sync_layout_context(self, next);
    }

    fn remember(&mut self, key: &KeyEvent) {
        let Some(ch) = key.text.filter(|c| !c.is_control()) else {
            self.sentence_units.clear();
            self.overlap = None;
            self.sentence_last_event = None;
            return;
        };
        if self
            .sentence_last_event
            .is_some_and(|t| key.timestamp.saturating_duration_since(t) > SENTENCE_IDLE)
            || self.sentence_units.len() >= MAX_SENTENCE
        {
            self.sentence_units.clear();
            self.overlap = None;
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
        let (detector, dicts) = build_detector(&cfg, &self.layouts);
        self.clear_history();
        self.buffer = build_buffer(&cfg, &self.layouts);
        self.detector = detector;
        self.dicts = dicts;
        if self.cfg.general.paused != cfg.general.paused {
            self.paused = cfg.general.paused;
        }
        self.cfg = cfg;
        self.publish_controls();
        info!("configuration and dictionaries reloaded");
        Ok(())
    }

    fn handle_ipc(&mut self, req: IpcRequest) {
        self.expire();
        let update_controls = matches!(
            req.kind,
            IpcKind::Hotkey(_) | IpcKind::Auto(_) | IpcKind::Pause | IpcKind::Resume
        );
        let reply = match req.kind {
            IpcKind::Status => {
                let app = self.focus.app.as_ref().map(|app| &app.0);
                let active = self.layout_ctl.current().unwrap_or(self.current_layout);
                let layout = self.layouts.iter().find(|l| l.id == active).map(|l| {
                    if l.display_name.contains('+') {
                        &l.display_name
                    } else {
                        &l.code
                    }
                });
                let stats = &self.statistics;
                IpcResponse::Ok(format!(
                    "paused={} layout={layout:?} app={app:?} events={} words={} switches={} blocked={} auto={} corrections={} hotkey={} can_word={} can_undo={} panel={}",
                    self.paused, stats.events_seen, stats.words_seen, stats.switches_done, self.blocked(), self.cfg.general.auto,
                    stats.corrections, self.cfg.general.hotkey.name(), !self.sentence_units.is_empty(), self.undo.is_some(), self.window.has_panel()
                ))
            }
            IpcKind::Hotkey(key) => {
                match kbd53_config::set_hotkey(self.config_path.as_deref(), key) {
                    Ok(()) => {
                        self.clear_history();
                        self.cfg.general.hotkey = key;
                        IpcResponse::Ok(format!("hotkey={}", key.name()))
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
            IpcKind::Pause | IpcKind::Resume => {
                self.clear_history();
                self.paused = matches!(req.kind, IpcKind::Pause);
                IpcResponse::Ok(if self.paused { "paused" } else { "resumed" }.into())
            }
            IpcKind::Reload => match self.reload() {
                Ok(()) => IpcResponse::Ok("reloaded".into()),
                Err(e) => IpcResponse::Err(format!("reload: {e}")),
            },
            IpcKind::Version => IpcResponse::Ok(self.version.to_string()),
            IpcKind::Layouts => IpcResponse::Ok(
                self.layouts
                    .iter()
                    .map(|l| format!("{}={}", l.id.0, l.display_name))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            IpcKind::Switch(id) => {
                self.clear_history();
                let result = self.refresh_context().and_then(|_| edit::switch(self, id));
                match result {
                    Ok(()) => IpcResponse::Ok("switched".into()),
                    Err(e) => IpcResponse::Err(e.to_string()),
                }
            }
            IpcKind::Quit => IpcResponse::Ok("bye".into()),
            IpcKind::Word | IpcKind::Convert | IpcKind::Undo => {
                let result = match req.kind {
                    IpcKind::Undo => undo(self),
                    IpcKind::Word => apply_word(self),
                    _ => apply_convert(self),
                };
                match result {
                    Ok(msg) => IpcResponse::Ok(msg),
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

fn build_buffer(cfg: &Config, layouts: &[Layout]) -> KeystrokeBuffer {
    let c = &cfg.detection;
    KeystrokeBuffer::new(
        BufferConfig {
            // Count every completed word. The detector applies min_word_len to
            // the actual candidate, including words surrounded by punctuation.
            min_word_len: 1,
            max_word_len: c.max_word_len,
            idle_reset: Duration::from_millis(c.idle_reset_ms),
        },
        KeyRoles::from_layouts(layouts),
    )
}

fn build_detector(cfg: &Config, layouts: &[Layout]) -> (Detector, Dictionaries) {
    let dicts = dictionary::build(
        &cfg.rules.dictionaries,
        layouts,
        &dictionary::default_dirs(),
    );
    (
        Detector::new(dicts.clone(), cfg.detection.min_word_len),
        dicts,
    )
}

fn sync_layout_context(state: &mut OrchState, id: LayoutId) {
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
) -> std::io::Result<()> {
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
        })?;
    Ok(())
}
