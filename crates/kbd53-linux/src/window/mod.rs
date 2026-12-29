//! The login session can become inactive even while evdev keeps delivering keys.

mod access;
mod identity;
pub use access::SessionAccess;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use dbus::arg::PropMap;
use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::blocking::Connection;
use dbus::channel::{BusType, Channel};
use dbus::strings::BusName;
use dbus::{Message, MessageType, Path};
use kbd53_i18n::text;
use kbd53_platform::PlatformError;

use crate::layout::watch::Watch;

const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const LOGIND: &str = "org.freedesktop.login1";
const ROOT: &str = "/org/freedesktop/login1";
const AUTO: &str = "/org/freedesktop/login1/session/auto";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
const TIMEOUT: Duration = Duration::from_millis(150);

#[derive(Clone)]
struct Login {
    owner: BusName<'static>,
    id: String,
    path: Path<'static>,
}

type Notify = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Ready,
    Sleeping,
    Reconnect,
    SetupFailed,
    Lost,
}

impl State {
    fn disconnected(&mut self) {
        if matches!(self, Self::Ready | Self::Sleeping) {
            *self = Self::Reconnect;
        }
    }
}

pub(crate) struct Session {
    bus: Connection,
    login: Login,
    access: SessionAccess,
    state: Arc<Mutex<State>>,
    notify: Option<Notify>,
    watch: Option<Watch>,
}

// Give a busy login one more chance. Never retry a failed identity check
// or delay the normal key path.
fn retry<T>(mut call: impl FnMut() -> Result<T, dbus::Error>) -> Result<T, dbus::Error> {
    let first = call();
    if matches!(
        first.as_ref().err().and_then(dbus::Error::name),
        Some(
            "org.freedesktop.DBus.Error.NoReply"
                | "org.freedesktop.DBus.Error.Timeout"
                | "org.freedesktop.DBus.Error.TimedOut"
        )
    ) {
        // A timeout followed by an absent service is ambiguous. Keep the
        // initial error instead of falling back to operation without logind.
        call().or(first)
    } else {
        first
    }
}

fn owner(bus: &Connection) -> Result<String, dbus::Error> {
    bus.with_proxy(BUS, BUS_PATH, TIMEOUT)
        .method_call(BUS, "GetNameOwner", (LOGIND,))
        .map(|(name,)| name)
}

// "auto" selects the caller's session, or the user's display for a systemd
// user service. Only concrete paths emit change signals.
fn session_id(bus: &Connection, owner: &BusName) -> Result<String, dbus::Error> {
    bus.with_proxy(owner, AUTO, TIMEOUT).get(SESSION, "Id")
}

fn session_path(bus: &Connection, owner: &BusName, id: &str) -> Result<Path<'static>, dbus::Error> {
    let (path,) = bus
        .with_proxy(owner, ROOT, TIMEOUT)
        .method_call(MANAGER, "GetSession", (id,))?;
    Ok(path)
}

fn unavailable(error: dbus::Error) -> PlatformError {
    PlatformError::Unavailable(format!("logind: {error}"))
}

impl Session {
    pub(crate) fn access(&self) -> SessionAccess {
        self.access.clone()
    }

    pub(crate) fn open() -> Result<Option<Self>, PlatformError> {
        if !identity::valid_seat() {
            return Err(PlatformError::Unavailable(
                text::platform_x11_logind().into(),
            ));
        }
        // The GNOME bridge can supply its own lock state on systems without
        // logind. Once logind is present a failed lookup must block input.
        let bus = match retry(Connection::new_system) {
            Ok(bus) => bus,
            Err(error) if error.name() == Some("org.freedesktop.DBus.Error.FileNotFound") => {
                return Ok(None);
            }
            Err(error) => return Err(unavailable(error)),
        };
        let name = match retry(|| owner(&bus)) {
            Ok(name) => name,
            Err(error) if error.name() == Some("org.freedesktop.DBus.Error.NameHasNoOwner") => {
                return Ok(None);
            }
            Err(error) => return Err(unavailable(error)),
        };
        let owner = BusName::new(name).map_err(PlatformError::Malformed)?;
        let id = retry(|| session_id(&bus, &owner)).map_err(unavailable)?;
        let path = retry(|| session_path(&bus, &owner, &id)).map_err(unavailable)?;
        let login = Login { owner, id, path };
        if !retry(|| login.valid_login(&bus)).map_err(unavailable)? {
            return Err(PlatformError::Unavailable(
                text::platform_x11_logind().into(),
            ));
        }
        let access = SessionAccess::managed(login.clone()).map_err(unavailable)?;
        let session = Self {
            bus,
            login,
            access,
            state: Arc::default(),
            notify: None,
            watch: None,
        };
        retry(|| session.local_and_unlocked()).map_err(unavailable)?;
        Ok(Some(session))
    }

    pub(crate) fn watch(&mut self, notify: Box<dyn Fn() + Send + Sync>) -> bool {
        if self.notify.is_none() {
            self.notify = Some(notify.into());
            self.subscribe();
        }
        self.watch.is_some()
    }

    fn subscribe(&mut self) {
        let notify = self.notify.as_ref().expect("session change callback");
        // The original connection must still attest to this owner. A new
        // bus can recycle a unique name after a full bus restart.
        let starting = self.watch.is_none();
        self.watch = retry(|| owner(&self.bus))
            .ok()
            .filter(|name| name == &*self.login.owner)
            .and_then(|_| {
                self.login
                    .subscribe(&self.state, &self.access, Arc::clone(notify))
            });
        if self.watch.is_none() {
            // focus() is the startup check before the input loop runs.
            // At runtime keep the session blocked without logging each key.
            *self.state.lock().expect("session state") = if starting {
                State::SetupFailed
            } else {
                State::Lost
            };
        }
    }

    pub(crate) fn active(&mut self) -> Result<bool, PlatformError> {
        let ticket = self.access.ticket();
        let result = self.check(ticket & 1 == 0);
        let granted = self.access.checked(ticket, matches!(result, Ok(true)));
        if !granted && ticket & 1 != 0 {
            // A synchronous probe can notice a timeout or inactive seat
            // before a signal arrives. Once devices close, no key-up can
            // wake the loop. Clear held keys and force a new focus sample.
            if let Some(notify) = &self.notify {
                notify();
            }
        }
        result.map(|_| granted)
    }

    fn check(&mut self, revalidate: bool) -> Result<bool, PlatformError> {
        let state = *self.state.lock().expect("session state");
        match state {
            State::SetupFailed => {
                return Err(PlatformError::Unavailable(
                    text::platform_x11_logind().into(),
                ))
            }
            State::Sleeping | State::Lost => return Ok(false),
            State::Reconnect => {
                // The disconnect woke the event loop. Keep this focus
                // blocked and invalidate anything queued during the retry.
                self.subscribe();
                if self.watch.is_none() {
                    tracing::warn!(
                        "logind subscription lost, restart kbd53 to recheck the session"
                    );
                }
                if let Some(notify) = &self.notify {
                    notify();
                }
                return Ok(false);
            }
            State::Ready => {}
        }
        // Validate the login and seat again before reopening a device.
        // The normal key path needs only the live lock and activity flags.
        Ok(
            (!revalidate || self.login.valid_login(&self.bus).map_err(unavailable)?)
                && self.local_and_unlocked().map_err(unavailable)?
                && matches!(*self.state.lock().expect("session state"), State::Ready),
        )
    }

    fn local_and_unlocked(&self) -> Result<bool, dbus::Error> {
        let proxy = self
            .bus
            .with_proxy(&self.login.owner, &self.login.path, TIMEOUT);
        let read = |key| proxy.get::<bool>(SESSION, key);
        Ok(read("Active")? && !read("LockedHint")? && !read("Remote")?)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.access.revoke();
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Changed,
    Sleep(bool),
    Lost,
}

impl Login {
    fn event(&self, message: &Message, allowed: bool) -> Option<Event> {
        // Unicast messages bypass the bus's subscription filters.
        if message.msg_type() != MessageType::Signal || message.destination().is_some() {
            return None;
        }
        let sender = message.sender()?;
        let path = message.path()?;
        let interface = message.interface()?;
        let member = message.member()?;
        if &*sender == BUS
            && &*path == BUS_PATH
            && &*interface == BUS
            && &*member == "NameOwnerChanged"
        {
            let (name, old, _) = message.read3::<&str, &str, &str>().ok()?;
            return (name == LOGIND && old == &*self.owner).then_some(Event::Lost);
        }
        if sender != self.owner {
            return None;
        }
        match (&*path, &*interface, &*member) {
            (ROOT, MANAGER, "PrepareForSleep") => message.read1().ok().map(Event::Sleep),
            (ROOT, MANAGER, "SessionNew" | "SessionRemoved") => {
                let (_, path) = message.read2::<&str, Path>().ok()?;
                // A new graphical login may make the user's display
                // ambiguous. Removal of our own login is permanent.
                if path == self.path {
                    Some(Event::Lost)
                } else {
                    // Closing a different login cannot invalidate an
                    // already verified session. It can unblock a second one.
                    (!allowed || &*member == "SessionNew").then_some(Event::Changed)
                }
            }
            (p, SESSION, "Lock" | "Unlock") if p == &*self.path => Some(Event::Changed),
            (p, PROPERTIES, "PropertiesChanged")
                if p.starts_with("/org/freedesktop/login1/session/") =>
            {
                let (SESSION, changed, invalidated) =
                    message.read3::<&str, PropMap, Vec<&str>>().ok()?
                else {
                    return None;
                };
                let has = |key| changed.contains_key(key) || invalidated.contains(&key);
                // A newly created session can become graphical after its
                // SessionNew signal. Other sessions' activity is irrelevant.
                (has("Type")
                    || (p == &*self.path
                        && ["Active", "LockedHint", "Remote", "Seat", "Class", "User"]
                            .into_iter()
                            .any(has)))
                .then_some(Event::Changed)
            }
            _ => None,
        }
    }

    fn matches(&self, owner: &str, path: &str) -> bool {
        owner == &*self.owner && path == &*self.path
    }

    fn listener(&self) -> Result<(Connection, bool), dbus::Error> {
        // This connection only receives notifications. Foreground queries
        // and their replies must never be consumed by the watch thread.
        let mut channel = Channel::get_private(BusType::System)?;
        channel.set_watch_enabled(true);
        let bus = Connection::from(channel);
        for rule in [
            format!("sender='{BUS}',path='{BUS_PATH}',interface='{BUS}',member='NameOwnerChanged',arg0='{LOGIND}'"),
            format!("sender='{}',path='{ROOT}',interface='{MANAGER}'", self.owner),
            format!("sender='{}',path='{}',interface='{SESSION}'", self.owner, self.path),
            format!("sender='{}',path_namespace='{ROOT}/session',interface='{PROPERTIES}',member='PropertiesChanged',arg0='{SESSION}'", self.owner),
        ] {
            let (): () = bus.with_proxy(BUS, BUS_PATH, TIMEOUT)
                .method_call(BUS, "AddMatch", (format!("type='signal',{rule}"),))?;
        }
        // Cover owner changes or sleep that happened during subscription.
        let id = session_id(&bus, &self.owner)?;
        let path = session_path(&bus, &self.owner, &id)?;
        if self.id != id || !self.matches(&owner(&bus)?, &path) {
            return Err(dbus::Error::new_failed("logind session changed"));
        }
        let sleeping = bus
            .with_proxy(&self.owner, ROOT, TIMEOUT)
            .get(MANAGER, "PreparingForSleep")?;
        Ok((bus, sleeping))
    }

    fn subscribe(
        &self,
        state: &Arc<Mutex<State>>,
        access: &SessionAccess,
        notify: Notify,
    ) -> Option<Watch> {
        // A timed-out AddMatch may have succeeded. Retry on a fresh
        // connection so partial subscriptions can never duplicate signals.
        let (bus, sleeping) = retry(|| self.listener()).ok()?;
        *state.lock().expect("session state") = if sleeping {
            State::Sleeping
        } else {
            State::Ready
        };
        let login = self.clone();
        let disconnected = {
            let state = Arc::clone(state);
            let access = access.clone();
            let notify = Arc::clone(&notify);
            move || {
                state.lock().expect("session state").disconnected();
                access.revoke();
                notify();
            }
        };
        let state = Arc::clone(state);
        let access = access.clone();
        Watch::start_with_disconnect(
            bus.channel().watch().fd,
            move || {
                if bus.channel().read_write(Some(Duration::ZERO)).is_err() {
                    return false;
                }
                while let Some(message) = bus.channel().pop_message() {
                    match login.event(&message, access.allowed()) {
                        Some(Event::Changed) => {}
                        Some(Event::Sleep(value)) => {
                            *state.lock().expect("session state") =
                                if value { State::Sleeping } else { State::Ready };
                        }
                        Some(Event::Lost) => {
                            *state.lock().expect("session state") = State::Lost;
                            tracing::warn!(
                                "logind session ended or changed, refusing further input"
                            );
                            return false;
                        }
                        None => continue,
                    }
                    access.revoke();
                    notify();
                }
                true
            },
            disconnected,
        )
    }
}

#[cfg(test)]
mod tests;
