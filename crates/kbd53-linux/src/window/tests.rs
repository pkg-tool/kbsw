use super::*;
use dbus::arg::Variant;

const OWNER: &str = ":1.43";
const CURRENT: &str = "/org/freedesktop/login1/session/c1";
const OTHER: &str = "/org/freedesktop/login1/session/c2";

fn login() -> Login {
    Login {
        owner: OWNER.into(),
        id: "c1".into(),
        path: CURRENT.into(),
    }
}

fn signal(path: &str, interface: &str, member: &str) -> Message {
    let mut message = Message::new_signal(path, interface, member).unwrap();
    message.set_sender(Some(OWNER.into()));
    message
}

fn changed(path: &str, property: &str, value: bool) -> Message {
    let mut changes = PropMap::new();
    changes.insert(property.into(), Variant(Box::new(value)));
    signal(path, PROPERTIES, "PropertiesChanged").append3(SESSION, changes, Vec::<String>::new())
}

#[test]
fn each_edge_invalidates_even_if_the_final_state_is_unchanged() {
    let login = login();
    for property in ["Active", "LockedHint", "Remote"] {
        for value in [true, false] {
            let message = changed(CURRENT, property, value);
            assert_eq!(login.event(&message, true), Some(Event::Changed));
        }
        let invalidated = signal(CURRENT, PROPERTIES, "PropertiesChanged").append3(
            SESSION,
            PropMap::new(),
            vec![property],
        );
        assert_eq!(login.event(&invalidated, true), Some(Event::Changed));
    }
    for member in ["Lock", "Unlock"] {
        assert_eq!(
            login.event(&signal(CURRENT, SESSION, member), true),
            Some(Event::Changed)
        );
    }
}

#[test]
fn unrelated_properties_other_sessions_and_untrusted_signals_preserve_the_word() {
    let login = login();
    let mut spoofed = changed(CURRENT, "Active", false);
    spoofed.set_sender(Some(":1.49".into()));
    let mut direct = changed(CURRENT, "LockedHint", true);
    direct.set_destination(Some(":1.50".into()));
    for message in [
        spoofed,
        direct,
        changed(OTHER, "Active", false),
        changed(CURRENT, "IdleHint", true),
        signal(OTHER, SESSION, "Lock"),
        signal(ROOT, MANAGER, "SessionRemoved").append2("c2", Path::from(OTHER)),
        signal(CURRENT, PROPERTIES, "PropertiesChanged").append3(
            "org.example.Other",
            PropMap::new(),
            vec!["Active"],
        ),
    ] {
        assert_eq!(login.event(&message, true), None);
    }
}

#[test]
fn sleep_and_wake_are_distinct_from_losing_the_login() {
    let login = login();
    for asleep in [true, false] {
        let message = signal(ROOT, MANAGER, "PrepareForSleep").append1(asleep);
        assert_eq!(login.event(&message, true), Some(Event::Sleep(asleep)));
    }
    let removed = signal(ROOT, MANAGER, "SessionRemoved").append2("c1", Path::from(CURRENT));
    assert_eq!(login.event(&removed, true), Some(Event::Lost));
    let mut owner = signal(BUS_PATH, BUS, "NameOwnerChanged").append3(LOGIND, OWNER, ":1.48");
    assert_eq!(login.event(&owner, true), None);
    owner.set_sender(Some(BUS.into()));
    assert_eq!(login.event(&owner, true), Some(Event::Lost));
    for (name, old) in [("org.example.Other", OWNER), (LOGIND, ":1.47")] {
        let mut unrelated = signal(BUS_PATH, BUS, "NameOwnerChanged").append3(name, old, ":1.48");
        unrelated.set_sender(Some(BUS.into()));
        assert_eq!(login.event(&unrelated, true), None);
    }
}

#[test]
fn retry_once_for_startup_timeouts_but_never_retry_identity_or_permission_errors() {
    for (name, expected) in [
        ("org.freedesktop.DBus.Error.NoReply", 2),
        ("org.freedesktop.DBus.Error.Timeout", 2),
        ("org.freedesktop.DBus.Error.AccessDenied", 1),
        ("org.freedesktop.DBus.Error.NameHasNoOwner", 1),
        ("org.freedesktop.login1.NoSuchSession", 1),
    ] {
        let mut calls = 0;
        let result = retry(|| {
            calls += 1;
            Err::<(), _>(dbus::Error::new_custom(name, "test"))
        });
        assert!(result.is_err());
        assert_eq!(calls, expected, "{name}");
    }
    let mut replies = [
        Err(dbus::Error::new_custom(
            "org.freedesktop.DBus.Error.NoReply",
            "timeout",
        )),
        Ok(42),
    ]
    .into_iter();
    assert_eq!(retry(|| replies.next().unwrap()).unwrap(), 42);

    let mut replies = [
        "org.freedesktop.DBus.Error.NoReply",
        "org.freedesktop.DBus.Error.NameHasNoOwner",
    ]
    .into_iter();
    let result = retry(|| Err::<(), _>(dbus::Error::new_custom(replies.next().unwrap(), "test")));
    assert_eq!(
        result.unwrap_err().name(),
        Some("org.freedesktop.DBus.Error.NoReply")
    );
}

#[test]
fn only_a_broken_transport_can_reconnect_and_only_to_the_pinned_login() {
    let login = login();
    assert!(login.matches(OWNER, CURRENT));
    assert!(!login.matches(OWNER, OTHER));
    assert!(!login.matches(":1.49", CURRENT));
    let mut state = State::Sleeping;
    state.disconnected();
    assert!(matches!(state, State::Reconnect));
    state = State::Lost;
    state.disconnected();
    assert!(matches!(state, State::Lost));
}

#[test]
fn session_changes_recheck_admission_without_discarding_an_unrelated_unlock() {
    let login = login();
    let arrived = signal(ROOT, MANAGER, "SessionNew").append2("c2", Path::from(OTHER));
    let gone = signal(ROOT, MANAGER, "SessionRemoved").append2("c2", Path::from(OTHER));
    assert_eq!(login.event(&changed(ROOT, "Type", true), true), None);
    assert_eq!(login.event(&arrived, true), Some(Event::Changed));
    assert_eq!(login.event(&gone, false), Some(Event::Changed));
    assert_eq!(login.event(&gone, true), None);
    for (path, property) in [(CURRENT, "Seat"), (CURRENT, "User"), (OTHER, "Type")] {
        let invalidated = signal(path, PROPERTIES, "PropertiesChanged").append3(
            SESSION,
            PropMap::new(),
            vec![property],
        );
        assert_eq!(login.event(&invalidated, true), Some(Event::Changed));
    }
}

#[test]
fn stale_replies_cannot_reopen_devices_or_reuse_an_old_grant() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let access = SessionAccess::unmanaged();
    let initial = access.grant().unwrap();
    let wake = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&wake);
    access.set_waker(Box::new(move || {
        counter.fetch_add(1, Ordering::Relaxed);
    }));
    access.set_allowed(false);
    let pending = access.ticket();
    access.revoke();
    assert!(!access.checked(pending, true));
    assert_eq!(access.grant(), None);
    assert!(access.checked(access.ticket(), true));
    assert_ne!(access.grant(), Some(initial));
    assert!(access.checked(access.ticket(), true));
    assert_eq!(wake.load(Ordering::Relaxed), 3);
    assert!(!access.accepts_peer(0));
    assert!(access.accepts_peer(42));
}

#[test]
fn a_revocation_always_invalidates_the_previous_device_generation() {
    let access = SessionAccess::unmanaged();
    assert_eq!(access.seat(), "seat0");
    let old = access.ticket();
    let initial = access.generation();
    assert!(access.allowed());
    assert_eq!(access.grant(), Some(initial));
    assert!(!access.checked(old, false));
    assert!(!access.allowed());
    assert_eq!(access.grant(), None);
    let locked = access.generation();
    assert_ne!(initial, locked);
    assert!(!access.checked(access.ticket(), false));
    assert_eq!(access.generation(), locked);
    assert!(access.checked(access.ticket(), true));
    let resumed = access.generation();
    assert_ne!(resumed, initial);
    assert_ne!(resumed, locked);
    assert_eq!(access.grant(), Some(resumed));
    assert!(!access.checked(old, true));
    assert_eq!(access.grant(), Some(resumed));
    access.revoke();
    assert!(!access.allowed());
}

#[test]
fn only_one_graphical_login_with_our_uid_id_path_and_default_seat_is_safe() {
    let login = login();
    let row = |id: &str, user, seat: &str, path: &'static str| {
        (
            id.to_owned(),
            user,
            String::new(),
            seat.to_owned(),
            Path::from(path),
        )
    };
    let mine = row("c1", 42, "seat0", CURRENT);
    let competing = row("c2", 42, "seat0", OTHER);
    let check = |rows, kind: &str| {
        login
            .check_sessions(rows, 42, |_| Ok(kind.to_owned()))
            .unwrap()
    };
    assert!(check(vec![mine.clone()], "x11"));
    for kind in ["tty", "unspecified"] {
        assert!(check(vec![mine.clone(), competing.clone()], kind));
    }
    for kind in ["x11", "wayland"] {
        assert!(!check(vec![mine.clone(), competing.clone()], kind));
    }
    for invalid in [
        row("c1", 42, "seat1", CURRENT),
        row("c1", 42, "", CURRENT),
        row("c1", 43, "seat0", CURRENT),
        row("c2", 42, "seat0", CURRENT),
        row("c1", 42, "seat0", OTHER),
    ] {
        assert!(!check(vec![invalid], "tty"));
    }
    assert!(login
        .check_sessions(
            vec![mine.clone(), row("c2", 43, "seat0", OTHER)],
            42,
            |_| panic!("never read a different user's session details")
        )
        .unwrap());
    assert!(login
        .check_sessions(vec![mine, competing], 42, |_| Err(dbus::Error::new_failed(
            "disappeared"
        )))
        .is_err());
}
