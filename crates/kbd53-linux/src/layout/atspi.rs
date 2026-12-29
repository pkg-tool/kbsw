//! Check a fresh PRIMARY against a GTK selection on an explicit shortcut.
//! Only inspect state metadata outside the focused control. Request text
//! exclusively for one verified range, without subscriptions or activation.

use std::time::{Duration, Instant};

use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::blocking::{Connection, Proxy};
use dbus::strings::BusName;
use dbus::Path;
use kbd53_i18n::text;
use kbd53_platform::window::{Selection, MAX_SELECTION_CHARS};
use kbd53_platform::PlatformError;

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const TEXT: &str = "org.a11y.atspi.Text";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const TIMEOUT: Duration = Duration::from_millis(75);
const LIMIT: usize = 256;

// AT-SPI StateType bit positions. GTK 4 uses SENSITIVE without ENABLED.
const ACTIVE: u64 = 1 << 1;
const EDITABLE: u64 = 1 << 7;
const FOCUSED: u64 = 1 << 12;
const VISIBLE: u64 = (1 << 24) | (1 << 25) | (1 << 30); // sensitive, showing, visible
const INVALID: u64 = (1 << 6) | (1 << 15) | (1 << 27) | (1 << 43); // defunct, iconified, stale, read-only

type Node = (String, Path<'static>);

// Positive evidence of an unsafe control must never fall back to PRIMARY.
// Missing accessibility data is normal for other applications and desktops.
enum CheckError {
    Unknown,
    Denied,
}
use CheckError::{Denied, Unknown};

impl From<dbus::Error> for CheckError {
    fn from(_: dbus::Error) -> Self {
        // The client may include private text in a D-Bus error.
        Unknown
    }
}

struct Bus {
    conn: Connection,
    deadline: Instant,
}

impl Bus {
    fn connect(address: &str, deadline: Instant) -> Result<Self, CheckError> {
        if !address.starts_with("unix:") || address.contains(';') || Instant::now() >= deadline {
            return Err(Unknown);
        }
        Ok(Self {
            conn: Connection::new_address(address)?,
            deadline,
        })
    }

    fn remaining(&self) -> Result<Duration, CheckError> {
        self.deadline
            .checked_duration_since(Instant::now())
            .ok_or(Unknown)
    }

    // Resolve only existing owners. Addressing their unique names also avoids
    // service activation if an application disappears during the request.
    fn owner(&self, name: &str, path: &'static str) -> Result<Node, CheckError> {
        let proxy = self.conn.with_proxy(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            self.remaining()?,
        );
        let (owner,) = proxy.method_call("org.freedesktop.DBus", "GetNameOwner", (name,))?;
        Ok((owner, path.into()))
    }

    fn proxy(&self, node: &Node) -> Result<Proxy<'static, &Connection>, CheckError> {
        if !node.0.starts_with(':') {
            return Err(Unknown);
        }
        let name = BusName::new(node.0.as_str()).map_err(|_| Unknown)?;
        Ok(self
            .conn
            .with_proxy(name, node.1.clone(), self.remaining()?))
    }

    fn children(&self, node: &Node) -> Result<Vec<Node>, CheckError> {
        // Skip leaves. A large list or document must not trigger an
        // unbounded enumeration, even when it reports itself as visible.
        match self.proxy(node)?.get::<i32>(ACCESSIBLE, "ChildCount")? {
            0 => return Ok(Vec::new()),
            n if n < 0 || n as usize > LIMIT => return Err(Unknown),
            _ => {}
        }
        let (children,): (Vec<Node>,) =
            self.proxy(node)?
                .method_call(ACCESSIBLE, "GetChildren", ())?;
        if children.len() > LIMIT {
            return Err(Unknown);
        }
        Ok(children)
    }

    fn state(&self, node: &Node) -> Result<u64, CheckError> {
        let (words,): (Vec<u32>,) = self.proxy(node)?.method_call(ACCESSIBLE, "GetState", ())?;
        let [lo, hi] = words.as_slice() else {
            return Err(Unknown);
        };
        Ok(u64::from(*lo) | u64::from(*hi) << 32)
    }

    fn active_window(&self, registry: &Node) -> Result<Option<Node>, CheckError> {
        let mut active = None;
        let mut budget = LIMIT;
        for app in self.children(registry)? {
            if &*app.1 != ROOT {
                continue;
            }
            let toolkit: String = self
                .proxy(&app)?
                .get("org.a11y.atspi.Application", "ToolkitName")?;
            if !toolkit.eq_ignore_ascii_case("gtk") {
                continue;
            }
            for window in self.children(&app)? {
                budget = budget.checked_sub(1).ok_or(Unknown)?;
                if window.0 != app.0 {
                    return Err(Denied);
                }
                let state = self.state(&window)?;
                if state & ACTIVE != 0 {
                    // GTK dialog, frame, or window.
                    if active.is_some()
                        || !active_window(state)
                        || !matches!(self.role(&window)?, 16 | 23 | 69)
                    {
                        return Err(Denied);
                    }
                    active = Some(window);
                }
            }
        }
        Ok(active)
    }

    // GTK 4 does not provide Collection.GetMatches. Bound the search to one
    // active window and never descend into another application's tree.
    fn focused_field(&self, window: &Node) -> Result<Node, CheckError> {
        let mut pending = vec![window.clone()];
        let mut field = None;
        let mut budget = LIMIT;
        while let Some(node) = pending.pop() {
            budget = budget.checked_sub(1).ok_or(Unknown)?;
            if node.0 != window.0 {
                return Err(Denied);
            }
            let state = self.state(&node)?;
            if state & FOCUSED != 0 {
                // Reject a negative state before any optional bus call can
                // time out and turn a known refusal into missing information.
                if field.is_some() || !editable(state) || !text_role(self.role(&node)?) {
                    return Err(Denied);
                }
                field = Some(node);
            } else if state & VISIBLE == VISIBLE && state & (INVALID | EDITABLE) == 0 {
                let children = self.children(&node)?;
                // A composite password control or terminal may expose text
                // children. Its descendants are not independent editors.
                if !children.is_empty() && matches!(self.role(&node)?, 40 | 60) {
                    continue;
                }
                pending.extend(children);
                if pending.len() > budget {
                    return Err(Unknown);
                }
            }
        }
        field.ok_or(Denied)
    }

    fn role(&self, node: &Node) -> Result<u32, CheckError> {
        let (role,): (u32,) = self.proxy(node)?.method_call(ACCESSIBLE, "GetRole", ())?;
        Ok(role)
    }

    fn range(&self, window: &Node, field: &Node) -> Result<Option<(i32, i32)>, CheckError> {
        if !active_window(self.state(window)?)
            || !editable(self.state(field)?)
            || !text_role(self.role(field)?)
        {
            return Err(Denied);
        }
        let (count,): (i32,) = self.proxy(field)?.method_call(TEXT, "GetNSelections", ())?;
        match count {
            0 => Ok(None),
            1 => {
                let (a, b) = self
                    .proxy(field)?
                    .method_call(TEXT, "GetSelection", (0i32,))?;
                let range = bounds(a, b).ok_or(Denied)?;
                let size: i32 = self.proxy(field)?.get(TEXT, "CharacterCount")?;
                if range.1 > size {
                    return Err(Denied);
                }
                Ok(Some(range))
            }
            _ => Err(Denied),
        }
    }

    fn check_shell(&self, shell: Option<&Node>) -> Result<(), CheckError> {
        let Some(shell) = shell else {
            return Ok(());
        };
        if self
            .proxy(shell)?
            .get::<bool>("org.gnome.Shell", "OverviewActive")?
        {
            return Err(Denied);
        }
        Ok(())
    }
}

fn active_window(state: u64) -> bool {
    state & (VISIBLE | ACTIVE | INVALID) == VISIBLE | ACTIVE
}

fn editable(state: u64) -> bool {
    let required = VISIBLE | FOCUSED | EDITABLE;
    state & (required | INVALID) == required
}

fn text_role(role: u32) -> bool {
    // PASSWORD_TEXT (40) has the same state flags as TEXT (61) or ENTRY (79).
    matches!(role, 61 | 79)
}

fn bounds(a: i32, b: i32) -> Option<(i32, i32)> {
    let (start, end) = (a.min(b), a.max(b));
    (start >= 0 && start < end && end - start <= MAX_SELECTION_CHARS as i32).then_some((start, end))
}

fn read(primary: &Selection, gnome: bool) -> Result<Option<Selection>, CheckError> {
    let deadline = Instant::now() + TIMEOUT;
    let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").map_err(|_| Unknown)?;
    let session = Bus::connect(&address, deadline)?;
    let shell = gnome
        .then(|| session.owner("org.gnome.Shell", "/org/gnome/Shell"))
        .transpose()?;
    session.check_shell(shell.as_ref())?;
    let launcher = session.owner("org.a11y.Bus", "/org/a11y/bus")?;
    let (address,): (String,) =
        session
            .proxy(&launcher)?
            .method_call("org.a11y.Bus", "GetAddress", ())?;
    let bus = Bus::connect(&address, deadline)?;
    let registry = bus.owner("org.a11y.atspi.Registry", ROOT)?;
    // Only a completed scan can establish that GTK has no active window.
    // A stalled application can appear before or after a read-only field.
    let window = bus
        .active_window(&registry)
        .map_err(|_| Denied)?
        .ok_or(Unknown)?;
    read_field(&bus, &window, primary, &session, shell.as_ref()).map_err(|_| Denied)
}

fn read_field(
    bus: &Bus,
    window: &Node,
    primary: &Selection,
    session: &Bus,
    shell: Option<&Node>,
) -> Result<Option<Selection>, CheckError> {
    let field = bus.focused_field(window)?;
    let Some(range) = bus.range(window, &field)? else {
        return Ok(None);
    };
    session.check_shell(shell)?;
    let length = (range.1 - range.0) as usize;
    if !primary.text.is_empty() && primary.text.chars().count() != length {
        return Err(Denied);
    }
    // Matching lengths do not prove that PRIMARY belongs to this field.
    // Read exactly the verified range, even when comparing a nonempty reply.
    let (text,): (String,) = bus.proxy(&field)?.method_call(TEXT, "GetText", range)?;
    if text.chars().count() != length
        || (!primary.text.is_empty() && primary.text != text)
        || !crate::layout::primary::valid_text(&text)
        || bus.range(window, &field)? != Some(range)
    {
        return Err(Denied);
    }
    session.check_shell(shell)?;
    session.remaining()?;
    Ok(Some(Selection {
        text,
        token: super::primary::token((primary.token, window, field, range)),
    }))
}

fn resolve(
    primary: Selection,
    result: Result<Option<Selection>, CheckError>,
) -> Result<Option<Selection>, PlatformError> {
    match result {
        Ok(selection) => Ok(selection),
        Err(Unknown) if !primary.text.is_empty() => Ok(Some(primary)),
        Err(Unknown) => Ok(None),
        Err(Denied) => Err(PlatformError::Unavailable(
            text::input_gtk_restricted().into(),
        )),
    }
}

/// The caller checks PRIMARY ownership and freshness before and after the
/// lookup. Its token remains part of the identity even for an empty reply.
pub(super) fn verify(primary: Selection, gnome: bool) -> Result<Option<Selection>, PlatformError> {
    let result = read(&primary, gnome);
    resolve(primary, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_information_allows_an_existing_primary() {
        let primary = Selection {
            token: 9,
            text: "test".into(),
        };
        let empty = Selection {
            token: 9,
            text: String::new(),
        };
        assert!(resolve(primary.clone(), Err(Denied)).is_err());
        assert!(matches!(resolve(primary.clone(), Ok(None)), Ok(None)));
        assert!(matches!(resolve(empty, Err(Unknown)), Ok(None)));
        assert!(matches!(resolve(primary.clone(), Err(Unknown)), Ok(Some(s)) if s == primary));
    }

    #[test]
    fn only_a_visible_editable_text_control_can_be_read() {
        let state = VISIBLE | FOCUSED | EDITABLE;
        assert!(active_window(VISIBLE | ACTIVE));
        assert!(editable(state));
        assert!(text_role(61));
        assert!(text_role(79));
        assert!(!text_role(40)); // password
        assert!(!text_role(60)); // terminal
        for bit in [
            FOCUSED,
            EDITABLE,
            1 << 24,
            1 << 25,
            1 << 30,
            1 << 6,
            1 << 15,
            1 << 27,
            1 << 43,
        ] {
            assert!(!editable(state ^ bit));
            if bit != FOCUSED && bit != EDITABLE {
                assert!(!active_window((VISIBLE | ACTIVE) ^ bit));
            }
        }
        assert!(!active_window(VISIBLE));
    }

    #[test]
    fn selection_is_nonempty_bounded_and_direction_independent() {
        assert_eq!(bounds(12, 6), Some((6, 12)));
        assert_eq!(bounds(0, 256), Some((0, 256)));
        // The size limit applies to the selection, even far into a document.
        assert_eq!(bounds(4096, 4102), Some((4096, 4102)));
        assert_eq!(bounds(4352, 4096), Some((4096, 4352)));
        assert_eq!(bounds(4096, 4353), None);
        for (a, b) in [
            (-1, 5),
            (5, 5),
            (0, 257),
            (0, i32::MAX),
            (i32::MIN, i32::MAX),
        ] {
            assert_eq!(bounds(a, b), None);
        }
    }
}
