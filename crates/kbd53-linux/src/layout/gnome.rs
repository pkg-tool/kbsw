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
use kbd53_i18n::{tr, tr_format};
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
const BRIDGE_HELP: &str = "enable the kbd53 GNOME extension and restart kbd53d";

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
}

pub fn source_info() -> Result<SourceInfo, PlatformError> {
    let sources = parse_sources(&gsettings_get(SCHEMA, "sources")?)?;
    Ok(SourceInfo {
        total: sources.len(),
        layouts: build_layouts(&sources),
        extension_active: extension_active(),
    })
}

// GLib and Rust use CLOCK_MONOTONIC on Linux. Send absolute microseconds so
// a busy Shell or a delayed D-Bus reply cannot change the matching interval.
fn gesture_times(gesture: SelectionGesture) -> Result<(u64, u64), PlatformError> {
    let now = Instant::now();
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: ts is an initialized, writable clock_gettime output.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } != 0 {
        return Err(PlatformError::io(
            "monotonic clock",
            std::io::Error::last_os_error(),
        ));
    }
    let micros = ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1_000;
    let timestamp = |t| micros.saturating_sub(now.saturating_duration_since(t).as_micros() as u64);
    Ok((timestamp(gesture.start), timestamp(gesture.end)))
}

impl Shell {
    fn connect() -> Option<Self> {
        let shell = Self {
            session: SyncConnection::new_session().ok()?,
            xwayland_ibus: OnceLock::new(),
        };
        shell.context().ok()?;
        Some(shell)
    }

    fn context(&self) -> Result<(String, Focus), PlatformError> {
        let (source, token, app, allowed): (String, u64, String, bool) = self
            .session
            .with_proxy(SHELL, PATH, TIMEOUT)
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
                "GNOME declined the switch, check focus and input sources".into(),
            ));
        }
        Ok(())
    }

    fn selection(
        &self,
        expected: u64,
        gesture: SelectionGesture,
    ) -> Result<Option<Selection>, PlatformError> {
        let (start, end) = gesture_times(gesture)?;
        let (x11, token, text): (bool, u64, String) = self
            .session
            .with_proxy(SHELL, PATH, TIMEOUT)
            .method_call(
                BRIDGE,
                "Selection",
                (expected, start, end, gesture.key.is_none()),
            )
            .map_err(|_| {
                PlatformError::Unavailable("GNOME could not verify the selection".into())
            })?;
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
            return Err(PlatformError::Unavailable("invalid GNOME selection".into()));
        }
        super::atspi::verify(Selection { text, token }, true)
    }
}

fn unavailable(e: dbus::Error) -> PlatformError {
    PlatformError::Unavailable(format!("desktop D-Bus: {e}"))
}

struct Window {
    control: Control,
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
    fn connect_primary(&mut self) {
        self.primary = xwayland::Primary::connect().ok();
        self.retry_primary = self
            .primary
            .is_none()
            .then(|| Instant::now() + Duration::from_secs(5));
    }
}

impl ActiveAppObserver for Window {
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

    fn has_panel(&self) -> bool {
        matches!(self.control, Control::Shell(_))
    }

    fn controls_changed(&mut self, _keys: Shortcuts) {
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
                if let Ok(signal) = dbus::Message::new_signal(PATH, BRIDGE, "Changed") {
                    let _ = shell.session.send(signal);
                }
            }
            Ok(RequestNameReply::PrimaryOwner) => {}
            other => tracing::warn!(?other, "cannot publish panel status"),
        }
    }

    fn case_key_available(&self, code: u32) -> bool {
        let Control::Shell(shell) = &self.control else {
            return false;
        };
        // Older extensions and failed grabs must leave the key to its owner.
        let reply: Result<(u32,), _> =
            shell
                .session
                .with_proxy(SHELL, PATH, TIMEOUT)
                .method_call(BRIDGE, "CaseKey", ());
        matches!(reply, Ok((actual,)) if actual != 0 && actual == code)
    }

    fn on_panel(&self) -> bool {
        let Control::Shell(shell) = &self.control else {
            return false;
        };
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

    fn selection(
        &mut self,
        focus: &Focus,
        gesture: SelectionGesture,
    ) -> Result<Option<Selection>, PlatformError> {
        if focus.restricted || focus.token == 0 || focus.app.as_ref().is_some_and(super::terminal) {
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

    fn context(&mut self) -> Result<(Focus, Option<String>), PlatformError> {
        if let Some(session) = &self.session {
            if !session.active()? {
                return Ok((
                    Focus {
                        restricted: true,
                        ..Focus::default()
                    },
                    None,
                ));
            }
        }
        match &self.control {
            Control::Shell(shell) => shell.context().map(|(source, focus)| (focus, Some(source))),
            Control::Shortcut { ibus, .. } => {
                let token = ibus.token();
                Ok((
                    Focus {
                        token,
                        restricted: token == 0,
                        ..Focus::default()
                    },
                    None,
                ))
            }
        }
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
    let session = Session::open();
    let (control, method) = if let Some(bridge) = shell {
        (Control::Shell(bridge), "GNOME Shell")
    } else {
        if session.is_none() {
            return Err(PlatformError::Unavailable(format!(
                "cannot verify active session; {BRIDGE_HELP}"
            )));
        }
        let bindings = gsettings_get("org.gnome.desktop.wm.keybindings", "switch-input-source")?;
        let keys = shortcut(&toggle_keys, &bindings).ok_or_else(|| {
            PlatformError::Unavailable(format!(
                "no supported GNOME switching shortcut; {BRIDGE_HELP}"
            ))
        })?;
        let ibus = Arc::new(field::InputContext::connect()?);
        (Control::Shortcut { ibus, keys }, "GNOME shortcut + IBus")
    };
    monitor.check()?;
    Ok(Desktop {
        window: Box::new(Window {
            control: control.clone(),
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
            tr(
                "Включите расширение командой kbd53 extension и перезапустите kbd53d.",
                "Run kbd53 extension and restart kbd53d.",
            )
        } else {
            tr(
                "Настройте две поддерживаемые раскладки XKB в параметрах клавиатуры GNOME.",
                "Add two supported XKB layouts in GNOME Settings → Keyboard.",
            )
        };
        return Err(PlatformError::Unavailable(tr_format!(
            "GNOME без расширения требует ровно две раскладки XKB. Всего источников — {total}, доступно XKB — {usable}. IBus не подтверждает переключение на произвольную раскладку. {help}",
            "GNOME without the extension requires exactly two XKB layouts. Found {usable} usable XKB layouts among {total} input sources. IBus alone cannot confirm the selected layout. {help}"
        )));
    }
    if usable < 2 {
        return Err(PlatformError::Unavailable(
            "add at least two usable XKB input sources in GNOME Settings → Keyboard".into(),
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
            Control::Shell(shell) => shell.context()?.0,
            Control::Shortcut { ibus, .. } => ibus_source(&ibus.bus)?,
        };
        self.layouts
            .iter()
            .find(|l| l.display_name == code)
            .map(|l| l.id)
            .ok_or_else(|| {
                PlatformError::Unavailable(
                    "input source is changing or is not a configured XKB layout".into(),
                )
            })
    }

    fn switch_to(
        &mut self,
        id: LayoutId,
        window: u64,
        keyboard: &mut dyn InputInjector,
    ) -> Result<(), PlatformError> {
        let target =
            self.layouts.iter().find(|l| l.id == id).ok_or_else(|| {
                PlatformError::Malformed(format!("unknown input source {}", id.0))
            })?;
        match &self.control {
            Control::Shell(shell) => shell.activate(&target.display_name, window),
            Control::Shortcut { keys, ibus } => {
                if window == 0 || ibus.token() != window {
                    return Err(PlatformError::Unavailable("input context changed".into()));
                }
                if self.current()? == id {
                    // A stale pre-toggle reading must never justify a blind flip.
                    return Err(PlatformError::Unavailable(
                        "IBus and the tracked input source disagree".into(),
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
        .map_err(|e| PlatformError::io("run ibus address", e))?;
    let addr = String::from_utf8_lossy(&address.stdout);
    if !address.status.success() || !addr.trim().starts_with("unix:") || addr.contains(';') {
        return Err(PlatformError::Unavailable(format!(
            "no local IBus connection; {BRIDGE_HELP}"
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
            PlatformError::Unavailable(format!("no active IBus XKB engine; {BRIDGE_HELP}"))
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
        .map_err(|e| PlatformError::io("spawn gsettings get", e))?;
    if !out.status.success() {
        return Err(PlatformError::Unavailable(format!(
            "gsettings get {schema} {key} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    String::from_utf8(out.stdout)
        .map(|s| s.trim().to_string())
        .map_err(|e| PlatformError::Malformed(format!("gsettings stdout not utf-8: {e}")))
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
            PlatformError::Malformed(format!("input-sources sources: not a list: {raw:?}"))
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
        .ok_or_else(|| PlatformError::Malformed(format!("not a tuple: {s:?}")))?;
    let parts: Vec<&str> = inner.splitn(2, ',').collect();
    if parts.len() != 2 {
        return Err(PlatformError::Malformed(format!(
            "tuple needs 2 parts: {s:?}"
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
    Err(PlatformError::Malformed(format!(
        "not a quoted string: {s:?}"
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
