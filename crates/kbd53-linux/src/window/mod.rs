//! The login session can become inactive even while evdev keeps delivering keys.

use std::time::Duration;

use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::blocking::Connection;
use kbd53_platform::PlatformError;

const SESSION: &str = "org.freedesktop.login1.Session";
const TIMEOUT: Duration = Duration::from_millis(150);

/// logind's "auto" targets the calling user's graphical session, including
/// processes started by the systemd user manager outside a session scope.
pub(crate) struct Session {
    bus: Connection,
}

impl Session {
    pub(crate) fn open() -> Option<Self> {
        let session = Self {
            bus: Connection::new_system().ok()?,
        };
        session.active().ok()?;
        Some(session)
    }

    pub(crate) fn active(&self) -> Result<bool, PlatformError> {
        let proxy = self.bus.with_proxy(
            "org.freedesktop.login1",
            "/org/freedesktop/login1/session/auto",
            TIMEOUT,
        );
        let read = |key| -> Result<bool, PlatformError> {
            proxy
                .get(SESSION, key)
                .map_err(|e| PlatformError::Unavailable(format!("logind {key}: {e}")))
        };
        Ok(read("Active")? && !read("LockedHint")?)
    }
}
