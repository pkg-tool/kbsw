//! GNOME owns the active XKB group. IBus observes it, but setting an IBus
//! engine alone does not change Mutter's keyboard map on Wayland.

mod field;
mod monitor;
mod xwayland;

use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use dbus::arg::{ArgType, RefArg};
use dbus::blocking::stdintf::org_freedesktop_dbus::{Properties, RequestNameReply};
use dbus::blocking::{Connection, SyncConnection};
use dbus::channel::{BusType, Channel, Sender};
use kbd53_core::{Layout, LayoutId};
use kbd53_i18n::text;
use kbd53_platform::layout::LayoutMemory;
use kbd53_platform::window::{Focus, Selection, SelectionGesture, Shortcuts};
use kbd53_platform::{ActiveAppObserver, AppId, InputInjector, LayoutController, PlatformError};

use super::{language_for_xkb_layout, watch::Watch, Desktop};
use crate::ioc::{KEY_LEFTMETA, KEY_SPACE};
use crate::{keymap, window::Session};

const SCHEMA: &str = "org.gnome.desktop.input-sources";
const SHELL: &str = "org.gnome.Shell";
const PATH: &str = "/org/gnome/Shell/Extensions/Kbd53";
const BRIDGE: &str = "org.gnome.Shell.Extensions.Kbd53";
const IBUS: &str = "org.freedesktop.IBus";
// ibus-daemon allocates its fallback context before any client connects.
// It can own the global engine while a read-only document has focus.
const IBUS_FALLBACK_CONTEXT: u32 = 1;
const TIMEOUT: Duration = Duration::from_millis(150);
// A menu opening can stall the Shell main loop. Only the background
// focus poll and click identification can afford to wait through it.
const PANEL_TIMEOUT: Duration = Duration::from_millis(400);

type LayoutSettings = (Vec<(String, String)>, Vec<String>);

struct Shell {
    session: SyncConnection,
    xwayland_ibus: OnceLock<SyncConnection>,
}

pub fn extension_active() -> bool {
    Shell::connect().is_some()
}

/// Desktop settings for diagnostics, even if the daemon cannot start.
pub struct SourceInfo {
    pub total: usize,
    pub layouts: Vec<Layout>,
    pub extension_active: bool,
    ibus_follows_xkb: bool,
}

impl SourceInfo {
    pub fn needs_extension(&self) -> bool {
        !self.extension_active
            && self.layouts.len() >= 2
            && (self.total != 2 || !self.ibus_follows_xkb)
    }
}

// Older Shell releases select the US IBus engine for *every* XKB source.
// The change to mirror the physical layout reached two stable branches.
fn mirrors_xkb(version: &str) -> bool {
    let mut parts = version.trim().split('.');
    let Some(major) = parts.next().and_then(|v| v.parse::<u32>().ok()) else {
        return false;
    };
    let minor = parts.next().and_then(|v| v.parse::<u32>().ok());
    matches!(
        (major, minor),
        (48, Some(8..)) | (49, Some(3..)) | (50.., _)
    )
}

fn ibus_follows_xkb() -> bool {
    // Query the running Shell. The executable on disk may already have
    // been upgraded since login. This probe never runs in the typing path.
    let Ok(bus) = SyncConnection::new_session() else {
        return false;
    };
    let version: Result<String, _> = bus
        .with_proxy(SHELL, "/org/gnome/Shell", PANEL_TIMEOUT)
        .get(SHELL, "ShellVersion");
    version.is_ok_and(|v| mirrors_xkb(&v))
}

pub fn source_info() -> Result<SourceInfo, PlatformError> {
    let sources = parse_sources(&gsettings_get(SCHEMA, "sources")?)?;
    let extension_active = extension_active();
    Ok(SourceInfo {
        total: sources.len(),
        layouts: build_layouts(&sources),
        extension_active,
        ibus_follows_xkb: !extension_active && sources.len() == 2 && ibus_follows_xkb(),
    })
}

// GLib and Rust use CLOCK_MONOTONIC on Linux. Send absolute microseconds so
// a busy Shell or a delayed D-Bus reply cannot change the matching interval.
fn event_times<const N: usize>(events: [Instant; N]) -> Result<[u64; N], PlatformError> {
    let now = Instant::now();
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: ts is an initialized, writable clock_gettime output.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } != 0 {
        let error = std::io::Error::last_os_error();
        return Err(PlatformError::io(text::input_monotonic_clock(), error));
    }
    let micros = ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1_000;
    Ok(events.map(|t| micros.saturating_sub(now.saturating_duration_since(t).as_micros() as u64)))
}

impl Shell {
    fn connect() -> Option<Self> {
        let shell = Self {
            session: SyncConnection::new_session().ok()?,
            xwayland_ibus: OnceLock::new(),
        };
        shell.context(TIMEOUT).ok()?;
        Some(shell)
    }

    fn context(&self, timeout: Duration) -> Result<(String, Focus), PlatformError> {
        let (source, token, app, allowed): (String, u64, String, bool) = self
            .session
            .with_proxy(SHELL, PATH, timeout)
            .method_call(BRIDGE, "Context", ())
            .map_err(unavailable)?;
        Ok((
            source,
            Focus {
                app: (!app.is_empty()).then_some(AppId(app)),
                token,
                restricted: !allowed,
            },
        ))
    }

    fn layout_settings(&self) -> Result<LayoutSettings, PlatformError> {
        self.session
            .with_proxy(SHELL, PATH, TIMEOUT)
            .method_call(BRIDGE, "LayoutSettings", ())
            .map_err(unavailable)
    }

    fn activate(&self, code: &str, window: u64) -> Result<(), PlatformError> {
        let (accepted,): (bool,) = self
            .session
            .with_proxy(SHELL, PATH, TIMEOUT)
            .method_call(BRIDGE, "Activate", (code, window))
            .map_err(unavailable)?;
        if !accepted {
            return Err(PlatformError::Unavailable(
                text::input_gnome_declined().into(),
            ));
        }
        Ok(())
    }

    fn selection(
        &self,
        expected: u64,
        gesture: SelectionGesture,
    ) -> Result<Option<Selection>, PlatformError> {
        let [start, end] = event_times([gesture.start, gesture.end])?;
        let (x11, token, text): (bool, u64, String) = self
            .session
            .with_proxy(SHELL, PATH, TIMEOUT)
            .method_call(
                BRIDGE,
                "Selection",
                (expected, start, end, gesture.key.is_none()),
            )
            .map_err(|_| PlatformError::Unavailable(text::input_gnome_verify().into()))?;
        if x11 {
            // Xwayland clients bypass Shell's Wayland input method.
            if std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland") {
                if self.xwayland_ibus.get().is_none() {
                    if let Ok(ibus) = ibus_address()
                        .and_then(|addr| SyncConnection::new_address(&addr).map_err(unavailable))
                    {
                        let _ = self.xwayland_ibus.set(ibus);
                    }
                }
                if self
                    .xwayland_ibus
                    .get()
                    .is_some_and(|bus| ibus_context(bus) == IBUS_FALLBACK_CONTEXT)
                {
                    return Ok(None);
                }
            }
            return super::x11::focused_selection(gesture);
        }
        if text.is_empty() && token == 0 {
            return Ok(None);
        }
        if !text.is_empty() && !super::primary::valid_text(&text) {
            return Err(PlatformError::Unavailable(
                text::input_gnome_invalid().into(),
            ));
        }
        super::atspi::verify(Selection { text, token }, true)
    }
}

fn unavailable(e: dbus::Error) -> PlatformError {
    PlatformError::Unavailable(text::platform_dbus(e))
}

struct Window {
    control: Control,
    legacy_ibus: bool,
    focus_watch: Option<Watch>,
    session: Option<Session>,
    primary: Option<xwayland::Primary>,
    retry_primary: Option<Instant>,
}

fn focus_signal(message: &dbus::Message) -> bool {
    // The session bus enforces the sender match on broadcasts. Unicast
    // messages bypass match rules, so don't accept them as notifications.
    message.msg_type() == dbus::MessageType::Signal
        && message.destination().is_none()
        && message.interface().as_deref() == Some(BRIDGE)
        && message.path().as_deref() == Some(PATH)
        && message.member().as_deref() == Some("FocusChanged")
        && message.iter_init().arg_type() == ArgType::Invalid
}

fn subscribe_focus(notify: Box<dyn Fn() + Send + Sync>) -> Option<Watch> {
    // Never consume replies on the Context/Selection connection.
    let mut channel = Channel::get_private(BusType::Session).ok()?;
    channel.set_watch_enabled(true);
    let bus = Connection::from(channel);
    bus.add_match_no_cb(&format!(
        "type='signal',sender='{SHELL}',interface='{BRIDGE}',path='{PATH}',member='FocusChanged'"
    ))
    .ok()?;
    listen(bus, move |message| {
        if focus_signal(&message) {
            notify();
        }
    })
}

fn listen(bus: Connection, received: impl Fn(dbus::Message) + Send + 'static) -> Option<Watch> {
    Watch::start(bus.channel().watch().fd, move || {
        if bus.channel().read_write(Some(Duration::ZERO)).is_err() {
            return false;
        }
        while let Some(message) = bus.channel().pop_message() {
            received(message);
        }
        true
    })
}

impl Window {
    fn read_context(
        &mut self,
        timeout: Duration,
    ) -> Result<(Focus, Option<String>), PlatformError> {
        if let Some(session) = &mut self.session {
            if !session.active()? {
                return Ok((anonymous_focus(0), None));
            }
        }
        match &self.control {
            Control::Shell(shell) => shell
                .context(timeout)
                .map(|(source, focus)| (focus, Some(source))),
            Control::Shortcut { ibus, .. } => Ok((anonymous_focus(ibus.token()), None)),
        }
    }

    fn connect_primary(&mut self) {
        self.primary = xwayland::Primary::connect().ok();
        self.retry_primary = self
            .primary
            .is_none()
            .then(|| Instant::now() + Duration::from_secs(5));
    }
}

impl ActiveAppObserver for Window {
    fn commit_delay(&self) -> Result<Duration, PlatformError> {
        // Shell 46 with IBus can reorder input even in a native GTK
        // Wayland entry. Reuse the startup probe, never query the Shell
        // version while typing.
        if self.legacy_ibus {
            return Ok(super::COMMIT_DELAY);
        }
        let Control::Shell(shell) = &self.control else {
            let client = self.primary.as_ref().and_then(|b| b.client_focused().ok());
            // While reconnecting, an unknown X focus does not rule out
            // an asynchronous client on the local display.
            let x11 = client.unwrap_or_else(|| super::x11::local_display().is_ok());
            return Ok(if x11 {
                super::COMMIT_DELAY
            } else {
                Duration::ZERO
            });
        };
        let result =
            shell
                .session
                .with_proxy(SHELL, PATH, TIMEOUT)
                .method_call(BRIDGE, "ClientIsX11", ());
        client_delay(result)
    }

    fn identifies_apps(&self) -> bool {
        matches!(self.control, Control::Shell(_))
    }

    fn watch_focus(&mut self, notify: Box<dyn Fn() + Send + Sync>) -> bool {
        self.focus_watch = match &self.control {
            Control::Shell(_) => subscribe_focus(notify),
            Control::Shortcut { ibus, .. } => ibus.watch(notify),
        };
        self.focus_watch.is_some()
    }

    fn watch_session(&mut self, notify: Box<dyn Fn() + Send + Sync>) -> bool {
        self.session
            .as_mut()
            .is_some_and(|session| session.watch(notify))
    }

    fn has_panel(&self) -> bool {
        matches!(self.control, Control::Shell(_))
    }

    fn controls_changed(&mut self, keys: Shortcuts) {
        let Control::Shell(shell) = &self.control else {
            // Only the daemon calls this. CLI and settings probes should
            // never start Xwayland or subscribe to selection changes.
            if self.primary.is_none() {
                self.connect_primary();
            }
            return;
        };
        // The name is acquired after the control socket is ready and released
        // by D-Bus even when the daemon crashes. No input data in the signal.
        match shell
            .session
            .request_name("org.kbd53.Daemon", false, false, true)
        {
            Ok(RequestNameReply::AlreadyOwner) => {
                if let Ok(mut signal) = dbus::Message::new_signal(PATH, BRIDGE, "Changed") {
                    // Send the requested bindings to Shell before answering
                    // HOTKEY or RESUME. Its next Bindings reply then reflects
                    // the latest request without waiting for a CLI subprocess.
                    signal.set_destination(Some(SHELL.into()));
                    let _ = shell.session.send(
                        signal
                            .append2(keys.word.unwrap_or_default(), keys.case.unwrap_or_default()),
                    );
                }
            }
            Ok(RequestNameReply::PrimaryOwner) => {}
            other => tracing::warn!(?other, "cannot publish panel status"),
        }
    }

    fn active_shortcuts(&self, requested: Shortcuts) -> Shortcuts {
        let Control::Shell(shell) = &self.control else {
            // With IBus alone the legacy word key is observed via evdev.
            // Only Shell can reserve a separate case key on Wayland.
            return Shortcuts {
                word: requested.word,
                case: None,
            };
        };
        let reply =
            shell
                .session
                .with_proxy(SHELL, PATH, TIMEOUT)
                .method_call(BRIDGE, "Bindings", ());
        shell_bindings(reply, requested)
    }

    fn on_panel(&self, event: Option<Instant>) -> bool {
        let Control::Shell(shell) = &self.control else {
            return false;
        };
        if let Some(event) = event {
            // Opening the menu can block the Shell main loop for a frame
            // or longer. Match the original press, not a later hover.
            let Ok([stamp]) = event_times([event]) else {
                return false;
            };
            let reply: Result<(bool,), _> = shell
                .session
                .with_proxy(SHELL, PATH, PANEL_TIMEOUT)
                .method_call(BRIDGE, "OnPanelAt", (stamp,));
            match reply {
                Ok((inside,)) => return inside,
                // Older extensions can only report the current pointer.
                Err(e)
                    if e.name() == Some("org.freedesktop.DBus.Error.UnknownMethod")
                        && event.elapsed() < Duration::from_millis(50) => {}
                Err(_) => return false,
            }
        }
        let reply: Result<(bool,), _> =
            shell
                .session
                .with_proxy(SHELL, PATH, TIMEOUT)
                .method_call(BRIDGE, "OnPanel", ());
        matches!(reply, Ok((true,)))
    }

    fn focus(&mut self) -> Result<Focus, PlatformError> {
        if self.primary.as_mut().is_some_and(|p| p.drain().is_err())
            || self
                .retry_primary
                .is_some_and(|when| Instant::now() >= when)
        {
            self.connect_primary();
        }
        self.context().map(|(focus, _)| focus)
    }

    fn typing_matches(
        &mut self,
        focus: &Focus,
        length: usize,
        minimum: usize,
        from_start: bool,
        last_press: Instant,
    ) -> Result<Option<bool>, PlatformError> {
        let Control::Shell(shell) = &self.control else {
            return Ok(None);
        };
        let [when] = event_times([last_press])?;
        let reply: Result<(bool, bool), _> =
            shell.session.with_proxy(SHELL, PATH, TIMEOUT).method_call(
                BRIDGE,
                "TypingMatches",
                (focus.token, length as u32, minimum as u32, from_start, when),
            );
        match reply {
            Ok((available, matched)) => Ok(available.then_some(matched)),
            // Older extensions offer only focus and layout information.
            Err(e) if e.name() == Some("org.freedesktop.DBus.Error.UnknownMethod") => Ok(None),
            Err(_) => Err(PlatformError::Unavailable(
                text::input_gnome_verify().into(),
            )),
        }
    }

    fn selection(
        &mut self,
        focus: &Focus,
        gesture: SelectionGesture,
    ) -> Result<Option<Selection>, PlatformError> {
        if focus.restricted
            || focus.token == 0
            || focus.app.as_ref().is_some_and(AppId::is_terminal)
        {
            return Ok(None);
        }
        match &self.control {
            Control::Shell(shell) => shell.selection(focus.token, gesture),
            Control::Shortcut { .. } if field::fallback(focus.token) => Ok(None),
            Control::Shortcut { .. } => match &mut self.primary {
                Some(primary) => primary.selection(gesture),
                None => Ok(None),
            },
        }
    }

    fn idle_focus(&mut self) -> Result<Focus, PlatformError> {
        match &self.control {
            Control::Shell(_) => self.read_context(PANEL_TIMEOUT).map(|(focus, _)| focus),
            Control::Shortcut { .. } => self.focus(),
        }
    }

    fn context(&mut self) -> Result<(Focus, Option<String>), PlatformError> {
        self.read_context(TIMEOUT)
    }
}

// A locked session or an absent IBus context has no usable focus token.
fn anonymous_focus(token: u64) -> Focus {
    Focus {
        app: None,
        token,
        restricted: token == 0,
    }
}

fn client_delay(reply: Result<(bool,), dbus::Error>) -> Result<Duration, PlatformError> {
    match reply {
        Ok((true,)) => Ok(super::COMMIT_DELAY),
        Ok((false,)) => Ok(Duration::ZERO),
        // Until the next login Shell can still run an older companion.
        Err(e) if e.name() == Some("org.freedesktop.DBus.Error.UnknownMethod") => {
            Ok(super::COMMIT_DELAY)
        }
        Err(e) => Err(unavailable(e)),
    }
}

fn shell_bindings(reply: Result<(u32, u32), dbus::Error>, requested: Shortcuts) -> Shortcuts {
    match reply {
        Ok((word, case)) => Shortcuts {
            word: (word != 0).then_some(word),
            case: (case != 0).then_some(case),
        },
        // Shell can keep the 9.3 extension in memory until the next login.
        // It already handles the word key, but has no case binding.
        Err(e) if e.name() == Some("org.freedesktop.DBus.Error.UnknownMethod") => Shortcuts {
            word: requested.word,
            case: None,
        },
        Err(_) => Shortcuts::default(),
    }
}

#[derive(Clone)]
enum Control {
    Shell(Arc<Shell>),
    Shortcut {
        ibus: Arc<field::InputContext>,
        keys: Vec<u16>,
    },
}

struct GnomeLayoutController {
    layouts: Vec<Layout>,
    control: Control,
    monitor: monitor::Monitor,
}

/// Inspect the desktop without changing the layout or opening any input device.
pub(super) fn connect() -> Result<Desktop, PlatformError> {
    build(Shell::connect())
}

pub(super) fn with_extension() -> Option<Desktop> {
    build(Some(Shell::connect()?)).ok()
}

fn build(shell: Option<Shell>) -> Result<Desktop, PlatformError> {
    let shell = shell.map(Arc::new);
    let (monitor, (sources, options)) = monitor::Monitor::start(shell.as_ref())?;
    let layouts = build_layouts(&sources);
    validate_sources(sources.len(), layouts.len(), shell.is_some())?;
    let toggle_keys = toggle_keycodes_from_options(&options);
    let session = Session::open()?;
    let legacy_ibus = !ibus_follows_xkb();
    let (control, method) = if let Some(bridge) = shell {
        (Control::Shell(bridge), "GNOME Shell")
    } else {
        if legacy_ibus {
            return Err(PlatformError::Unavailable(
                text::gnome_unknown_version().into(),
            ));
        }
        if session.is_none() {
            return Err(PlatformError::Unavailable(text::platform_gnome_session(
                text::gnome_restart_command(),
            )));
        }
        let bindings = gsettings_get("org.gnome.desktop.wm.keybindings", "switch-input-source")?;
        let keys = shortcut(&toggle_keys, &bindings).ok_or_else(|| {
            PlatformError::Unavailable(text::platform_gnome_shortcut(text::gnome_restart_command()))
        })?;
        let ibus = Arc::new(field::InputContext::connect()?);
        (Control::Shortcut { ibus, keys }, "GNOME shortcut + IBus")
    };
    monitor.check()?;
    Ok(Desktop {
        session: session
            .as_ref()
            .map(Session::access)
            .unwrap_or_else(crate::SessionAccess::unmanaged),
        window: Box::new(Window {
            control: control.clone(),
            legacy_ibus,
            focus_watch: None,
            session,
            primary: None,
            retry_primary: None,
        }),
        layout: Box::new(GnomeLayoutController {
            layouts,
            control,
            monitor,
        }),
        toggle_keys,
        method,
    })
}

fn validate_sources(total: usize, usable: usize, extension: bool) -> Result<(), PlatformError> {
    if !extension && (total != 2 || usable != 2) {
        let help = if usable >= 2 {
            text::gnome_restart_command()
        } else {
            text::gnome_add_supported()
        };
        return Err(PlatformError::Unavailable(
            text::gnome_extension_requirement(help, total, usable),
        ));
    }
    if usable < 2 {
        return Err(PlatformError::Unavailable(
            text::gnome_two_layouts().trim().into(),
        ));
    }
    Ok(())
}

impl LayoutController for GnomeLayoutController {
    fn list(&self) -> Result<Vec<Layout>, PlatformError> {
        Ok(self.layouts.clone())
    }

    fn check_layouts(&self) -> Result<(), PlatformError> {
        self.monitor.check()
    }

    fn confirmation_window(&self) -> Duration {
        // IBus can name the target while Mutter is still delivering keys
        // in the previous group. Observe it across a frame before editing.
        match self.control {
            Control::Shortcut { .. } => Duration::from_millis(17),
            Control::Shell(_) => Duration::ZERO,
        }
    }

    fn layout_memory(&self) -> LayoutMemory {
        let Control::Shell(shell) = &self.control else {
            return LayoutMemory::Unavailable;
        };
        let result: Result<(String,), _> = shell
            .session
            .with_proxy(SHELL, PATH, TIMEOUT)
            .method_call(BRIDGE, "LayoutMemory", ());
        match result {
            Ok((mode,)) if mode == "available" => LayoutMemory::Available,
            Ok((mode,)) if mode == "system" => LayoutMemory::SystemManaged,
            // Older extensions cannot reject an activation after user input.
            _ => LayoutMemory::Unavailable,
        }
    }

    fn restore_layout(
        &mut self,
        window: u64,
        expected: &str,
        target: &str,
    ) -> Result<bool, PlatformError> {
        let Control::Shell(shell) = &self.control else {
            return Ok(false);
        };
        if window == 0 || !can_restore(&self.layouts, expected, target) {
            return Ok(false);
        }
        // The caller already checked the maps before its final input check.
        // Go straight to Shell, which verifies the focus interval and source
        // at activation. Never fall back to Activate or a keyboard shortcut.
        let (accepted,): (bool,) = shell
            .session
            .with_proxy(SHELL, PATH, TIMEOUT)
            .method_call(BRIDGE, "Restore", (window, expected, target))
            .map_err(unavailable)?;
        Ok(accepted)
    }

    fn current(&self) -> Result<LayoutId, PlatformError> {
        let code = match &self.control {
            Control::Shell(shell) => shell.context(TIMEOUT)?.0,
            Control::Shortcut { ibus, .. } => ibus_source(&ibus.bus)?,
        };
        self.layouts
            .iter()
            .find(|l| l.display_name == code)
            .map(|l| l.id)
            .ok_or_else(|| PlatformError::Unavailable(text::platform_gnome_source().into()))
    }

    fn switch_to(
        &mut self,
        id: LayoutId,
        window: u64,
        keyboard: &mut dyn InputInjector,
    ) -> Result<(), PlatformError> {
        let target = self
            .layouts
            .iter()
            .find(|l| l.id == id)
            .ok_or_else(|| PlatformError::Malformed(text::input_unknown_source(id.0)))?;
        match &self.control {
            Control::Shell(shell) => shell.activate(&target.display_name, window),
            Control::Shortcut { keys, ibus } => {
                if window == 0 || ibus.token() != window {
                    return Err(PlatformError::Unavailable(
                        text::input_context_changed().into(),
                    ));
                }
                if self.current()? == id {
                    // A stale pre-toggle reading must never justify a blind flip.
                    return Err(PlatformError::Unavailable(
                        text::input_ibus_mismatch().into(),
                    ));
                }
                keyboard.shortcut(keys)
            }
        }
    }
}

fn can_restore(layouts: &[Layout], expected: &str, target: &str) -> bool {
    expected != target
        && [expected, target].into_iter().all(|id| {
            layouts
                .iter()
                .filter(|layout| layout.display_name == id)
                .count()
                == 1
        })
}

fn ibus_address() -> Result<String, PlatformError> {
    let address = Command::new("ibus")
        .arg("address")
        .output()
        .map_err(|e| PlatformError::io(text::platform_run_ibus(), e))?;
    let addr = String::from_utf8_lossy(&address.stdout);
    if !address.status.success() || !addr.trim().starts_with("unix:") || addr.contains(';') {
        return Err(PlatformError::Unavailable(text::platform_ibus_connection(
            text::gnome_restart_command(),
        )));
    }
    Ok(addr.trim().to_owned())
}

// An IBus client can reuse one context for several fields. Its identity
// supplements key and pointer resets when the Shell bridge isn't available.
fn ibus_context(bus: &SyncConnection) -> u32 {
    let path: Result<dbus::Path<'static>, _> = bus
        .with_proxy(IBUS, "/org/freedesktop/IBus", TIMEOUT)
        .get(IBUS, "CurrentInputContext");
    path.ok().as_deref().and_then(field::id).unwrap_or_default()
}

fn ibus_source(bus: &SyncConnection) -> Result<String, PlatformError> {
    // org.freedesktop.IBus.GlobalEngine is a variant containing a serialized
    // IBusEngineDesc (type name, attachments, engine name, ...).
    let value: Box<dyn RefArg> = bus
        .with_proxy(IBUS, "/org/freedesktop/IBus", TIMEOUT)
        .get(IBUS, "GlobalEngine")
        .map_err(unavailable)?;
    let desc = if value.arg_type() == ArgType::Variant {
        value.as_iter().and_then(|mut items| items.next())
    } else {
        Some(&*value)
    };
    desc.and_then(RefArg::as_iter)
        .and_then(|mut items| items.nth(2))
        .and_then(RefArg::as_str)
        .and_then(xkb_code_from_engine)
        .ok_or_else(|| {
            PlatformError::Unavailable(text::platform_ibus_engine(text::gnome_restart_command()))
        })
}

fn shortcut(toggles: &[u32], bindings: &str) -> Option<Vec<u16>> {
    if let Some(&key) = toggles.first() {
        return Some(vec![key as u16]);
    }
    settings_items(bindings)
        .any(|s| s.eq_ignore_ascii_case("<Super>space"))
        .then_some(vec![KEY_LEFTMETA, KEY_SPACE])
}

fn settings_items(raw: &str) -> impl Iterator<Item = &str> {
    raw.split(['\'', '"']).skip(1).step_by(2)
}

fn toggle_keycodes_from_options(options: &[String]) -> Vec<u32> {
    options
        .iter()
        .filter_map(|option| super::toggle_keycode(option))
        .collect()
}

fn xkb_code_from_engine(engine: &str) -> Option<String> {
    let mut parts = engine.split(':');
    if parts.next()? != "xkb" {
        return None;
    }
    let layout = parts.next()?;
    if layout.is_empty() {
        return None;
    }
    let variant = parts.next().unwrap_or("");
    Some(if variant.is_empty() {
        layout.to_string()
    } else {
        format!("{layout}+{variant}")
    })
}

fn gsettings_get(schema: &str, key: &str) -> Result<String, PlatformError> {
    let exe = if std::path::Path::new("/usr/bin/gsettings").is_file() {
        "/usr/bin/gsettings"
    } else {
        "gsettings"
    };
    let out = Command::new(exe)
        .args(["get", schema, key])
        .output()
        .map_err(|e| PlatformError::io(text::platform_run_gsettings(), e))?;
    if !out.status.success() {
        return Err(PlatformError::Unavailable(text::platform_gsettings_failed(
            String::from_utf8_lossy(&out.stderr),
            key,
            schema,
        )));
    }
    String::from_utf8(out.stdout)
        .map(|s| s.trim().to_string())
        .map_err(|e| PlatformError::Malformed(text::platform_gsettings_utf8(e)))
}

/// Parse the result of `gsettings get ... sources`.
///
/// Expected format: `[('xkb', 'us'), ('xkb', 'ru'), ('ibus', 'mozc-jp')]`.
/// Returns an array of `(type, code)` pairs.
fn parse_sources(raw: &str) -> Result<Vec<(String, String)>, PlatformError> {
    let trimmed = raw.trim().trim_start_matches("@a(ss) ");
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .ok_or_else(|| {
            PlatformError::Malformed(text::platform_sources_list(format_args!("{raw:?}")))
        })?;

    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for ch in inner.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
                if depth == 0 {
                    out.push(parse_tuple(current.trim())?);
                    current.clear();
                }
            }
            ',' if depth == 0 => {
                // separator between top-level tuples
            }
            _ => current.push(ch),
        }
    }
    Ok(out)
}

fn parse_tuple(s: &str) -> Result<(String, String), PlatformError> {
    // Expect `('type', 'code')`.
    let inner = s
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .ok_or_else(|| {
            PlatformError::Malformed(text::platform_sources_tuple(format_args!("{s:?}")))
        })?;
    let parts: Vec<&str> = inner.splitn(2, ',').collect();
    if parts.len() != 2 {
        return Err(PlatformError::Malformed(text::platform_sources_pair(
            format_args!("{s:?}"),
        )));
    }
    let ty = unquote(parts[0].trim())?;
    let code = unquote(parts[1].trim())?;
    Ok((ty, code))
}

fn unquote(s: &str) -> Result<String, PlatformError> {
    let s = s.trim();
    if let Some(stripped) = s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return Ok(stripped.to_string());
    }
    if let Some(stripped) = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return Ok(stripped.to_string());
    }
    Err(PlatformError::Malformed(text::platform_sources_quotes(
        format_args!("{s:?}"),
    )))
}

fn build_layouts(sources: &[(String, String)]) -> Vec<Layout> {
    let mut out = Vec::with_capacity(sources.len());
    for (idx, (ty, code)) in sources.iter().enumerate() {
        let id = LayoutId(idx as u32);
        // We only handle xkb sources here; ibus has its own story and
        // is deferred.
        if ty != "xkb" {
            tracing::debug!(ty, code, idx, "non-xkb input source, skipped");
            continue;
        }
        // Full descriptor goes to keymap (it splits internally), the
        // base goes into `Layout.code`. The language is derived from
        // the base — keyboards differ per country, but `us` and `gb`
        // both type `en` so dictionaries and user-visible language
        // names line up.
        let base = code.split('+').next().unwrap_or(code);
        let map = match keymap::build_for_code(code) {
            Ok(map) => map,
            Err(error) => {
                tracing::warn!(code, %error, "skipping input source");
                continue;
            }
        };
        out.push(Layout {
            id,
            code: base.to_string(),
            language: language_for_xkb_layout(base).to_string(),
            display_name: code.clone(),
            map,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anonymous_focus_requires_a_live_context_and_retains_its_revision() {
        let absent = anonymous_focus(0);
        assert!(absent.restricted && absent.app.is_none());
        let token = (3 << 32) + 4;
        let field = anonymous_focus(token);
        assert!(!field.restricted && field.app.is_none());
        assert_eq!(field.token, token);
    }

    #[test]
    fn xwayland_and_old_companions_need_time_for_pending_keys() {
        let failure = |name| client_delay(Err(dbus::Error::new_custom(name, "test")));
        let delay = client_delay(Ok((true,))).unwrap();
        assert_eq!(delay, Duration::from_millis(50));
        assert_eq!(client_delay(Ok((false,))).unwrap(), Duration::ZERO);
        assert_eq!(
            failure("org.freedesktop.DBus.Error.UnknownMethod").unwrap(),
            delay
        );
        assert!(failure("org.freedesktop.DBus.Error.NoReply").is_err());
    }

    #[test]
    fn only_a_legacy_extension_can_omit_the_bindings_method() {
        let wanted = Shortcuts {
            word: Some(88),
            case: Some(119),
        };
        let word_only = Shortcuts {
            word: Some(88),
            case: None,
        };
        let none = Shortcuts::default();
        let failure = |name| shell_bindings(Err(dbus::Error::new_custom(name, "test")), wanted);
        assert_eq!(shell_bindings(Ok((88, 119)), wanted), wanted);
        assert_eq!(shell_bindings(Ok((88, 0)), wanted), word_only);
        assert_eq!(shell_bindings(Ok((0, 0)), wanted), none);
        assert_eq!(
            failure("org.freedesktop.DBus.Error.UnknownMethod"),
            word_only
        );
        assert_eq!(failure("org.freedesktop.DBus.Error.NoReply"), none);
    }

    #[test]
    fn focus_wake_accepts_only_empty_bridge_broadcasts() {
        let signal = || dbus::Message::new_signal(PATH, BRIDGE, "FocusChanged").unwrap();
        assert!(focus_signal(&signal()));
        assert!(!focus_signal(&signal().append1(42u32)));
        let mut unicast = signal();
        unicast.set_destination(Some(":1.23".into()));
        assert!(!focus_signal(&unicast));
        for (path, interface, member) in [
            (PATH, BRIDGE, "Changed"),
            (PATH, SHELL, "FocusChanged"),
            ("/", BRIDGE, "FocusChanged"),
        ] {
            let other = dbus::Message::new_signal(path, interface, member).unwrap();
            assert!(!focus_signal(&other));
        }
    }

    #[test]
    fn parses_two_xkb_sources() {
        let raw = "[('xkb', 'us'), ('xkb', 'ru')]";
        let v = parse_sources(raw).unwrap();
        assert_eq!(
            v,
            vec![("xkb".into(), "us".into()), ("xkb".into(), "ru".into())]
        );
    }

    #[test]
    fn parses_mixed_sources() {
        let raw = "[('xkb', 'us+intl'), ('ibus', 'mozc-jp')]";
        let v = parse_sources(raw).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], ("xkb".into(), "us+intl".into()));
    }

    #[test]
    fn ibus_must_report_the_layout_for_this_shell_release() {
        for version in [
            "",
            "unknown",
            "46.10",
            "47.9",
            "48.0",
            "48.7",
            "49.0",
            "49.2",
            "49",
            "49.beta",
            "GNOME Shell 50.1",
        ] {
            assert!(!mirrors_xkb(version), "{version}");
        }
        for version in ["48.8", "48.10", "49.3", "49.5", "50.0", "50.1", "51.0.1"] {
            assert!(mirrors_xkb(version), "{version}");
        }
    }

    #[test]
    fn offer_extension_only_when_it_can_make_correction_available() {
        let sources = parse_sources("[('xkb','us'),('xkb','ru+mac')]").unwrap();
        let mut info = SourceInfo {
            layouts: build_layouts(&sources),
            total: 2,
            extension_active: false,
            ibus_follows_xkb: true,
        };
        assert!(!info.needs_extension());
        info.total = 3;
        assert!(info.needs_extension());
        info.total = 2;
        info.ibus_follows_xkb = false;
        assert!(info.needs_extension());
        info.extension_active = true;
        assert!(!info.needs_extension());
        info.extension_active = false;
        info.layouts.truncate(1);
        assert!(!info.needs_extension());
    }

    #[test]
    fn only_a_pair_of_usable_xkb_sources_can_use_ibus() {
        validate_sources(2, 2, false).unwrap();
        for (total, usable) in [(1, 1), (2, 1), (3, 2), (3, 3), (4, 4)] {
            let error = validate_sources(total, usable, false)
                .unwrap_err()
                .to_string();
            assert!(error.contains(&total.to_string()));
            assert!(error.contains("IBus"));
            if usable >= 2 {
                assert!(error.contains("kbd53 extension"));
                validate_sources(total, usable, true).unwrap();
            } else {
                assert!(validate_sources(total, usable, true).is_err());
            }
        }
    }

    #[test]
    fn extension_preserves_source_order_variants_and_gaps() {
        let sources = parse_sources(
            "[('xkb','us'),('ibus','mozc-jp'),('xkb','ru+mac'),('xkb','de'),('xkb','ru')]",
        )
        .unwrap();
        let layouts = build_layouts(&sources);
        assert_eq!(
            layouts
                .iter()
                .map(|l| (l.id.0, l.display_name.as_str()))
                .collect::<Vec<_>>(),
            [(0, "us"), (2, "ru+mac"), (3, "de"), (4, "ru")]
        );
    }

    #[test]
    fn restore_needs_two_distinct_unambiguous_full_source_ids() {
        let sources = parse_sources("[('xkb','us'),('xkb','ru+mac'),('xkb','de')]").unwrap();
        let mut layouts = build_layouts(&sources);
        assert!(can_restore(&layouts, "us", "ru+mac"));
        assert!(can_restore(&layouts, "ru+mac", "de"));
        assert!(!can_restore(&layouts, "us", "us"));
        assert!(!can_restore(&layouts, "us", "ru"));
        assert!(!can_restore(&layouts, "ru", "us"));
        layouts.push(layouts[1].clone());
        assert!(!can_restore(&layouts, "us", "ru+mac"));
        assert!(!can_restore(&layouts, "ru+mac", "de"));
    }

    #[test]
    fn engine_name_maps_to_source_code() {
        assert_eq!(xkb_code_from_engine("xkb:us::eng").as_deref(), Some("us"));
        assert_eq!(
            xkb_code_from_engine("xkb:ru:mac:rus").as_deref(),
            Some("ru+mac")
        );
        assert_eq!(
            xkb_code_from_engine("xkb:de:nodeadkeys:ger").as_deref(),
            Some("de+nodeadkeys")
        );
    }

    #[test]
    fn engine_name_rejects_non_xkb() {
        assert_eq!(xkb_code_from_engine("mozc-jp"), None);
        assert_eq!(xkb_code_from_engine("ibus:mozc"), None);
        assert_eq!(xkb_code_from_engine(""), None);
        assert_eq!(xkb_code_from_engine("xkb:"), None);
    }

    #[test]
    fn only_a_configured_shortcut_can_be_sent() {
        let caps = toggle_keycodes_from_options(&["grp:caps_toggle".into(), "compose:ralt".into()]);
        assert_eq!(shortcut(&caps, "[]"), Some(vec![58]));
        let empty = toggle_keycodes_from_options(&["grp:caps_toggle_extra".into()]);
        assert_eq!(
            shortcut(&empty, "['<Super>space', 'XF86Keyboard']"),
            Some(vec![125, 57])
        );
        assert_eq!(shortcut(&empty, "['<Shift><Super>space']"), None);
    }

    #[test]
    fn build_drops_unknown_keymaps() {
        // `kbd53nonexistent` matches no XKB symbols file and no
        // hardcoded fallback, so it must be skipped. `us` and `ru`
        // resolve through XKB or through the fallback.
        let v = build_layouts(&[
            ("xkb".into(), "us".into()),
            ("xkb".into(), "kbd53nonexistent".into()),
            ("xkb".into(), "ru".into()),
        ]);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].code, "us");
        assert_eq!(v[1].code, "ru");
    }
}
