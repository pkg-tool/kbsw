//! A device can outlive a login change. A new generation also invalidates
//! work queued before a brief lock followed by an immediate unlock.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use dbus::blocking::Connection;

use super::{Login, Notify};

/// Shared by the input reader, virtual keyboard and IPC listener.
#[derive(Clone)]
pub struct SessionAccess(Arc<Access>);

struct Access {
    // Low bit grants access. The rest changes on each boundary.
    ticket: AtomicU64,
    wake: Mutex<Option<Notify>>,
    peer: Option<(Login, Mutex<Connection>)>,
}

impl SessionAccess {
    /// GNOME can supply its own lock state where logind isn't installed.
    pub fn unmanaged() -> Self {
        Self(Arc::new(Access {
            ticket: AtomicU64::new(1),
            wake: Mutex::default(),
            peer: None,
        }))
    }

    pub(super) fn managed(login: Login) -> Result<Self, dbus::Error> {
        // Keep status requests off the connection that guards edits.
        let ipc = Connection::new_system()?;
        Ok(Self(Arc::new(Access {
            ticket: AtomicU64::new(0),
            wake: Mutex::default(),
            peer: Some((login, Mutex::new(ipc))),
        })))
    }

    /// The current uinput keyboard is always assigned to seat0.
    pub fn seat(&self) -> &'static str {
        "seat0"
    }

    /// Whether this login currently permits opening and using input devices.
    pub fn allowed(&self) -> bool {
        self.ticket() & 1 != 0
    }

    /// Changes even if the device worker misses both sides of a transition.
    pub fn generation(&self) -> u64 {
        self.ticket() >> 1
    }

    pub(crate) fn grant(&self) -> Option<u64> {
        let ticket = self.ticket();
        (ticket & 1 != 0).then_some(ticket >> 1)
    }

    /// Wake the input worker on revocation and on revalidation.
    pub fn set_waker(&self, wake: Box<dyn Fn() + Send + Sync>) {
        *self.0.wake.lock().expect("input wake callback") = Some(wake.into());
    }

    /// Check the kernel-reported PID after the listener checks the user ID.
    /// Control commands such as Quit remain available while locked.
    pub fn accepts_peer(&self, pid: u32) -> bool {
        pid > 0
            && self.0.peer.as_ref().is_none_or(|(login, bus)| {
                login.accepts_peer(&bus.lock().expect("IPC login connection"), pid)
            })
    }

    pub(super) fn ticket(&self) -> u64 {
        self.0.ticket.load(Ordering::Acquire)
    }

    fn wake(&self) {
        let wake = self.0.wake.lock().expect("input wake callback").clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    pub(super) fn revoke(&self) {
        self.advance(false);
    }

    fn advance(&self, allowed: bool) {
        let _ = self
            .0
            .ticket
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |old| {
                Some(next(old, allowed))
            });
        self.wake();
    }

    /// A signal received during the checks always wins over a stale grant.
    pub(super) fn checked(&self, ticket: u64, allowed: bool) -> bool {
        if (ticket & 1 != 0) == allowed {
            return allowed && self.ticket() == ticket;
        }
        if self
            .0
            .ticket
            .compare_exchange(
                ticket,
                next(ticket, allowed),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return false;
        }
        self.wake();
        allowed
    }

    #[cfg(test)]
    pub(crate) fn set_allowed(&self, allowed: bool) {
        self.advance(allowed);
    }
}

fn next(ticket: u64, allowed: bool) -> u64 {
    (ticket & !1).wrapping_add(2) | u64::from(allowed)
}
