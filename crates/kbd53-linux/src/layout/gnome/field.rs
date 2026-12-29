//! IBus can reuse a context across unrelated fields. A change of input
//! purpose invalidates history even when the user has not pressed a key.
//! It cannot establish that the current field is safe to edit.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use dbus::arg::PropMap;
use dbus::blocking::{Connection, SyncConnection};
use dbus::channel::Channel;
use dbus::{Message, MessageType};
use kbd53_platform::PlatformError;

use super::{
    ibus_address, ibus_context, listen, unavailable, Watch, IBUS, IBUS_FALLBACK_CONTEXT, TIMEOUT,
};

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

pub(super) fn id(path: &str) -> Option<u32> {
    path.strip_prefix("/org/freedesktop/IBus/InputContext_")?
        .parse()
        .ok()
}

pub(super) fn fallback(token: u64) -> bool {
    token as u32 == IBUS_FALLBACK_CONTEXT
}

#[derive(Default)]
struct Field {
    current: AtomicU32,
    revision: AtomicU32,
}

impl Field {
    fn token(&self, context: u32) -> u64 {
        self.current.store(context, Ordering::Release);
        if context == 0 {
            return 0;
        }
        let revision = self.revision.load(Ordering::Acquire);
        u64::from(revision) << 32 | u64::from(context)
    }

    fn changed(&self, message: &Message) -> bool {
        let context = self.current.load(Ordering::Acquire);
        if context == 0
            || message.msg_type() != MessageType::Signal
            || message.interface().as_deref() != Some(PROPERTIES)
            || message.member().as_deref() != Some("PropertiesChanged")
            || message.path().as_deref().and_then(id) != Some(context)
        {
            return false;
        }
        let Ok((IBUS, changes, invalidated)) = message.read3::<&str, PropMap, Vec<&str>>() else {
            return false;
        };
        // An invalidation carries no replacement value. In either case
        // the previous field's edit history is no longer trustworthy.
        let changed = changes
            .get("ContentType")
            .is_some_and(|v| &*v.0.signature() == "(uu)");
        if !changed && !invalidated.contains(&"ContentType") {
            return false;
        }
        self.revision.fetch_add(1, Ordering::Release);
        true
    }
}

pub(super) struct InputContext {
    pub(super) bus: SyncConnection,
    address: String,
    field: Arc<Field>,
}

impl InputContext {
    pub(super) fn connect() -> Result<Self, PlatformError> {
        let address = ibus_address()?;
        Ok(Self {
            bus: SyncConnection::new_address(&address).map_err(unavailable)?,
            address,
            field: Arc::default(),
        })
    }

    pub(super) fn token(&self) -> u64 {
        self.field.token(ibus_context(&self.bus))
    }

    pub(super) fn watch(&self, notify: Box<dyn Fn() + Send + Sync>) -> Option<Watch> {
        // Keep method replies separate. The IBus broker supports sender
        // matches with unique names but may reject path_namespace.
        let mut channel = Channel::open_private(&self.address).ok()?;
        channel.register().ok()?;
        channel.set_watch_enabled(true);
        let bus = Connection::from(channel);
        let (owner,): (String,) = bus
            .with_proxy("org.freedesktop.DBus", "/org/freedesktop/DBus", TIMEOUT)
            .method_call("org.freedesktop.DBus", "GetNameOwner", (IBUS,))
            .ok()?;
        let owner = dbus::strings::BusName::new(owner).ok()?;
        bus.add_match_no_cb(&format!(
            "type='signal',sender='{owner}',interface='{PROPERTIES}',member='PropertiesChanged',arg0='{IBUS}'"
        )).ok()?;
        let field = self.field.clone();
        // The IBus broker can deliver matched signals as unicasts.
        // Check the actual sender even when the match rule was bypassed.
        listen(bus, move |message| {
            if message.sender().as_deref() == Some(&*owner) && field.changed(&message) {
                notify();
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::arg::Variant;

    fn with_property(message: Message, key: &str) -> Message {
        let mut changes = PropMap::new();
        changes.insert(key.to_owned(), Variant(Box::new((8u32, 0u32))));
        message.append3(IBUS, changes, Vec::<String>::new())
    }

    fn signal(context: u32, key: &str) -> Message {
        let path = format!("/org/freedesktop/IBus/InputContext_{context}");
        let message = Message::new_signal(&path, PROPERTIES, "PropertiesChanged").unwrap();
        with_property(message, key)
    }

    #[test]
    fn unrelated_messages_must_not_clear_the_last_word() {
        let field = Field::default();
        let initial = field.token(2);
        let path = "/org/freedesktop/IBus/InputContext_2";
        for message in [
            Message::new_signal(path, IBUS, "PropertiesChanged").unwrap(),
            Message::new_signal(path, PROPERTIES, "Other").unwrap(),
            Message::new_method_call(IBUS, path, PROPERTIES, "PropertiesChanged").unwrap(),
        ] {
            assert!(!field.changed(&with_property(message, "ContentType")));
        }
        let mut malformed = PropMap::new();
        malformed.insert("ContentType".into(), Variant(Box::new(8u32)));
        let message = Message::new_signal(path, PROPERTIES, "PropertiesChanged").unwrap();
        assert!(!field.changed(&message.append3(IBUS, malformed, Vec::<String>::new())));
        assert_eq!(field.token(2), initial);
    }

    #[test]
    fn invalidating_content_type_without_a_new_value_forgets_the_field() {
        let field = Field::default();
        let initial = field.token(2);
        let invalidate = |context, key: &str| {
            let path = format!("/org/freedesktop/IBus/InputContext_{context}");
            Message::new_signal(&path, PROPERTIES, "PropertiesChanged")
                .unwrap()
                .append3(IBUS, PropMap::new(), vec![key])
        };
        assert!(!field.changed(&invalidate(3, "ContentType")));
        assert!(!field.changed(&invalidate(2, "GlobalEngine")));
        assert_eq!(field.token(2), initial);
        assert!(field.changed(&invalidate(2, "ContentType")));
        assert_ne!(field.token(2), initial);
    }

    #[test]
    fn only_a_change_in_the_current_context_invalidates_the_token() {
        let field = Field::default();
        let initial = field.token(2);
        let change = signal(2, "ContentType");
        assert!(!field.changed(&signal(3, "ContentType")));
        assert!(!field.changed(&signal(2, "GlobalEngine")));
        let mut unicast = signal(2, "ContentType");
        unicast.set_destination(Some(":1.23".into()));
        assert_eq!(field.token(2), initial);
        assert!(field.changed(&unicast));
        let after_unicast = field.token(2);
        assert_ne!(after_unicast, initial);
        assert!(field.changed(&change));
        let next = field.token(2);
        assert_ne!(next, after_unicast);
        assert!(!fallback(next));
        assert!(fallback(field.token(1)));
        assert_eq!(field.token(0), 0);
        assert!(!field.changed(&change));
    }
}
