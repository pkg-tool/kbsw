//! Native Quartz fixtures. Never install an event tap, open MacInput or
//! MacInjector, query TCC, post events, or select a system keyboard.

use std::io::Write;
use std::sync::OnceLock;

use kbd53_core::ModState;
use kbd53_platform::mock::MockInjector;
use kbd53_platform::window::Shortcuts;
use objc2_core_graphics::{CGMouseButton, CGScrollEventUnit, CGSessionCopyCurrentDictionary};

use super::*;
use crate::keys::{physical_code, store_shortcuts};

fn window_server() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        if CGSessionCopyCurrentDictionary().is_some() {
            return true;
        }
        assert!(
            std::env::var("KBD53_REQUIRE_QUARTZ").as_deref() != Ok("1"),
            "KBD53_REQUIRE_QUARTZ=1 requires a macOS WindowServer session"
        );
        // Write directly so even a successful, captured cargo test explains
        // why only the portable scenarios ran on a headless Mac.
        let _ = writeln!(
            std::io::stderr(),
            "kbd53-macos: no WindowServer session, skipping native CGEvent checks"
        );
        false
    })
}

fn source() -> CFRetained<CGEventSource> {
    CGEventSource::new(CGEventSourceStateID::Private).expect("private Quartz event source")
}

pub(crate) struct Quartz {
    source: CFRetained<CGEventSource>,
    tap: Tap,
}

pub(crate) fn devices(
    shortcut: Arc<AtomicU32>,
    recorder: MockInjector,
) -> (Option<Quartz>, Box<dyn InputInjector>) {
    if !window_server() {
        return (None, Box::new(recorder));
    }
    let quartz = Quartz {
        source: source(),
        tap: Tap::new(shortcut, 1),
    };
    let injector = RecordingInjector {
        mac: MacInjector {
            map: None,
            can_write: Box::new(|| panic!("fixture must never post events")),
        },
        recorder,
    };
    (Some(quartz), Box::new(injector))
}

fn dispatch(tap: &Tap, ty: CGEventType, event: &CGEvent) -> bool {
    let ptr = NonNull::from(event);
    // SAFETY: Both borrowed objects live through this synchronous call. The
    // proxy is unused, just as when Quartz delivers a disabled notification.
    let result = unsafe {
        callback(
            ptr::null_mut(),
            ty,
            ptr,
            ptr::from_ref(tap).cast_mut().cast(),
        )
    };
    assert!(result.is_null() || result == ptr.as_ptr());
    result.is_null()
}

impl Quartz {
    fn send(&self, mac: u16, phase: Option<EventKind>, flags: u64) -> bool {
        let down = phase.map_or(flags != 0, |kind| kind != EventKind::Release);
        let event = CGEvent::new_keyboard_event(Some(&self.source), mac, down).unwrap();
        if phase.is_none() {
            CGEvent::set_type(Some(&event), CGEventType::FlagsChanged);
        }
        CGEvent::set_flags(Some(&event), CGEventFlags::from_bits_retain(flags));
        if phase == Some(EventKind::Repeat) {
            CGEvent::set_integer_value_field(
                Some(&event),
                CGEventField::KeyboardEventAutorepeat,
                1,
            );
        }
        dispatch(&self.tap, CGEvent::r#type(Some(&event)), &event)
    }

    // Compare against the portable model, then feed the actual callback's
    // event to the service. Missing events fail immediately, without a wait.
    pub(crate) fn key(
        &self,
        mac: u16,
        phase: Option<EventKind>,
        flags: u64,
        expected: &RawKeyEvent,
        reserved: bool,
    ) -> RawKeyEvent {
        assert_eq!(self.send(mac, phase, flags), reserved);
        let raw = self
            .tap
            .backlog
            .try_recv()
            .expect("Quartz callback lost a key");
        assert_eq!(
            (raw.raw_code, raw.kind, raw.modifiers),
            (expected.raw_code, expected.kind, expected.modifiers),
            "Quartz key {mac:#x} flags {flags:#x}"
        );
        raw
    }
}

struct RecordingInjector {
    mac: MacInjector,
    recorder: MockInjector,
}

impl InputInjector for RecordingInjector {
    fn set_layout_context(&mut self, layouts: &[Layout], current: LayoutId) {
        self.mac.set_layout_context(layouts, current);
        self.recorder.set_layout_context(layouts, current);
    }

    fn validate_text(&self, layout: &Layout, text: &str) -> Result<(), PlatformError> {
        self.mac.validate_text(layout, text)
    }

    fn replace(
        &mut self,
        count: u32,
        text: &str,
        check_input: &dyn Fn() -> Result<(), PlatformError>,
        check_field: &mut dyn FnMut() -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let map = self.mac.map.as_ref().expect("missing injector layout");
        let events = replacement_events(&source(), map, count, text)?;
        check_fields(&events, map, count, text);
        self.recorder.replace(count, text, check_input, check_field)
    }
}

fn check_fields(events: &[CFRetained<CGEvent>], map: &LayoutMap, count: u32, text: &str) {
    let count = count as usize;
    assert_eq!(events.len(), 2 * (count + text.chars().count()));
    let expected = std::iter::repeat_n(None, count).chain(text.chars().map(Some));
    for (pair, ch) in events.chunks_exact(2).zip(expected) {
        for (event, ty) in pair.iter().zip([CGEventType::KeyDown, CGEventType::KeyUp]) {
            let field = |key| CGEvent::integer_value_field(Some(event), key);
            assert_eq!(CGEvent::r#type(Some(event)), ty);
            assert_eq!(field(CGEventField::EventSourceUserData), OWN_EVENT);
            let mac = u16::try_from(field(CGEventField::KeyboardEventKeycode)).unwrap();
            let flags = CGEvent::flags(Some(event));
            assert!(!flags.intersects(
                CGEventFlags::MaskControl
                    | CGEventFlags::MaskAlternate
                    | CGEventFlags::MaskCommand
                    | CGEventFlags::MaskAlphaShift
            ));
            let shift = flags.contains(CGEventFlags::MaskShift);
            if let Some(ch) = ch {
                assert_eq!(map.decode(physical_code(mac).unwrap(), shift), Some(ch));
            } else {
                assert_eq!(mac, 0x33);
                assert!(!shift);
            }
            let mut units = [0u16; 2];
            let mut len = 0;
            // SAFETY: the two writable UTF-16 slots and length output are live
            // for the call. A scalar needs at most one surrogate pair.
            unsafe {
                CGEvent::keyboard_get_unicode_string(
                    Some(event),
                    units.len() as _,
                    &mut len,
                    units.as_mut_ptr(),
                )
            }
            let expected = ch.unwrap_or('\x7f');
            assert_eq!(&units[..len as usize], expected.encode_utf16(&mut [0; 2]));
        }
    }
}

#[test]
fn selection_reuses_the_shift_level_and_utf16_without_an_erasing_prefix() {
    if !window_server() {
        return;
    }
    let source = source();
    let mut map = LayoutMap::new();
    map.insert(34, 'п', 'П');
    // A non-BMP scalar occupies two code units but one keyboard event pair.
    map.insert(35, '𐐨', '𐐀');
    for count in [0, 1] {
        let events = replacement_events(&source, &map, count, "П𐐨").unwrap();
        check_fields(&events, &map, count, "П𐐨");
        let tap = Tap::new(Arc::default(), 1);
        for event in events {
            assert!(!dispatch(&tap, CGEvent::r#type(Some(&event)), &event));
        }
        assert!(tap.backlog.is_empty());
    }
    assert!(replacement_events(&source, &map, 0, "").is_err());
    assert!(replacement_events(&source, &map, 7, "П?").is_err());
}

#[test]
fn overlapping_shifts_and_locked_text_use_the_quartz_flags_changed_path() {
    use EventKind::{Press, Release};
    if !window_server() {
        return;
    }
    let q = Quartz {
        source: source(),
        tap: Tap::new(Arc::new(AtomicU32::new(88)), 1),
    };
    let shift = CGEventFlags::MaskShift.bits();
    let lock = CGEventFlags::MaskAlphaShift.bits();
    // The Shift aggregate flag stays set after releasing the left key.
    // While Caps is latched even the reserved F12 must pass to the app.
    for (mac, phase, flags, code, kind) in [
        (0x38, None, shift | 2, 42, Press),
        (0x3c, None, shift | 6, 54, Press),
        (0x38, None, shift | 4, 42, Release),
        (0x3c, None, 0, 54, Release),
        (0x39, None, lock, 58, Press),
        (0x05, Some(Press), lock, 0, Press),
        (0x05, Some(Release), lock, 0, Press),
        (0x6f, Some(Press), lock, 0, Press),
        (0x6f, Some(Release), lock, 0, Press),
        (0x39, None, 0, 58, Release),
    ] {
        assert!(!q.send(mac, phase, flags));
        let raw = q.tap.backlog.try_recv().unwrap();
        assert_eq!((raw.raw_code, raw.kind), (code, kind));
    }
}

#[test]
fn option_flags_changed_preserve_both_sides_and_pass_shortcuts_through() {
    use EventKind::{Press, Release};
    if !window_server() {
        return;
    }
    let q = Quartz {
        source: source(),
        tap: Tap::new(Arc::new(AtomicU32::new(88)), 1),
    };
    let option = CGEventFlags::MaskAlternate.bits();
    // Right Option up keeps ALT set until the other side is released.
    // Even a reserved F12 belongs to the foreground app during the chord.
    for (mac, phase, flags, code, kind) in [
        (0x3d, None, option | 0x40, 100, Press),
        (0x3a, None, option | 0x60, 56, Press),
        (0x3d, None, option | 0x20, 100, Release),
        (0x6f, Some(Press), option | 0x20, 88, Press),
        (0x6f, Some(Release), option | 0x20, 88, Release),
        (0x3a, None, 0, 56, Release),
        (0x3d, None, option, 100, Press),
        (0x3d, None, 0, 100, Release),
    ] {
        assert!(!q.send(mac, phase, flags));
        let raw = q.tap.backlog.try_recv().unwrap();
        assert_eq!((raw.raw_code, raw.kind), (code, kind));
        assert_eq!(raw.modifiers.contains(ModState::ALT), flags != 0);
    }
}

#[test]
fn macbook_fn_and_repeats_keep_the_original_reservation_until_key_up() {
    if !window_server() {
        return;
    }
    let q = Quartz {
        source: source(),
        tap: Tap::new(Arc::default(), 1),
    };
    store_shortcuts(
        &q.tap.shortcut,
        Shortcuts {
            word: Some(88),
            case: Some(119),
        },
    );
    let function = CGEventFlags::MaskSecondaryFn.bits();
    let shift = CGEventFlags::MaskShift.bits() | 2;
    assert!(!q.send(0x3f, None, function));
    assert!(q.tap.backlog.is_empty());
    // Fn+Shift+F12 is undo. The same Shift chord with the case key must
    // stay available to the foreground app.
    for (mac, code, reserved) in [(0x71, 119, false), (0x6f, 88, true)] {
        for phase in [EventKind::Press, EventKind::Repeat, EventKind::Release] {
            assert_eq!(q.send(mac, Some(phase), function | shift), reserved);
            let raw = q.tap.backlog.try_recv().unwrap();
            assert_eq!(
                (raw.raw_code, raw.kind, raw.modifiers),
                (code, phase, ModState::SHIFT)
            );
        }
    }
    assert!(!q.send(0x3f, None, 0));
    assert!(q.tap.backlog.is_empty());
}

#[test]
fn only_a_timeout_with_current_access_can_reenable_the_tap() {
    let timeout = CGEventType::TapDisabledByTimeout;
    let denied = CGEventType::TapDisabledByUserInput;
    let mut enabled = 0;
    let result = recover_tap(denied, || panic!("user disabled tap"), || enabled += 1);
    assert!(result.is_err());
    let revoked = || Err(PlatformError::PermissionDenied("revoked".into()));
    let result = recover_tap(timeout, revoked, || enabled += 1);
    assert!(matches!(result, Err(PlatformError::PermissionDenied(_))));
    assert_eq!(enabled, 0);
    recover_tap(timeout, || Ok(()), || enabled += 1).unwrap();
    assert_eq!(enabled, 1);
}

#[test]
fn interruption_in_the_second_batch_delivers_only_complete_quartz_pairs() {
    if !window_server() {
        return;
    }
    let source = source();
    let mut map = LayoutMap::new();
    map.insert(34, 'п', 'П');
    let events = replacement_events(&source, &map, 12, "пПпПпПпПпПпП").unwrap();
    let tap = Tap::new(Arc::default(), 8);
    let mut delivered = Vec::new();
    let result = post_batches(
        &events,
        || Ok(()),
        &|| {
            if tap.backlog.is_empty() {
                return Ok(());
            }
            Err(PlatformError::InputQueued)
        },
        |event| {
            let ty = CGEvent::r#type(Some(event));
            assert!(!dispatch(&tap, ty, event));
            delivered.push(ty);
            if delivered.len() == 35 {
                // Simulate a tap timeout between this key's down and up.
                assert!(!dispatch(&tap, CGEventType::TapDisabledByTimeout, event));
            }
        },
    );
    assert!(matches!(result, Err(PlatformError::InputQueued)));
    assert_eq!(delivered.len(), 36);
    for pair in delivered.chunks_exact(2) {
        assert_eq!(pair, [CGEventType::KeyDown, CGEventType::KeyUp]);
    }
    assert_eq!(tap.backlog.try_recv().unwrap().raw_code, 0);
    assert!(tap.backlog.is_empty());
}

#[test]
fn a_second_timeout_cannot_undo_an_explicit_tap_disable() {
    if !window_server() {
        return;
    }
    let q = Quartz {
        source: source(),
        tap: Tap::new(Arc::new(AtomicU32::new(88)), 4),
    };
    let event = CGEvent::new_keyboard_event(Some(&q.source), 0x6f, true).unwrap();
    let timeout = CGEventType::TapDisabledByTimeout;
    let denied = CGEventType::TapDisabledByUserInput;
    for reason in [timeout, denied, timeout] {
        assert!(!dispatch(&q.tap, reason, &event));
        assert!(!q.send(0x6f, Some(EventKind::Press), 0));
    }
    assert_eq!(q.tap.disabled.get(), Some(denied));
    assert_eq!(q.tap.backlog.try_recv().unwrap().raw_code, 0);
    assert!(q.tap.backlog.is_empty());
}

#[test]
fn overflow_and_disabling_the_tap_drop_stale_keys_and_button_history() {
    if !window_server() {
        return;
    }
    let q = Quartz {
        source: source(),
        tap: Tap::new(Arc::new(AtomicU32::new(88)), 1),
    };
    assert!(q.send(0x6f, Some(EventKind::Press), 0));
    assert!(!q.send(0x6f, Some(EventKind::Repeat), 0));
    assert_eq!(q.tap.backlog.try_recv().unwrap().raw_code, 0);
    assert!(!q.send(0x6f, Some(EventKind::Release), 0));
    assert_eq!(q.tap.backlog.try_recv().unwrap().kind, EventKind::Release);

    for (ty, kind) in [
        (CGEventType::LeftMouseDown, EventKind::Press),
        (CGEventType::LeftMouseUp, EventKind::Release),
    ] {
        let event =
            CGEvent::new_mouse_event(Some(&q.source), ty, Default::default(), CGMouseButton::Left)
                .unwrap();
        assert!(!dispatch(&q.tap, CGEvent::r#type(Some(&event)), &event));
        let raw = q.tap.backlog.try_recv().unwrap();
        assert_eq!((raw.raw_code, raw.kind), (RawKeyEvent::POINTER, kind));
    }
    let event =
        CGEvent::new_scroll_wheel_event2(Some(&q.source), CGScrollEventUnit::Line, 1, 1, 0, 0)
            .unwrap();
    assert!(!dispatch(&q.tap, CGEvent::r#type(Some(&event)), &event));
    assert_eq!(
        q.tap.backlog.try_recv().unwrap().raw_code,
        RawKeyEvent::POINTER
    );
    for reason in [
        CGEventType::TapDisabledByTimeout,
        CGEventType::TapDisabledByUserInput,
    ] {
        assert!(q.send(0x6f, Some(EventKind::Press), 0));
        assert!(!dispatch(&q.tap, reason, &event));
        assert_eq!(q.tap.disabled.take(), Some(reason));
        assert_eq!(q.tap.backlog.try_recv().unwrap().raw_code, 0);
        assert!(q.tap.backlog.is_empty());
        assert!(!q.send(0x6f, Some(EventKind::Release), 0));
        assert_eq!(q.tap.backlog.try_recv().unwrap().kind, EventKind::Release);
    }
}
