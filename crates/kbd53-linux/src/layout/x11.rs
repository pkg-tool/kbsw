//! Native X11 keyboard groups and input focus. An Xwayland server only
//! mirrors the compositor's keymap and cannot select the desktop layout.

mod selection;

use std::sync::Arc;

use kbd53_core::{Layout, LayoutId};
use kbd53_platform::window::{Focus, Selection, SelectionGesture};
use kbd53_platform::{ActiveAppObserver, AppId, InputInjector, LayoutController, PlatformError};
use x11rb::connection::Connection as _;
use x11rb::cookie::Cookie;
use x11rb::errors::ConnectionError;
use x11rb::protocol::xkb::{ConnectionExt as _, Group, ID};
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, GrabMode, ModMask, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::x11_utils::TryParse;

use super::{language_for_xkb_layout, toggle_keycode, Desktop};
use crate::{keymap, window::Session};

struct Display {
    conn: RustConnection,
    root: Window,
    rules_atom: Atom,
}

struct Controller {
    display: Arc<Display>,
    rules: Vec<u8>,
    layouts: Vec<Layout>,
}

struct Observer {
    display: Arc<Display>,
    session: Session,
    shortcut: Option<u8>,
}

pub(super) fn unavailable(error: impl std::fmt::Display) -> PlatformError {
    PlatformError::Unavailable(format!("X11: {error}"))
}

pub(super) fn reply<T: TryParse>(
    request: Result<Cookie<'_, RustConnection, T>, ConnectionError>,
) -> Result<T, PlatformError> {
    request.map_err(unavailable)?.reply().map_err(unavailable)
}

pub(super) fn local_display() -> Result<String, PlatformError> {
    let display = std::env::var("DISPLAY").map_err(unavailable)?;
    if !display.starts_with(':') && !display.starts_with("unix:") && !display.starts_with("unix/:")
    {
        return Err(PlatformError::Unsupported(
            "a local X11 display is required".into(),
        ));
    }
    Ok(display)
}

pub(super) fn local_connection(display: &str) -> Result<(RustConnection, Window), PlatformError> {
    let (conn, screen) = RustConnection::connect(Some(display)).map_err(unavailable)?;
    if !reply(conn.xkb_use_extension(1, 0))?.supported {
        return Err(PlatformError::Unsupported("XKB 1.0 is required".into()));
    }
    let root = conn
        .setup()
        .roots
        .get(screen)
        .ok_or_else(|| unavailable("unknown screen"))?
        .root;
    Ok((conn, root))
}

pub(super) fn caps_locked(conn: &RustConnection) -> Result<bool, PlatformError> {
    let state = reply(conn.xkb_get_state(ID::USE_CORE_KBD.into()))?;
    Ok(state.locked_mods & ModMask::LOCK != ModMask::default())
}

/// Shell identified a focused X11 client. Xwayland cannot switch its
/// layout, but XGetInputFocus and the client's PRIMARY still work.
pub(super) fn focused_selection(
    gesture: SelectionGesture,
) -> Result<Option<Selection>, PlatformError> {
    let (conn, root) = local_connection(&local_display()?)?;
    let window = reply(conn.get_input_focus())?.focus;
    if window <= 1 || window == root {
        return Ok(None);
    }
    selection::primary(&conn, root, window, gesture)
}

/// Read the native XKB setup without changing focus, groups or modifiers.
pub(super) fn connect() -> Result<Desktop, PlatformError> {
    let (conn, root) = local_connection(&local_display()?)?;
    if reply(conn.query_extension(b"XWAYLAND"))?.present {
        return Err(PlatformError::Unsupported(
            "Xwayland cannot switch native input sources".into(),
        ));
    }
    let rules_atom = reply(conn.intern_atom(true, b"_XKB_RULES_NAMES"))?.atom;
    if rules_atom == x11rb::NONE {
        return Err(unavailable("the server does not publish _XKB_RULES_NAMES"));
    }
    let display = Arc::new(Display {
        conn,
        root,
        rules_atom,
    });
    let rules = display.rules()?;
    let (layouts, toggle_keys) = parse_rules(&rules)?;
    let controls = reply(display.conn.xkb_get_controls(ID::USE_CORE_KBD.into()))?;
    if layouts.len() < 2 || layouts.len() != usize::from(controls.num_groups) {
        return Err(unavailable(
            "configure two to four XKB groups matching _XKB_RULES_NAMES",
        ));
    }
    let session = Session::open()
        .ok_or_else(|| unavailable("cannot verify the active session with logind"))?;
    Ok(Desktop {
        layout: Box::new(Controller {
            display: Arc::clone(&display),
            rules,
            layouts,
        }),
        window: Box::new(Observer {
            display,
            session,
            shortcut: None,
        }),
        toggle_keys,
        method: "X11 XKB",
    })
}

impl Display {
    fn reserve_key(&self, key: u8) -> Result<(), PlatformError> {
        // Caps Lock and Num Lock must not disable correction or undo.
        for locks in [
            ModMask::default(),
            ModMask::LOCK,
            ModMask::M2,
            ModMask::LOCK | ModMask::M2,
        ] {
            for mask in [locks, locks | ModMask::SHIFT] {
                self.conn
                    .grab_key(
                        false,
                        self.root,
                        mask,
                        key,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                    )
                    .map_err(unavailable)?
                    .check()
                    .map_err(unavailable)?;
            }
        }
        Ok(())
    }

    fn release_key(&self, key: u8) -> Result<(), PlatformError> {
        self.conn
            .ungrab_key(key, self.root, ModMask::ANY)
            .map_err(unavailable)?
            .check()
            .map_err(unavailable)
    }

    fn string_property(
        &self,
        window: Window,
        atom: Atom,
    ) -> Result<Option<Vec<u8>>, PlatformError> {
        let value = reply(
            self.conn
                .get_property(false, window, atom, AtomEnum::STRING, 0, 1024),
        )?;
        if value.type_ == x11rb::NONE {
            return Ok(None);
        }
        if value.format != 8 || value.bytes_after != 0 || value.type_ != u32::from(AtomEnum::STRING)
        {
            return Err(unavailable("malformed or truncated X11 property"));
        }
        Ok(Some(value.value))
    }

    fn rules(&self) -> Result<Vec<u8>, PlatformError> {
        self.string_property(self.root, self.rules_atom)?
            .ok_or_else(|| unavailable("missing _XKB_RULES_NAMES"))
    }

    fn focused_window(&self) -> Result<Option<Window>, PlatformError> {
        let id = reply(self.conn.get_input_focus())?.focus;
        // None (0), PointerRoot (1) and the root itself do not identify
        // an editable client window.
        Ok((id > 1 && id != self.root).then_some(id))
    }

    fn app_id(&self, mut window: Window) -> Result<Option<AppId>, PlatformError> {
        // A widget can hold keyboard focus while WM_CLASS lives on its
        // top-level parent. Keep the widget's XID as the caret token.
        for _ in 0..16 {
            if let Some(value) = self.string_property(window, AtomEnum::WM_CLASS.into())? {
                return Ok(wm_class(&value));
            }
            let tree = reply(self.conn.query_tree(window))?;
            if tree.parent == x11rb::NONE || tree.parent == tree.root {
                break;
            }
            window = tree.parent;
        }
        Ok(None)
    }
}

impl ActiveAppObserver for Observer {
    fn selection(
        &mut self,
        focus: &Focus,
        gesture: SelectionGesture,
    ) -> Result<Option<Selection>, PlatformError> {
        if focus.restricted || focus.app.as_ref().is_none_or(super::terminal) {
            return Ok(None);
        }
        if self.focus()? != *focus {
            return Err(unavailable("keyboard focus changed"));
        }
        let selected = selection::primary(
            &self.display.conn,
            self.display.root,
            focus.token as Window,
            gesture,
        )?;
        if self.focus()? != *focus {
            return Err(unavailable("keyboard focus changed"));
        }
        Ok(selected)
    }

    fn controls_changed(&mut self, shortcut: Option<u32>) {
        // Xorg's evdev map starts at keycode 8. Reserve this one shortcut
        // only, so F12 does not also open the browser's developer tools.
        let key = shortcut.and_then(|code| u8::try_from(code).ok()?.checked_add(8));
        if self.shortcut == key {
            return;
        }
        let display = &self.display;
        if let Some(old) = self.shortcut.take() {
            if let Err(e) = display.release_key(old) {
                tracing::warn!(error = %e, "could not release X11 shortcut");
            }
        }
        if let Some(new) = key {
            match display.reserve_key(new) {
                Ok(()) => self.shortcut = key,
                Err(e) => {
                    let _ = display.release_key(new);
                    tracing::warn!(error = %e, "X11 shortcut unavailable, check desktop bindings");
                }
            }
        }
    }

    fn focus(&mut self) -> Result<Focus, PlatformError> {
        // A passive grab sends a second copy of the shortcut to this
        // connection. Only evdev drives edits.
        while self
            .display
            .conn
            .poll_for_event()
            .map_err(unavailable)?
            .is_some()
        {}
        let blocked = Focus {
            restricted: true,
            ..Focus::default()
        };
        if !self.session.active()? {
            return Ok(blocked);
        }
        let Some(window) = self.display.focused_window()? else {
            return Ok(blocked);
        };
        let app = self.display.app_id(window)?;
        Ok(Focus {
            token: u64::from(window),
            restricted: app.is_none(),
            app,
        })
    }
}

impl LayoutController for Controller {
    fn list(&self) -> Result<Vec<Layout>, PlatformError> {
        Ok(self.layouts.clone())
    }

    fn current(&self) -> Result<LayoutId, PlatformError> {
        // Group numbers can be reused after setxkbmap. An old index must
        // never authorize a replacement with an unrelated keyboard map.
        if self.display.rules()? != self.rules {
            return Err(unavailable(
                "keyboard configuration changed, restart kbd53d",
            ));
        }
        let state = reply(self.display.conn.xkb_get_state(ID::USE_CORE_KBD.into()))?;
        self.layouts
            .get(usize::from(u8::from(state.group)))
            .map(|layout| layout.id)
            .ok_or_else(|| unavailable("unknown active XKB group"))
    }

    fn switch_to(
        &mut self,
        id: LayoutId,
        window: u64,
        _keyboard: &mut dyn InputInjector,
    ) -> Result<(), PlatformError> {
        if id.0 as usize >= self.layouts.len() {
            return Err(PlatformError::Malformed(format!(
                "unknown XKB group {}",
                id.0
            )));
        }
        let current = self.current()?;
        if self.display.focused_window()?.map(u64::from) != Some(window) {
            return Err(unavailable("keyboard focus changed"));
        }
        if current == id {
            return Ok(());
        }
        // Only lock the group. Leave modifier locks and latches untouched.
        let none = ModMask::default();
        self.display
            .conn
            .xkb_latch_lock_state(
                ID::USE_CORE_KBD.into(),
                none,
                none,
                true,
                Group::from(id.0 as u8),
                none,
                false,
                0,
            )
            .map_err(unavailable)?
            .check()
            .map_err(unavailable)
    }
}

fn wm_class(raw: &[u8]) -> Option<AppId> {
    let class = raw.split(|b| *b == 0).nth(1)?;
    let value = std::str::from_utf8(class).ok()?;
    (!value.is_empty() && !value.chars().any(char::is_control)).then(|| AppId(value.into()))
}

/// RMLVO is five NUL-separated strings. Empty variants are significant:
/// the second field of ",mac" modifies the second layout.
fn parse_rules(raw: &[u8]) -> Result<(Vec<Layout>, Vec<u32>), PlatformError> {
    let malformed = || PlatformError::Malformed("invalid _XKB_RULES_NAMES".into());
    let raw = std::str::from_utf8(raw).map_err(|_| malformed())?;
    let mut fields = raw.split('\0');
    let rules = fields.next().ok_or_else(malformed)?;
    let model = fields.next().ok_or_else(malformed)?;
    let names = fields.next().ok_or_else(malformed)?;
    let mut variants = fields
        .next()
        .ok_or_else(malformed)?
        .split(',')
        .map(str::trim);
    let options = fields.next().ok_or_else(malformed)?;
    if rules.is_empty() || model.is_empty() || fields.any(|s| !s.is_empty()) {
        return Err(malformed());
    }
    let mut layouts = Vec::new();
    for (index, base) in names.split(',').map(str::trim).enumerate() {
        let variant = variants.next().unwrap_or_default();
        if index >= 4 || base.is_empty() || base.contains('+') {
            return Err(malformed());
        }
        let code = if variant.is_empty() {
            base.to_owned()
        } else {
            format!("{base}+{variant}")
        };
        // Skipping an unknown source would shift every following group.
        layouts.push(Layout {
            id: LayoutId(index as u32),
            code: base.into(),
            language: language_for_xkb_layout(base).into(),
            map: keymap::build_for_code(&code)?,
            display_name: code,
        });
    }
    if variants.any(|v| !v.is_empty()) {
        return Err(malformed());
    }
    let toggles = options
        .split(',')
        .map(str::trim)
        .filter_map(toggle_keycode)
        .collect();
    Ok((layouts, toggles))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kbd53_platform::mock::MockInjector;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use x11rb::protocol::{xkb, xproto};
    use x11rb::rust_connection::DefaultStream;
    use x11rb::x11_utils::Serialize;

    const RULES: &[u8] = b"evdev\0pc105\0us,ru\0\0\0";
    const ROOT: Window = 42;
    const EDITOR: Window = 43;
    const XKB: u8 = 128;

    // Exercise x11rb's actual requests over an anonymous socket pair. No
    // DISPLAY, authorization cookie, logind or keyboard device is involved.
    fn serve_x11(mut socket: impl Read + Write) -> Vec<u8> {
        let mut locks = Vec::new();
        let mut header = [0; 4];
        let mut sequence = 0;
        while socket.read_exact(&mut header).is_ok() {
            sequence += 1;
            let [major, minor, lo, hi] = header;
            let mut body = vec![0; usize::from(u16::from_ne_bytes([lo, hi])) * 4 - 4];
            socket.read_exact(&mut body).unwrap();
            let mut packet = Vec::new();
            match (major, minor) {
                (xproto::QUERY_EXTENSION_REQUEST, _) => xproto::QueryExtensionReply {
                    sequence,
                    present: true,
                    major_opcode: XKB,
                    ..Default::default()
                }
                .serialize_into(&mut packet),
                (xproto::GET_INPUT_FOCUS_REQUEST, _) => xproto::GetInputFocusReply {
                    sequence,
                    focus: EDITOR,
                    ..Default::default()
                }
                .serialize_into(&mut packet),
                (xproto::GET_PROPERTY_REQUEST, _) => {
                    let value = match u32::from_ne_bytes(body[..4].try_into().unwrap()) {
                        ROOT => RULES,
                        EDITOR => b"editor\0Editor\0",
                        id => panic!("unexpected property request for window {id}"),
                    };
                    xproto::GetPropertyReply {
                        sequence,
                        format: 8,
                        type_: AtomEnum::STRING.into(),
                        length: value.len().div_ceil(4) as u32,
                        value_len: value.len() as u32,
                        value: value.to_vec(),
                        bytes_after: 0,
                    }
                    .serialize_into(&mut packet);
                }
                (XKB, xkb::GET_STATE_REQUEST) => xkb::GetStateReply {
                    sequence,
                    group: Group::from(locks.last().copied().unwrap_or(0u8)),
                    ..Default::default()
                }
                .serialize_into(&mut packet),
                (XKB, xkb::LATCH_LOCK_STATE_REQUEST) => {
                    // Set only the group lock. Latches and modifier locks must be untouched.
                    assert_eq!(&body[2..], &[0, 0, 1, body[5], 0, 0, 0, 0, 0, 0]);
                    locks.push(body[5]);
                    continue;
                }
                _ => panic!("unexpected X11 request {major}/{minor}"),
            }
            packet.resize(packet.len().max(32).next_multiple_of(4), 0);
            socket.write_all(&packet).unwrap();
        }
        locks
    }

    #[test]
    fn switch_group_only_for_the_original_window_and_keymap() {
        let (client, server) = UnixStream::pair().unwrap();
        let server = std::fs::File::from(std::os::fd::OwnedFd::from(server));
        let server = std::thread::spawn(|| serve_x11(server));
        let (stream, _) = DefaultStream::from_unix_stream(client).unwrap();
        let setup = xproto::Setup {
            resource_id_base: 0x200000,
            resource_id_mask: 0x1fffff,
            maximum_request_length: u16::MAX,
            ..Default::default()
        };
        let mut controller = Controller {
            display: Arc::new(Display {
                conn: RustConnection::for_connected_stream(stream, setup).unwrap(),
                root: ROOT,
                rules_atom: 101,
            }),
            rules: RULES.to_vec(),
            layouts: parse_rules(RULES).unwrap().0,
        };
        let mut input = MockInjector::new();
        let window = controller.display.focused_window().unwrap().unwrap();
        assert_eq!(
            controller.display.app_id(window).unwrap(),
            Some(AppId("Editor".into()))
        );
        let token = u64::from(window);
        assert_eq!(controller.current().unwrap(), LayoutId(0));
        controller
            .switch_to(LayoutId(1), token, &mut input)
            .unwrap();
        assert_eq!(controller.current().unwrap(), LayoutId(1));
        controller
            .switch_to(LayoutId(1), token, &mut input)
            .unwrap();
        assert!(controller
            .switch_to(LayoutId(0), token + 1, &mut input)
            .is_err());
        assert!(controller
            .switch_to(LayoutId(2), token, &mut input)
            .is_err());
        controller
            .switch_to(LayoutId(0), token, &mut input)
            .unwrap();
        assert_eq!(controller.current().unwrap(), LayoutId(0));
        controller.rules = b"evdev\0pc105\0us,de\0\0\0".to_vec();
        assert!(controller
            .switch_to(LayoutId(1), token, &mut input)
            .is_err());
        drop(controller);
        assert_eq!(server.join().unwrap(), [1, 0]);
        assert!(input.calls().is_empty());
    }

    #[test]
    fn xkb_rules_names_parse_multi_group_keymap() {
        let (layouts, keys) = parse_rules(b"evdev\0pc105\0us,ru\0,mac\0grp:caps_toggle\0").unwrap();
        assert_eq!(layouts.len(), 2);
        assert_eq!(layouts[0].display_name, "us");
        assert_eq!(layouts[1].id, LayoutId(1));
        assert_eq!(layouts[1].display_name, "ru+mac");
        assert_eq!(layouts[1].map.decode(8, true), Some('.'));
        assert_eq!(keys, [u32::from(crate::ioc::KEY_CAPSLOCK)]);
    }

    #[test]
    fn xkb_rules_names_parse_gnome_single_group_keymap() {
        let (layouts, keys) = parse_rules(b"evdev\0pc105\0ru\0mac\0\0").unwrap();
        assert_eq!(layouts.len(), 1);
        assert_eq!(layouts[0].display_name, "ru+mac");
        assert!(keys.is_empty());
    }

    #[test]
    fn xkb_rules_names_reject_garbage() {
        for raw in [
            b"".as_slice(),
            b"not found",
            b"evdev\0pc105\0",
            b"evdev\0pc105\0us,,ru\0\0\0",
        ] {
            assert!(parse_rules(raw).is_err());
        }
    }

    #[test]
    fn window_class_uses_the_class_instead_of_the_instance() {
        assert_eq!(wm_class(b"xterm\0XTerm\0"), Some(AppId("XTerm".into())));
        assert_eq!(wm_class(b"missing-class\0"), None);
        assert_eq!(wm_class(b"instance\0bad\nclass\0"), None);
    }
}
