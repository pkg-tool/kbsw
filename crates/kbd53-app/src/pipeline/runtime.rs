//! Start the observers before sampling focus, then own the input thread until shutdown.

use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, select, tick, Receiver, Sender};
use kbd53_config::Config;
use kbd53_core::{Detector, EventKind, Layout, RawKeyEvent};
use kbd53_platform::window::Shortcuts;
use kbd53_platform::{InputSource, PlatformError};
use tracing::{info, warn};

use crate::ipc::{IpcKind, IpcListener, IpcRequest};
use crate::signals::{self, Signal};

use super::{
    build_buffer, build_detector, find_layout, memory, Dependencies, OrchState, RunError, RunStart,
};

enum OrchEvent {
    Key { raw: RawKeyEvent, serial: u64 },
    InputError(PlatformError),
}

/// Run without installing process-wide signal handlers or starting a tray.
pub fn run(deps: Dependencies, cfg: Config) -> Result<(), RunError> {
    run_loop(deps, cfg, crossbeam_channel::never(), false, |_| true)
}

/// Install process-wide signal handlers only in the daemon, never in the client or tests.
pub fn run_daemon(
    deps: Dependencies,
    cfg: Config,
    accepts: impl Fn(&UnixStream) -> bool + Send + 'static,
) -> Result<(), RunError> {
    let (tx, rx) = bounded(8);
    signals::install(tx)?;
    let fallback_indicator = !deps.window.has_panel();
    run_loop(deps, cfg, rx, fallback_indicator, accepts)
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

/// Preparing a session has no IPC or worker side effects. Tests exercise the
/// same focus, keyboard, history and shortcut defaults with in-memory lexicons.
pub(super) struct Prepared {
    pub(super) state: OrchState,
    input: Box<dyn InputSource>,
    socket_path: PathBuf,
    changes: Receiver<(Instant, u64)>,
}

pub(super) fn prepare(
    mut deps: Dependencies,
    cfg: Config,
    load_detector: impl FnOnce(&Config, &[Layout], &[PathBuf]) -> Detector,
) -> Result<Prepared, PlatformError> {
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
    // A round trip through the lock screen can end on exactly the same
    // window. Unlike focus events, even a coalesced wake invalidates it.
    let (wake_session, mut session_changes) = bounded(1);
    let interrupted = Arc::clone(&focus_events);
    if !deps.window.watch_session(Box::new(move || {
        let _ = wake_session.try_send(());
        interrupted.fetch_add(1, Ordering::Release);
    })) {
        session_changes = crossbeam_channel::never();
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
    let detector = load_detector(&cfg, &layouts, &deps.dictionary_dirs);
    let buffer = build_buffer(&cfg, &layouts, current);
    let wait_release = deps.input.reports_releases();
    let state = OrchState {
        paused: cfg.general.paused,
        memory: memory::AppLayouts::new(watching),
        dictionary_dirs: deps.dictionary_dirs,
        cfg,
        layouts,
        focus,
        current_layout: current,
        statistics: Default::default(),
        buffer,
        detector,
        examples: Default::default(),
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
        suggestions: Default::default(),
        caps_interrupted: false,
        sentence_units: Vec::new(),
        run_start: RunStart::Unknown,
        short_floor: 0,
        sentence_last_event: None,
        last_release: None,
        latest,
        focus_events,
        session_changes,
        last_session_change: None,
        processed: 0,
        held: Default::default(),
        input_since: Instant::now(),
        wait_release,
        modifier_tap: None,
        pending: None,
        overlap: None,
        undo: None,
    };
    Ok(Prepared {
        state,
        input: deps.input,
        socket_path: deps.socket_path,
        changes,
    })
}

fn run_loop(
    deps: Dependencies,
    cfg: Config,
    signals: Receiver<Signal>,
    fallback_indicator: bool,
    accepts: impl Fn(&UnixStream) -> bool + Send + 'static,
) -> Result<(), RunError> {
    let Prepared {
        mut state,
        input,
        socket_path,
        changes,
    } = prepare(deps, cfg, build_detector)?;
    let (tx, rx) = bounded(256);
    let (ipc_tx, ipc_rx) = bounded(16);
    let listener = IpcListener::bind(&socket_path)?;
    listener.spawn(ipc_tx, accepts)?;
    state.input_since = Instant::now();
    let input = spawn_input_thread(input, tx, &state.latest)?;
    if fallback_indicator {
        start_indicator(socket_path);
    }
    info!(current = ?state.current_layout, layouts = state.layouts.len(), "ready");
    state.check_memory_support();
    if changes.try_recv().is_ok() {
        state.check_foreground();
    }
    state.publish_controls();
    let result = dispatch(&mut state, rx, ipc_rx, signals, changes);
    // Keep the socket and the session lock until the old input tap is gone.
    // Closing both receivers also unblocks a sender with a full queue.
    state.window.controls_changed(Shortcuts::default());
    drop(state);
    let _ = input.join();
    result
}

fn dispatch(
    state: &mut OrchState,
    rx: Receiver<OrchEvent>,
    ipc_rx: Receiver<IpcRequest>,
    signals: Receiver<Signal>,
    mut changes: Receiver<(Instant, u64)>,
) -> Result<(), RunError> {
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
            recv(state.session_changes) -> event => {
                if event.is_err() {
                    state.session_changes = crossbeam_channel::never();
                }
                state.reset_session();
            },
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
                Err(_) => return Ok(()),
            },
            recv(ipc_rx) -> request => {
                let Ok(request) = request else { return Ok(()) };
                let quit = matches!(request.kind, IpcKind::Quit);
                state.handle_ipc(request);
                if quit { return Ok(()); }
            },
            recv(signals) -> signal => match signal {
                Ok(Signal::Hup) => if let Err(e) = state.reload() {
                    warn!(error = %e, "reload failed");
                },
                Ok(Signal::Term) | Err(_) => return Ok(()),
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
