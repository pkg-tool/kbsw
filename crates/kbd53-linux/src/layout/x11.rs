//! Native X11 keyboard groups and input focus. An Xwayland server only
//! mirrors the compositor's keymap and cannot select the desktop layout.

mod focus;
mod selection;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use kbd53_core::{Layout, LayoutId};
use kbd53_platform::window::{Focus, Selection, SelectionGesture, Shortcuts};
use kbd53_platform::{ActiveAppObserver, AppId, InputInjector, LayoutController, PlatformError};
use x11rb::connection::Connection as _;
use x11rb::cookie::Cookie;
use x11rb::errors::ConnectionError;
use x11rb::protocol::xkb::{ConnectionExt as _, Group, ID};
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, GrabMode, ModMask, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::x11_utils::TryParse;

use super::{language_for_xkb_layout, toggle_keycode, watch::Watch, Desktop};
use crate::{keymap, window::Session};

// GTK's asynchronous IBus bridge on X11 can deliver a Unicode commit
// before the last Backspace or space. Let the client drain direct keys.
pub(super) const COMMIT_DELAY: Duration = Duration::from_millis(50);

// Xorg and Xwayland allocate each client a distinct resource-ID prefix.
// This also identifies helper windows that have no WM_CLASS.
pub(super) fn same_client(window: Window, owner: Window, resource_mask: u32) -> bool {
    let prefix = window & !resource_mask;
    prefix != 0 && owner & !resource_mask == prefix
}

struct Display {
    conn: RustConnection,
    root: Window,
    rules_atom: Atom,
    focus_epoch: Arc<AtomicU32>,
}

struct Controller {
    display: Arc<Display>,
    rules: Vec<u8>,
    layouts: Vec<Layout>,
}

struct Observer {
    display: Arc<Display>,
    session: Session,
    grabs: Vec<KeyGrab>,
    focus_watch: Option<Watch>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct KeyGrab {
    key: u8,
    undo: bool,
}

impl KeyGrab {
    fn new(code: Option<u32>, undo: bool) -> Option<Self> {
        // Xorg's evdev map starts at keycode 8.
        let key = u8::try_from(code?).ok()?.checked_add(8)?;
        Some(Self { key, undo })
    }

    fn masks(self) -> impl Iterator<Item = ModMask> {
        // Allow both lock states. Only word correction owns Shift for undo.
        [
            ModMask::default(),
            ModMask::LOCK,
            ModMask::M2,
            ModMask::LOCK | ModMask::M2,
        ]
        .into_iter()
        .flat_map(move |locks| {
            std::iter::once(locks).chain(self.undo.then_some(locks | ModMask::SHIFT))
        })
    }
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
        focus_epoch: Arc::default(),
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
            grabs: Vec::new(),
            focus_watch: None,
        }),
        toggle_keys,
        method: "X11 XKB",
    })
}

impl Display {
    fn reserve_key(&self, grab: KeyGrab) -> Result<(), PlatformError> {
        for (acquired, mask) in grab.masks().enumerate() {
            let result = self
                .conn
                .grab_key(
                    false,
                    self.root,
                    mask,
                    grab.key,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                )
                .map_err(unavailable)
                .and_then(|request| request.check().map_err(unavailable));
            if let Err(error) = result {
                // A desktop binding can own just one lock combination.
                self.release_key(grab.key, grab.masks().take(acquired));
                return Err(error);
            }
        }
        Ok(())
    }

    fn release_key(&self, key: u8, masks: impl Iterator<Item = ModMask>) {
        for mask in masks {
            if let Err(error) = self
                .conn
                .ungrab_key(key, self.root, mask)
                .map_err(unavailable)
                .and_then(|request| request.check().map_err(unavailable))
            {
                tracing::warn!(%error, "could not release X11 shortcut");
            }
        }
    }

    fn update_grabs(&self, held: &mut Vec<KeyGrab>, keys: Shortcuts) {
        let wanted = [
            KeyGrab::new(keys.word, true),
            KeyGrab::new(keys.case.filter(|code| Some(*code) != keys.word), false),
        ];
        // Release changed roles first so swapping two keys is safe.
        held.retain(|&grab| {
            if wanted.contains(&Some(grab)) {
                return true;
            }
            self.release_key(grab.key, grab.masks());
            false
        });
        for grab in wanted.into_iter().flatten() {
            if !held.contains(&grab) {
                match self.reserve_key(grab) {
                    Ok(()) => held.push(grab),
                    Err(error) => {
                        tracing::warn!(%error, "X11 shortcut unavailable, check desktop bindings")
                    }
                }
            }
        }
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

    fn focus_token(&self, window: Window) -> u64 {
        // Keep the XID in the low word for PRIMARY. Leaving and returning
        // to the same XID never authorizes an edit from its old interval.
        (u64::from(self.focus_epoch.load(Ordering::Acquire)) << 32) | u64::from(window)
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
    fn commit_delay(&self) -> Result<Duration, PlatformError> {
        Ok(COMMIT_DELAY)
    }

    fn watch_focus(&mut self, notify: Box<dyn Fn() + Send + Sync>) -> bool {
        self.focus_watch = focus::watch(Arc::clone(&self.display.focus_epoch), notify);
        self.focus_watch.is_some()
    }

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

    fn controls_changed(&mut self, keys: Shortcuts) {
        self.display.update_grabs(&mut self.grabs, keys);
    }

    fn active_shortcuts(&self, requested: Shortcuts) -> Shortcuts {
        let held = |code: &u32, undo| {
            KeyGrab::new(Some(*code), undo).is_some_and(|grab| self.grabs.contains(&grab))
        };
        Shortcuts {
            word: requested.word.filter(|code| held(code, true)),
            case: requested.case.filter(|code| held(code, false)),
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
            token: self.display.focus_token(window),
            restricted: app.is_none(),
            app,
        })
    }
}

// Keep automatic restoration unavailable even without a window manager.
// Any X client can lock the group. XkbLatchLockState has no owner, focus,
// expected group or input timestamp to check when the server applies it.
// A focus epoch can reject a stale edit locally, never a queued group lock.
impl LayoutController for Controller {
    fn list(&self) -> Result<Vec<Layout>, PlatformError> {
        Ok(self.layouts.clone())
    }

    fn check_layouts(&self) -> Result<(), PlatformError> {
        // Group numbers can be reused after setxkbmap. An old index must
        // never authorize a replacement with an unrelated keyboard map.
        if self.display.rules()? != self.rules {
            return Err(PlatformError::LayoutsChanged(
                "keyboard configuration changed, restart kbd53d".into(),
            ));
        }
        Ok(())
    }

    fn current(&self) -> Result<LayoutId, PlatformError> {
        self.check_layouts()?;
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
        if self
            .display
            .focused_window()?
            .map(|id| self.display.focus_token(id))
            != Some(window)
        {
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
    fn serve_x11(mut socket: impl Read + Write, mut conflict: Option<(u8, u16)>) -> Vec<u8> {
        let mut locks = Vec::new();
        let mut grabs = std::collections::HashSet::new();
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
                (xproto::GRAB_KEY_REQUEST | xproto::UNGRAB_KEY_REQUEST, _) => {
                    let mask = u16::from_ne_bytes(body[4..6].try_into().unwrap());
                    assert_eq!(u32::from_ne_bytes(body[..4].try_into().unwrap()), ROOT);
                    if major == xproto::UNGRAB_KEY_REQUEST {
                        assert!(grabs.remove(&(minor, mask)), "released an unowned mask");
                        continue;
                    }
                    let key = body[6];
                    if conflict != Some((key, mask)) {
                        assert!(grabs.insert((key, mask)), "duplicate grab");
                        continue;
                    }
                    // Fail once so retrying the same assignment can succeed.
                    conflict = None;
                    packet.resize(32, 0);
                    packet[1] = xproto::ACCESS_ERROR;
                    packet[2..4].copy_from_slice(&sequence.to_ne_bytes());
                    packet[10] = major;
                }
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
        assert!(grabs.is_empty());
        locks
    }

    fn mock_display(
        conflict: Option<(u8, u16)>,
    ) -> (Arc<Display>, std::thread::JoinHandle<Vec<u8>>) {
        let (client, server) = UnixStream::pair().unwrap();
        let server = std::fs::File::from(std::os::fd::OwnedFd::from(server));
        let server = std::thread::spawn(move || serve_x11(server, conflict));
        let (stream, _) = DefaultStream::from_unix_stream(client).unwrap();
        let setup = xproto::Setup {
            resource_id_base: 0x200000,
            resource_id_mask: 0x1fffff,
            maximum_request_length: u16::MAX,
            ..Default::default()
        };
        let display = Arc::new(Display {
            conn: RustConnection::for_connected_stream(stream, setup).unwrap(),
            root: ROOT,
            rules_atom: 101,
            focus_epoch: Arc::default(),
        });
        (display, server)
    }

    #[test]
    fn partial_case_grab_rolls_back_without_disturbing_word_or_shift() {
        let (display, server) = mock_display(Some((119 + 8, ModMask::LOCK.into())));
        let mut held = Vec::new();
        let keys = Shortcuts {
            word: Some(88),
            case: Some(119),
        };
        display.update_grabs(&mut held, keys);
        assert_eq!(held.len(), 1);
        assert!(held[0].undo && held[0].key == 88 + 8);
        display.update_grabs(&mut held, keys);
        assert_eq!(held.len(), 2);
        let case = held.iter().find(|grab| !grab.undo).unwrap();
        assert_eq!(case.key, 119 + 8);
        assert_eq!(case.masks().count(), 4);
        assert!(case
            .masks()
            .all(|m| m & ModMask::SHIFT == ModMask::default()));
        display.update_grabs(
            &mut held,
            Shortcuts {
                word: keys.case,
                case: keys.word,
            },
        );
        assert!(held.iter().any(|grab| !grab.undo && grab.key == 88 + 8));
        assert!(held.iter().any(|grab| grab.undo && grab.key == 119 + 8));
        display.update_grabs(&mut held, Shortcuts::default());
        assert!(held.is_empty());
        drop(display);
        assert!(server.join().unwrap().is_empty());
    }

    #[test]
    fn switch_group_only_for_the_original_window_and_keymap() {
        let (display, server) = mock_display(None);
        let mut controller = Controller {
            display,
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
        assert_eq!(
            controller.layout_memory(),
            kbd53_platform::layout::LayoutMemory::Unavailable
        );
        assert!(!controller.restore_layout(token, "us", "ru").unwrap());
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
        controller
            .display
            .focus_epoch
            .fetch_add(1, Ordering::Release);
        assert!(controller
            .switch_to(LayoutId(1), token, &mut input)
            .is_err());
        let token = controller.display.focus_token(window);
        assert_eq!(token as Window, window);
        controller
            .switch_to(LayoutId(0), token, &mut input)
            .unwrap();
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
