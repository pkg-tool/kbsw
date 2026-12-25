//! GNOME owns the active XKB group. IBus observes it, but setting an IBus
//! engine alone does not change Mutter's keyboard map on Wayland.

mod xwayland;

use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use dbus::arg::{ArgType, RefArg};
use dbus::blocking::stdintf::org_freedesktop_dbus::{Properties, RequestNameReply};
use dbus::blocking::SyncConnection;
use dbus::channel::Sender;
use kbd53_core::{Layout, LayoutId};
use kbd53_platform::window::{Focus, Selection, SelectionGesture};
use kbd53_platform::{ActiveAppObserver, AppId, InputInjector, LayoutController, PlatformError};

use super::{language_for_xkb_layout, Desktop};
use crate::ioc::{KEY_LEFTMETA, KEY_SPACE};
use crate::{keymap, window::Session};

const SCHEMA: &str = "org.gnome.desktop.input-sources";
const SHELL: &str = "org.gnome.Shell";
const PATH: &str = "/org/gnome/Shell/Extensions/Kbd53";
const BRIDGE: &str = "org.gnome.Shell.Extensions.Kbd53";
const IBUS: &str = "org.freedesktop.IBus";
// ibus-daemon allocates its fallback context before any client connects.
// It can own the global engine while a read-only document has focus.
const IBUS_FALLBACK_CONTEXT: u64 = 1;
const TIMEOUT: Duration = Duration::from_millis(150);
const BRIDGE_HELP: &str = "enable the kbd53 GNOME extension and restart kbd53d";

struct Shell {
    session: SyncConnection,
    xwayland_ibus: OnceLock<SyncConnection>,
}

pub fn extension_active() -> bool {
    Shell::connect().is_some()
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
                    if let Ok(ibus) = connect_ibus() {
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
    session: Option<Session>,
    primary: Option<xwayland::Primary>,
    retry_primary: Option<Instant>,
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
    fn has_panel(&self) -> bool {
        matches!(self.control, Control::Shell(_))
    }

    fn controls_changed(&mut self, _shortcut: Option<u32>) {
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
            Control::Shortcut { .. } if focus.token == IBUS_FALLBACK_CONTEXT => Ok(None),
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
            Control::Shortcut { ibus, .. } => Ok((
                Focus {
                    token: ibus_context(ibus),
                    ..Focus::default()
                },
                None,
            )),
        }
    }
}

#[derive(Clone)]
enum Control {
    Shell(Arc<Shell>),
    Shortcut {
        ibus: Arc<SyncConnection>,
        keys: Vec<u16>,
    },
}

struct GnomeLayoutController {
    layouts: Vec<Layout>,
    control: Control,
}

/// Inspect the desktop without changing the layout or opening any input device.
pub(super) fn connect() -> Result<Desktop, PlatformError> {
    build(Shell::connect())
}

pub(super) fn with_extension() -> Option<Desktop> {
    build(Some(Shell::connect()?)).ok()
}

fn build(shell: Option<Shell>) -> Result<Desktop, PlatformError> {
    let sources = parse_sources(&gsettings_get(SCHEMA, "sources")?)?;
    let layouts = build_layouts(&sources);
    if layouts.len() < 2 {
        return Err(PlatformError::Unavailable(
            "add at least two usable XKB input sources in GNOME Settings → Keyboard".into(),
        ));
    }
    let toggle_keys = toggle_keycodes_from_options(&gsettings_get(SCHEMA, "xkb-options")?);
    let session = Session::open();
    let (control, method) = if let Some(bridge) = shell {
        (Control::Shell(Arc::new(bridge)), "GNOME Shell")
    } else {
        if session.is_none() {
            return Err(PlatformError::Unavailable(format!(
                "cannot verify active session; {BRIDGE_HELP}"
            )));
        }
        if sources.len() != 2 {
            return Err(PlatformError::Unavailable(format!(
                "multiple or mixed sources; {BRIDGE_HELP}"
            )));
        }
        let bindings = gsettings_get("org.gnome.desktop.wm.keybindings", "switch-input-source")?;
        let keys = shortcut(&toggle_keys, &bindings).ok_or_else(|| {
            PlatformError::Unavailable(format!(
                "no supported GNOME switching shortcut; {BRIDGE_HELP}"
            ))
        })?;
        let ibus = Arc::new(connect_ibus()?);
        (Control::Shortcut { ibus, keys }, "GNOME shortcut + IBus")
    };
    Ok(Desktop {
        window: Box::new(Window {
            control: control.clone(),
            session,
            primary: None,
            retry_primary: None,
        }),
        layout: Box::new(GnomeLayoutController { layouts, control }),
        toggle_keys,
        method,
    })
}

impl LayoutController for GnomeLayoutController {
    fn list(&self) -> Result<Vec<Layout>, PlatformError> {
        Ok(self.layouts.clone())
    }

    fn current(&self) -> Result<LayoutId, PlatformError> {
        let code = match &self.control {
            Control::Shell(shell) => shell.context()?.0,
            Control::Shortcut { ibus, .. } => ibus_source(ibus)?,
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
                if ibus_context(ibus) != window {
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

fn connect_ibus() -> Result<SyncConnection, PlatformError> {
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
    SyncConnection::new_address(addr.trim()).map_err(unavailable)
}

// An IBus client can reuse one context for several fields. Its identity
// supplements key and pointer resets when the Shell bridge isn't available.
fn ibus_context(bus: &SyncConnection) -> u64 {
    let path: Result<dbus::Path<'static>, _> = bus
        .with_proxy(IBUS, "/org/freedesktop/IBus", TIMEOUT)
        .get(IBUS, "CurrentInputContext");
    path.ok()
        .and_then(|path| {
            path.strip_prefix("/org/freedesktop/IBus/InputContext_")?
                .parse()
                .ok()
        })
        .unwrap_or_default()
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

fn toggle_keycodes_from_options(raw: &str) -> Vec<u32> {
    settings_items(raw)
        .filter_map(super::toggle_keycode)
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
        let caps = toggle_keycodes_from_options("['grp:caps_toggle', 'compose:ralt']");
        assert_eq!(shortcut(&caps, "[]"), Some(vec![58]));
        let empty = toggle_keycodes_from_options("['grp:caps_toggle_extra']");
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
