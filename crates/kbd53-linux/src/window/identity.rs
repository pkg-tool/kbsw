//! A user manager can launch desktop processes outside a session scope.
//! Only use its display fallback when exactly one graphical login fits.

use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::blocking::Connection;
use dbus::Path;

use super::{Login, MANAGER, ROOT, SESSION, TIMEOUT};

// ListSessions returns (session id, uid, username, seat, object path).
type Row = (String, u32, String, String, Path<'static>);

fn uid() -> u32 {
    // SAFETY: getuid takes no arguments and cannot fail.
    unsafe { libc::getuid() }
}

fn graphical(kind: &str) -> bool {
    matches!(kind, "wayland" | "x11")
}

fn environment_matches(key: &str, expected: &str) -> bool {
    std::env::var_os(key).is_none_or(|value| value.is_empty() || value == expected)
}

pub(super) fn valid_seat() -> bool {
    // Without an explicit udev seat the synthetic keyboard goes to seat0.
    environment_matches("XDG_SEAT", "seat0")
}

impl Login {
    fn process_session(
        &self,
        bus: &Connection,
        pid: u32,
    ) -> Result<Option<Path<'static>>, dbus::Error> {
        let target = bus.with_proxy(&self.owner, ROOT, TIMEOUT);
        match target.method_call(MANAGER, "GetSessionByPID", (pid,)) {
            Ok((path,)) => Ok(Some(path)),
            Err(error) if error.name() == Some("org.freedesktop.login1.NoSessionForPID") => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn accepts_peer(&self, bus: &Connection, pid: u32) -> bool {
        match self.process_session(bus, pid) {
            Ok(Some(path)) => path == self.path,
            Ok(None) => self.unique_display(bus).unwrap_or(false),
            Err(_) => false,
        }
    }

    pub(super) fn valid_login(&self, bus: &Connection) -> Result<bool, dbus::Error> {
        if self
            .process_session(bus, std::process::id())?
            .is_some_and(|path| path != self.path)
        {
            return Ok(false);
        }
        let session = bus.with_proxy(&self.owner, &self.path, TIMEOUT);
        let kind: String = session.get(SESSION, "Type")?;
        let class: String = session.get(SESSION, "Class")?;
        Ok(graphical(&kind)
            && environment_matches("XDG_SESSION_TYPE", &kind)
            && environment_matches("XDG_SESSION_ID", &self.id)
            && matches!(
                class.as_str(),
                "user" | "user-early" | "user-light" | "user-early-light"
            )
            && self.unique_display(bus)?)
    }

    fn unique_display(&self, bus: &Connection) -> Result<bool, dbus::Error> {
        let (rows,): (Vec<Row>,) =
            bus.with_proxy(&self.owner, ROOT, TIMEOUT)
                .method_call(MANAGER, "ListSessions", ())?;
        self.check_sessions(rows, uid(), |path| {
            bus.with_proxy(&self.owner, path, TIMEOUT)
                .get(SESSION, "Type")
        })
    }

    pub(super) fn check_sessions(
        &self,
        rows: Vec<Row>,
        user: u32,
        mut kind: impl FnMut(&Path) -> Result<String, dbus::Error>,
    ) -> Result<bool, dbus::Error> {
        let mut found = false;
        for (id, owner, _, seat, path) in rows {
            if path == self.path {
                if found || owner != user || seat != "seat0" || id != self.id {
                    return Ok(false);
                }
                found = true;
            } else if owner == user {
                // A concurrent console, SSH shell or user manager isn't a
                // second graphical login. Don't select an arbitrary display.
                if graphical(&kind(&path)?) {
                    return Ok(false);
                }
            }
        }
        Ok(found)
    }
}
