use super::*;
use std::os::unix::net::UnixStream;
const EV_ABS: u16 = 0x03;

#[test]
fn modifier_recognition() {
    assert_eq!(mod_bit_for(KEY_LEFTSHIFT), Some(ModState::SHIFT));
    assert_eq!(mod_bit_for(KEY_LEFTCTRL), Some(ModState::CTRL));
    assert_eq!(mod_bit_for(KEY_LEFTMETA), Some(ModState::META));
    assert_eq!(mod_bit_for(99), None);
}

#[test]
fn bit_helper() {
    let buf = [0b0000_0010u8, 0u8, 0b0001_0000u8];
    assert!(!bit_is_set(&buf, 0));
    assert!(bit_is_set(&buf, 1));
    assert!(!bit_is_set(&buf, 7));
    assert!(bit_is_set(&buf, 16 + 4));
}

#[test]
fn letters_are_not_modifier_keys() {
    assert_eq!(mod_bit_for(16), None);
    assert_eq!(mod_bit_for(KEY_LEFTSHIFT), Some(ModState::SHIFT));
}

fn bitmap(bits: impl IntoIterator<Item = usize>) -> Vec<u8> {
    let bits: Vec<usize> = bits.into_iter().collect();
    let len = bits.iter().copied().max().map_or(1, |max| max / 8 + 1);
    let mut bitmap = vec![0; len];
    for bit in bits {
        bitmap[bit / 8] |= 1 << (bit % 8);
    }
    bitmap
}

fn typing_key_bits() -> Vec<u8> {
    bitmap(
        [KEY_SPACE as usize, KEY_ENTER as usize]
            .into_iter()
            .chain(ALPHABETIC_KEY_CODES.into_iter().map(usize::from)),
    )
}

#[test]
fn composite_keychron_capabilities_are_accepted() {
    let event_types = bitmap([EV_KEY as usize, EV_REL as usize, EV_ABS as usize]);

    assert_eq!(
        classify_typing_device("Keychron Q1 Max Keyboard", &event_types, &typing_key_bits()),
        Ok(())
    );
}

#[test]
fn ordinary_mouse_is_rejected_by_positive_typing_predicate() {
    let event_types = bitmap([EV_KEY as usize, EV_REL as usize]);
    let mouse_buttons = bitmap([BTN_MOUSE as usize]);

    assert_eq!(
        classify_typing_device("USB Optical Mouse", &event_types, &mouse_buttons),
        Err(EvdevRejectionReason::MissingSpace)
    );
}

#[test]
fn composite_typing_keyboard_with_pointer_buttons_is_accepted() {
    let event_types = bitmap([EV_KEY as usize, EV_REL as usize, EV_ABS as usize]);
    let pointer_buttons = [BTN_MOUSE, BTN_MOUSE + 1, BTN_MOUSE + 2];
    let key_bits = bitmap(
        [KEY_SPACE as usize, KEY_ENTER as usize]
            .into_iter()
            .chain(ALPHABETIC_KEY_CODES.into_iter().map(usize::from))
            .chain(pointer_buttons.into_iter().map(usize::from)),
    );

    assert_eq!(
        classify_typing_device("Razer DeathAdder V4 Pro", &event_types, &key_bits),
        Ok(())
    );
}

#[test]
fn udev_identified_primary_mouse_is_not_a_typing_keyboard() {
    let event_types = bitmap([EV_KEY as usize, EV_REL as usize]);
    let pointer_buttons = [
        BTN_MOUSE,
        BTN_MOUSE + 1,
        BTN_MOUSE + 2,
        BTN_MOUSE + 3,
        BTN_MOUSE + 4,
        BTN_MOUSE + 5,
    ];
    let key_bits = bitmap(
        [KEY_SPACE as usize, KEY_ENTER as usize]
            .into_iter()
            .chain(ALPHABETIC_KEY_CODES.into_iter().map(usize::from))
            .chain(pointer_buttons.into_iter().map(usize::from)),
    );

    assert_eq!(
        classify_discovered_device(
            "Razer DeathAdder V4 Pro",
            &event_types,
            &key_bits,
            &bitmap([REL_X as usize, REL_Y as usize]),
            Some(UdevInputProperties {
                mouse: true,
                ..Default::default()
            }),
            None,
        ),
        Err(EvdevRejectionReason::PrimaryRelativeMouse)
    );
}

#[test]
fn typing_composite_is_admitted_without_primary_mouse_udev_role() {
    let event_types = bitmap([EV_KEY as usize, EV_REL as usize]);
    let pointer_buttons = [
        BTN_MOUSE,
        BTN_MOUSE + 1,
        BTN_MOUSE + 2,
        BTN_MOUSE + 3,
        BTN_MOUSE + 4,
        BTN_MOUSE + 5,
    ];
    let key_bits = bitmap(
        [KEY_SPACE as usize, KEY_ENTER as usize]
            .into_iter()
            .chain(ALPHABETIC_KEY_CODES.into_iter().map(usize::from))
            .chain(pointer_buttons.into_iter().map(usize::from)),
    );
    let rel_bits = bitmap([REL_X as usize, REL_Y as usize]);

    assert_eq!(
        classify_discovered_device(
            "keyboard with TrackPoint",
            &event_types,
            &key_bits,
            &rel_bits,
            None,
            None,
        ),
        Ok(())
    );
    assert_eq!(
        classify_discovered_device(
            "keyboard with TrackPoint",
            &event_types,
            &key_bits,
            &rel_bits,
            Some(UdevInputProperties {
                keyboard: true,
                pointing_stick: true,
                mouse: true,
                ..Default::default()
            }),
            None,
        ),
        Ok(())
    );
}

#[test]
fn udev_properties_parse_and_keep_keychron_keyboard_admitted() {
    let keychron = parse_udev_input_properties("E:ID_INPUT=1\nE:ID_INPUT_KEYBOARD=1\n", "seat0");
    assert_eq!(
        keychron,
        UdevInputProperties {
            keyboard: true,
            ..Default::default()
        }
    );
    let mouse = parse_udev_input_properties("E:ID_INPUT_MOUSE=1\n", "seat0");
    assert!(mouse.mouse);
    assert!(!mouse.keyboard);

    let event_types = bitmap([EV_KEY as usize, EV_REL as usize]);
    assert_eq!(
        classify_discovered_device(
            "Keychron Q1 Max Keyboard",
            &event_types,
            &typing_key_bits(),
            &bitmap([6]),
            Some(keychron),
            None,
        ),
        Ok(())
    );
}

fn empty_reader() -> EvdevReader {
    let session = SessionAccess::unmanaged();
    EvdevReader {
        devices: Vec::new(),
        pending: VecDeque::new(),
        input_dir: std::env::temp_dir(),
        quarantined_until: HashMap::new(),
        next_reconcile_at: Instant::now() + Duration::from_secs(60),
        last_errors: Vec::new(),
        wake: session_waker(&session).unwrap(),
        grant: session.grant(),
        session,
        started: false,
    }
}

fn key_event(code: u16, value: i32) -> input_event {
    input_event {
        time: libc::timeval {
            tv_sec: 0,
            tv_usec: 0,
        },
        type_: EV_KEY,
        code,
        value,
    }
}

fn test_device(path: PathBuf) -> Device {
    Device {
        file: File::open("/dev/null").unwrap(),
        path,
        role: DeviceRole::Keyboard(HeldModifiers::default()),
        dropped: false,
        seat_record: None,
    }
}

fn accepted_scan(path: PathBuf) -> DiscoveryScan {
    DiscoveryScan {
        keyboards: 1,
        devices: vec![test_device(path)],
        ..Default::default()
    }
}

fn blocked_scan(path: PathBuf) -> DiscoveryScan {
    DiscoveryScan {
        errors: vec![EvdevDeviceError {
            path,
            permission_denied: false,
            message: "synthetic probe failure".into(),
        }],
        ..Default::default()
    }
}

fn stroke(device: &mut Device, code: u16, value: i32) -> Option<RawKeyEvent> {
    device.translate(key_event(code, value), Instant::now())
}

#[test]
fn clicks_invalidate_text_without_forwarding_pointer_codes() {
    let mut device = test_device(PathBuf::from("composite"));
    for code in [BTN_MOUSE, BTN_MOUSE + 1, BTN_JOYSTICK - 1, BTN_TOUCH] {
        assert!(has_pointer_buttons(&bitmap([usize::from(code)])));
        let click = stroke(&mut device, code, 1).unwrap();
        assert_eq!(click.raw_code, RawKeyEvent::POINTER);
        assert_eq!(
            stroke(&mut device, code, 0).map(|ev| ev.kind),
            matches!(code, BTN_MOUSE | BTN_TOUCH).then_some(EventKind::Release)
        );
        assert!(stroke(&mut device, code, 2).is_none());
    }
    let letter = stroke(&mut device, KEY_A, 1).unwrap();
    assert_eq!(letter.raw_code, u32::from(KEY_A));
    assert_eq!(letter.kind, EventKind::Press);
    device.role = DeviceRole::Pointer;
    assert!(stroke(&mut device, KEY_A, 1).is_none());
    assert_eq!(
        stroke(&mut device, BTN_MOUSE, 1).unwrap().raw_code,
        RawKeyEvent::POINTER
    );
}

#[test]
fn overlapping_modifier_keys_preserve_the_other_side_and_emit_current_state() {
    let mut device = test_device(PathBuf::from("modifiers"));
    for (left, right, bit) in [
        (KEY_LEFTSHIFT, KEY_RIGHTSHIFT, ModState::SHIFT),
        (KEY_LEFTCTRL, KEY_RIGHTCTRL, ModState::CTRL),
        (KEY_LEFTALT, KEY_RIGHTALT, ModState::ALT),
        (KEY_LEFTMETA, KEY_RIGHTMETA, ModState::META),
    ] {
        let press = stroke(&mut device, left, 1).unwrap();
        assert_eq!(press.kind, EventKind::Press);
        assert_eq!(press.modifiers, bit);
        stroke(&mut device, right, 1);
        assert!(stroke(&mut device, right, 2).is_none());
        assert_eq!(stroke(&mut device, right, 0).unwrap().modifiers, bit);
        assert_eq!(stroke(&mut device, KEY_A, 1).unwrap().modifiers, bit);
        let release = stroke(&mut device, left, 0).unwrap();
        assert_eq!(release.kind, EventKind::Release);
        assert!(release.modifiers.is_empty());
    }
}

#[test]
fn ordinary_repeats_are_distinct_from_modifier_repeats_and_bad_values() {
    let mut device = test_device(PathBuf::from("repeat"));
    assert_eq!(
        stroke(&mut device, KEY_CAPSLOCK, 1).unwrap().raw_code,
        u32::from(KEY_CAPSLOCK)
    );
    assert!(stroke(&mut device, KEY_CAPSLOCK, 2).is_none());
    assert!(stroke(&mut device, KEY_CAPSLOCK, 0)
        .unwrap()
        .modifiers
        .is_empty());
    assert_eq!(
        stroke(&mut device, KEY_B, 2).unwrap().kind,
        EventKind::Repeat
    );
    assert!(stroke(&mut device, KEY_B, 3).is_none());
    assert!(stroke(&mut device, KEY_RESERVED, 1).is_none());
}

#[test]
fn modifiers_are_isolated_per_device_and_disappear_with_disconnect() {
    let mut reader = empty_reader();
    reader.devices.push(test_device(PathBuf::from("first")));
    reader.devices.push(test_device(PathBuf::from("second")));
    stroke(&mut reader.devices[0], KEY_LEFTCTRL, 1);
    assert!(stroke(&mut reader.devices[1], KEY_A, 1)
        .unwrap()
        .modifiers
        .is_empty());
    reader.remove_devices(vec![0]);
    assert_eq!(reader.poll(Duration::ZERO).unwrap().unwrap().raw_code, 0);
    assert!(stroke(&mut reader.devices[0], KEY_B, 1)
        .unwrap()
        .modifiers
        .is_empty());
}

fn syn_event(code: u16) -> input_event {
    input_event {
        type_: EV_SYN,
        ..key_event(code, 0)
    }
}

#[test]
fn syn_dropped_discards_until_report_and_restores_live_modifiers() {
    let mut device = test_device(PathBuf::from("overrun"));
    stroke(&mut device, KEY_LEFTCTRL, 1);
    let mut pending = VecDeque::new();
    let clock = EventClock::now();
    device
        .queue_batch(
            &[
                syn_event(SYN_DROPPED),
                key_event(KEY_CAPSLOCK, 1),
                key_event(KEY_A, 1),
            ],
            &clock,
            &mut pending,
            |_| panic!("snapshot before SYN_REPORT"),
        )
        .unwrap();
    assert_eq!(pending.pop_front().unwrap().raw_code, 0);
    let keys = bitmap([usize::from(KEY_RIGHTSHIFT), usize::from(KEY_A)]);
    device
        .queue_batch(
            &[
                key_event(BTN_MOUSE, 1),
                syn_event(SYN_REPORT),
                key_event(KEY_LEFTCTRL, 1),
            ],
            &clock,
            &mut pending,
            |_| Ok(HeldModifiers::from_bitmap(&keys)),
        )
        .unwrap();
    assert!(
        pending.is_empty(),
        "events predating the snapshot must be discarded"
    );
    assert!(!device.dropped);
    assert_eq!(
        stroke(&mut device, KEY_B, 1).unwrap().modifiers,
        ModState::SHIFT
    );
    assert!(stroke(&mut device, KEY_RIGHTSHIFT, 0)
        .unwrap()
        .modifiers
        .is_empty());
}

#[test]
fn only_a_real_report_after_the_last_overrun_can_end_resync() {
    let clock = EventClock::now();
    for other in [key_event(0, 0), syn_event(2)] {
        let mut device = test_device("overrun".into());
        let mut pending = VecDeque::new();
        device
            .queue_batch(
                &[
                    syn_event(SYN_DROPPED),
                    syn_event(SYN_REPORT),
                    syn_event(SYN_DROPPED),
                    other,
                ],
                &clock,
                &mut pending,
                |_| panic!("no SYN_REPORT since the last loss"),
            )
            .unwrap();
        assert!(device.dropped);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].raw_code, 0);
    }
}

#[test]
fn pointer_resync_never_queries_keyboard_state() {
    let mut pointer = test_device("pointer".into());
    pointer.role = DeviceRole::Pointer;
    let mut pending = VecDeque::new();
    pointer
        .queue_batch(
            &[syn_event(SYN_DROPPED), syn_event(SYN_REPORT)],
            &EventClock::now(),
            &mut pending,
            |_| panic!("unexpected key query"),
        )
        .unwrap();
    assert_eq!(pending.pop_front().unwrap().raw_code, 0);
    assert!(!pointer.dropped);
    assert_eq!(
        stroke(&mut pointer, BTN_TOUCH, 1).unwrap().raw_code,
        RawKeyEvent::POINTER
    );
}

#[test]
fn device_names_are_lossy_and_safe_for_terminal_output() {
    assert_eq!(device_name(b"Keyboard\x1b\n\xff\0junk"), "Keyboard\u{fffd}");
    assert_eq!(
        device_name(b"kbd53-virtual-keyboard\0\0"),
        VIRTUAL_DEVICE_NAME
    );
}

#[test]
fn input_seat_defaults_to_seat0_and_respects_explicit_udev_assignment() {
    assert!(!parse_udev_input_properties("", "").other_seat);
    assert!(parse_udev_input_properties("", "seat1").other_seat);
    assert!(parse_udev_input_properties("E:ID_SEAT=seat1", "seat0").other_seat);
    assert!(!parse_udev_input_properties("E:ID_SEAT=seat1", "seat1").other_seat);
}

#[test]
fn wait_for_udev_to_publish_a_new_device_before_assuming_seat0() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("data");
    let probe = |seat| read_udev_input_properties(&database, 0, seat);
    assert!(probe("seat0").is_some());
    assert!(probe("seat1").is_none());
    std::fs::create_dir(&database).unwrap();
    assert!(probe("seat0").is_none());
    std::fs::write(database.join("c0:0"), "E:ID_SEAT=seat1\n").unwrap();
    assert!(probe("seat0").is_none());
    assert!(probe("seat1").is_some());
}

#[test]
fn reassigning_a_keyboard_invalidates_the_fd_before_another_event_can_be_read() {
    for idle in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path();
        let entry = database.join("c0:0");
        std::fs::write(&entry, "E:ID_INPUT_KEYBOARD=1\n").unwrap();
        let (mut device, mut writer) = stream_device("keyboard".into());
        device.seat_record = read_udev_input_properties(database, 0, "seat0").unwrap().1;
        assert!(device.seat_current());
        let mut reader = empty_reader();
        reader.input_dir = database.to_path_buf();
        reader.devices.push(device);
        let new = database.join("replacement");
        std::fs::write(&new, "E:ID_SEAT=seat1\n").unwrap();
        std::fs::rename(new, &entry).unwrap();
        if idle {
            reader.next_reconcile_at = Instant::now();
        } else {
            writer.write_all(&event_bytes(key_event(KEY_A, 1))).unwrap();
        }
        assert_eq!(reader.poll(Duration::ZERO).unwrap().unwrap().raw_code, 0);
        assert!(reader.devices.is_empty());
        assert!(reader.pending.is_empty());
    }
}

#[test]
fn event_age_is_preserved_and_invalid_timestamps_use_capture_time() {
    let now = Instant::now();
    let clock = EventClock {
        now,
        realtime: Duration::from_secs(12),
    };
    let timestamp = |sec, micros| {
        clock.timestamp(libc::timeval {
            tv_sec: sec,
            tv_usec: micros,
        })
    };
    assert_eq!(timestamp(10, 500_000), now - Duration::from_millis(1500));
    assert_eq!(timestamp(0, 0), now);
    assert_eq!(timestamp(13, 0), now);
    assert_eq!(timestamp(10, -1), now);
    assert_eq!(timestamp(10, 1_000_000), now);
}

fn keyboard_role() -> InputNodeRole {
    InputNodeRole {
        properties: UdevInputProperties {
            keyboard: true,
            ..Default::default()
        },
        has_rel_xy: false,
    }
}

fn mouse_role() -> InputNodeRole {
    InputNodeRole {
        properties: UdevInputProperties {
            mouse: true,
            ..Default::default()
        },
        has_rel_xy: true,
    }
}

fn mixed_role() -> InputNodeRole {
    let mut role = mouse_role();
    role.properties.keyboard = true;
    role
}

fn composite_roles() -> [InputNodeRole; 2] {
    let mut touchpad = mouse_role();
    touchpad.properties.touchpad = true;
    let mut trackpoint = mouse_role();
    trackpoint.properties.pointing_stick = true;
    [touchpad, trackpoint]
}

fn classify_roles(
    current: Option<InputNodeRole>,
    siblings: &[InputNodeRole],
) -> Result<(), EvdevRejectionReason> {
    let axes = if current.is_some_and(|role| role.has_rel_xy) {
        bitmap([usize::from(REL_X), usize::from(REL_Y)])
    } else {
        Vec::new()
    };
    classify_discovered_device(
        "typing candidate",
        &bitmap([usize::from(EV_KEY), usize::from(EV_REL)]),
        &typing_key_bits(),
        &axes,
        current.map(|role| role.properties),
        (!siblings.is_empty()).then_some(siblings),
    )
}

#[test]
fn mouse_only_physical_role_does_not_reject_typing_candidate() {
    let keyboard = keyboard_role();
    assert_eq!(
        classify_roles(Some(keyboard), &[keyboard, mouse_role()]),
        Ok(())
    );
}

#[test]
fn mixed_keyboard_primary_mouse_physical_role_rejects_typing_candidate() {
    let keyboard = keyboard_role();
    assert_eq!(
        classify_roles(Some(keyboard), &[keyboard, mixed_role()]),
        Err(EvdevRejectionReason::PrimaryRelativeMouse)
    );
}

#[test]
fn virtual_remapper_with_pointer_axes_is_a_keyboard() {
    let mut remapper = mixed_role();
    remapper.properties.virtual_input = true;
    assert_eq!(classify_roles(Some(remapper), &[]), Ok(()));
    let mut pointer = mouse_role();
    pointer.properties.virtual_input = true;
    assert_eq!(
        classify_roles(Some(pointer), &[]),
        Err(EvdevRejectionReason::PrimaryRelativeMouse)
    );
}

#[test]
fn current_primary_mouse_is_rejected_with_or_without_keyboard_role() {
    for role in [mouse_role(), mixed_role()] {
        assert_eq!(
            classify_roles(Some(role), &[]),
            Err(EvdevRejectionReason::PrimaryRelativeMouse)
        );
    }
}

#[test]
fn composite_role_does_not_mask_current_primary_mouse() {
    for composite in composite_roles() {
        assert_eq!(
            classify_roles(Some(mouse_role()), &[composite]),
            Err(EvdevRejectionReason::PrimaryRelativeMouse)
        );
    }
}

#[test]
fn composite_role_does_not_mask_mixed_primary_mouse_physical_role() {
    let keyboard = keyboard_role();
    for composite in composite_roles() {
        assert_eq!(
            classify_roles(Some(keyboard), &[keyboard, composite, mixed_role()]),
            Err(EvdevRejectionReason::PrimaryRelativeMouse)
        );
    }
}

#[test]
fn missing_current_metadata_does_not_mask_mixed_physical_role() {
    assert_eq!(
        classify_roles(None, &[mixed_role()]),
        Err(EvdevRejectionReason::PrimaryRelativeMouse)
    );
}

#[test]
fn physical_touchpad_or_trackpoint_composite_remains_typing_capable() {
    for composite in composite_roles() {
        assert_eq!(classify_roles(Some(keyboard_role()), &[composite]), Ok(()));
        assert_eq!(classify_roles(Some(composite), &[]), Ok(()));
    }
    // Missing udev/sysfs metadata leaves the typing predicate authoritative.
    assert_eq!(classify_roles(None, &[]), Ok(()));
}

#[test]
fn dead_poll_masks_and_device_gone_errnos_are_explicit() {
    for mask in [libc::POLLHUP, libc::POLLERR, libc::POLLNVAL] {
        assert!(dead_revents(mask));
    }
    assert!(!dead_revents(libc::POLLIN));
    for errno in [libc::ENODEV, libc::ENXIO, libc::EIO] {
        assert!(is_device_gone_error(&std::io::Error::from_raw_os_error(
            errno
        )));
    }
    for errno in [libc::EPERM, libc::EACCES, libc::EBADF, libc::EINVAL] {
        assert!(!is_device_gone_error(&std::io::Error::from_raw_os_error(
            errno
        )));
    }
}

fn stream_device(path: PathBuf) -> (Device, UnixStream) {
    use std::os::fd::OwnedFd;
    let (reader, writer) = UnixStream::pair().unwrap();
    let device = Device {
        file: File::from(OwnedFd::from(reader)),
        ..test_device(path)
    };
    (device, writer)
}

fn event_bytes(ev: input_event) -> Vec<u8> {
    [
        ev.time.tv_sec.to_ne_bytes().as_slice(),
        ev.time.tv_usec.to_ne_bytes().as_slice(),
        ev.type_.to_ne_bytes().as_slice(),
        ev.code.to_ne_bytes().as_slice(),
        ev.value.to_ne_bytes().as_slice(),
    ]
    .concat()
}

#[test]
fn a_quiet_sibling_is_not_read_when_another_keyboard_woke_poll() {
    use std::io::Write;
    let mut reader = empty_reader();
    let (queued, mut writer) = stream_device("deferred".into());
    writer.write_all(&event_bytes(key_event(KEY_A, 1))).unwrap();
    let mut poll = [libc::pollfd {
        fd: queued.file.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }];
    reader.devices.push(queued);
    reader.process_polled_devices(&poll);
    assert!(reader.pending.is_empty());
    poll[0].revents = libc::POLLIN;
    reader.process_polled_devices(&poll);
    assert_eq!(
        reader.pending.pop_front().unwrap().raw_code,
        u32::from(KEY_A)
    );
}

#[test]
fn hup_err_and_nval_masks_remove_their_devices_from_the_poll_batch() {
    let mut reader = empty_reader();
    let mut pollfds = Vec::new();
    for (index, revents) in [libc::POLLHUP, libc::POLLERR, libc::POLLNVAL]
        .into_iter()
        .enumerate()
    {
        let device = test_device(format!("event{index}").into());
        pollfds.push(libc::pollfd {
            fd: device.file.as_raw_fd(),
            events: libc::POLLIN,
            revents,
        });
        reader.devices.push(device);
    }
    reader.process_polled_devices(&pollfds);
    assert!(reader.devices.is_empty());
    assert_eq!(reader.quarantined_until.len(), 3);
    assert_eq!(reader.poll(Duration::ZERO).unwrap().unwrap().raw_code, 0);
}

#[test]
fn hup_on_one_fd_keeps_same_poll_batch_event_from_healthy_sibling() {
    use std::io::Write;
    let (dead, disconnected) = stream_device("dead".into());
    let (healthy, mut writer) = stream_device("healthy".into());
    drop(disconnected);
    writer.write_all(&event_bytes(key_event(KEY_A, 1))).unwrap();
    let mut reader = empty_reader();
    reader.devices.extend([dead, healthy]);
    // Invalidate the stale text, then deliver the healthy key.
    assert_eq!(reader.poll(Duration::ZERO).unwrap().unwrap().raw_code, 0);
    assert_eq!(reader.devices.len(), 1);
    assert_eq!(
        reader.poll(Duration::ZERO).unwrap().unwrap().raw_code,
        u32::from(KEY_A)
    );
    assert!(reader.pending.is_empty());
}

#[test]
fn overrun_suppresses_edits_from_earlier_in_the_unread_batch() {
    use std::io::Write;
    let (keyboard, mut writer) = stream_device("keyboard".into());
    for event in [
        key_event(KEY_A, 1),
        key_event(KEY_SPACE, 1),
        syn_event(SYN_DROPPED),
        key_event(KEY_X, 1),
    ] {
        writer.write_all(&event_bytes(event)).unwrap();
    }
    let mut reader = empty_reader();
    reader.devices.push(keyboard);
    assert_eq!(reader.poll(Duration::ZERO).unwrap().unwrap().raw_code, 0);
    assert!(reader.pending.is_empty());
    assert!(reader.devices[0].dropped);
}

#[test]
fn failed_modifier_resync_drops_only_the_unreliable_batch() {
    use std::io::Write;
    let (stale, mut stale_writer) = stream_device("stale".into());
    let (healthy, mut healthy_writer) = stream_device("healthy".into());
    // A pipe cannot answer EVIOCGKEY. The input preceding the failed
    // resync in this batch must not trigger an edit.
    for event in [
        key_event(KEY_A, 1),
        syn_event(SYN_DROPPED),
        syn_event(SYN_REPORT),
    ] {
        stale_writer.write_all(&event_bytes(event)).unwrap();
    }
    healthy_writer
        .write_all(&event_bytes(key_event(KEY_B, 1)))
        .unwrap();
    let mut reader = empty_reader();
    reader.devices.extend([stale, healthy]);
    assert_eq!(reader.poll(Duration::ZERO).unwrap().unwrap().raw_code, 0);
    assert_eq!(reader.devices.len(), 1);
    assert_eq!(
        reader.poll(Duration::ZERO).unwrap().unwrap().raw_code,
        u32::from(KEY_B)
    );
    assert!(reader.pending.is_empty());
}

#[test]
fn last_keyboard_read_failure_resets_then_accepts_a_replacement() {
    use std::io::Write;
    let (failed, mut writer) = stream_device("failed".into());
    writer.write_all(&[1, 2, 3]).unwrap();
    let mut reader = empty_reader();
    let dir = tempfile::tempdir().unwrap();
    reader.input_dir = dir.path().to_path_buf();
    reader.devices.push(failed);
    assert_eq!(reader.poll(Duration::ZERO).unwrap().unwrap().raw_code, 0);
    assert!(reader.devices.is_empty());
    assert!(reader.poll(Duration::ZERO).unwrap().is_none());
    let (fresh, mut writer) = stream_device("replacement".into());
    reader.devices.push(fresh);
    writer.write_all(&event_bytes(key_event(KEY_A, 1))).unwrap();
    assert_eq!(
        reader.poll(Duration::ZERO).unwrap().unwrap().raw_code,
        u32::from(KEY_A)
    );
}

#[test]
fn pointer_overrun_discards_keyboard_edits_before_the_lost_click() {
    use std::io::Write;
    let (keyboard, mut keys) = stream_device("keyboard".into());
    let (mut pointer, mut clicks) = stream_device("pointer".into());
    pointer.role = DeviceRole::Pointer;
    let clock = EventClock::now();
    let mut old = key_event(KEY_SPACE, 1);
    let mut drop = syn_event(SYN_DROPPED);
    old.time.tv_sec = (clock.realtime.as_secs() - 2) as _;
    drop.time.tv_sec = old.time.tv_sec + 1;
    keys.write_all(&event_bytes(old)).unwrap();
    keys.write_all(&event_bytes(key_event(KEY_B, 1))).unwrap();
    clicks.write_all(&event_bytes(drop)).unwrap();
    let mut reader = empty_reader();
    reader.devices.extend([keyboard, pointer]);
    assert_eq!(reader.poll(Duration::ZERO).unwrap().unwrap().raw_code, 0);
    assert_eq!(
        reader.poll(Duration::ZERO).unwrap().unwrap().raw_code,
        u32::from(KEY_B)
    );
    assert!(reader.pending.is_empty());
}

#[test]
fn click_preceding_a_keystroke_is_delivered_first_across_fds() {
    use std::io::Write;
    let (keyboard, mut keys) = stream_device("keyboard".into());
    let (mut pointer, mut clicks) = stream_device("pointer".into());
    pointer.role = DeviceRole::Pointer;
    let clock = EventClock::now();
    let mut letter = key_event(KEY_A, 1);
    let mut click = key_event(BTN_MOUSE, 1);
    letter.time.tv_sec = (clock.realtime.as_secs() - 1) as _;
    click.time.tv_sec = letter.time.tv_sec - 1;
    keys.write_all(&event_bytes(letter)).unwrap();
    clicks.write_all(&event_bytes(click)).unwrap();
    let mut reader = empty_reader();
    reader.devices.extend([keyboard, pointer]);
    assert_eq!(
        reader.poll(Duration::ZERO).unwrap().unwrap().raw_code,
        RawKeyEvent::POINTER
    );
    assert_eq!(
        reader.poll(Duration::ZERO).unwrap().unwrap().raw_code,
        u32::from(KEY_A)
    );
}

#[test]
fn pointer_only_capture_does_not_hide_unreadable_keyboards() {
    let mut reader = empty_reader();
    let mut pointer = test_device("pointer".into());
    pointer.role = DeviceRole::Pointer;
    reader.devices.push(pointer);
    assert!(reader
        .merge_discovery(blocked_scan("keyboard".into()))
        .is_err());
}

#[test]
fn clean_zero_device_reader_waits_and_reschedules_reconciliation() {
    let unique = format!("kbd53-evdev-test-{}", std::process::id());
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir(&dir).unwrap();
    let mut reader =
        EvdevReader::open_from_directory(dir.clone(), SessionAccess::unmanaged()).unwrap();
    assert!(reader.devices.is_empty());
    reader.next_reconcile_at = Instant::now();
    reader.reconcile_if_due().unwrap();
    assert!(reader.devices.is_empty());
    assert!(reader.next_reconcile_at > Instant::now());
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn pending_login_does_not_open_the_input_directory_until_granted() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input");
    let session = SessionAccess::unmanaged();
    session.set_allowed(false);
    let mut reader = EvdevReader::open_from_directory(input.clone(), session.clone()).unwrap();
    assert!(reader.poll(Duration::ZERO).unwrap().is_none());
    assert!(!reader.started);
    std::fs::create_dir(input).unwrap();
    session.set_allowed(true);
    assert!(reader.poll(Duration::ZERO).unwrap().is_none());
    assert!(reader.started);
}

#[test]
fn idle_worker_wakes_to_close_on_revocation_and_rescans_immediately_on_grant() {
    let dir = tempfile::tempdir().unwrap();
    let mut reader = empty_reader();
    reader.input_dir = dir.path().to_path_buf();
    let (device, mut peer) = stream_device("keyboard".into());
    reader.devices.push(device);
    let start = Instant::now();
    reader.session.set_allowed(false);
    reader.poll_devices(Duration::from_secs(2)).unwrap();
    assert!(reader.devices.is_empty());
    assert!(reader.grant.is_none());
    peer.set_nonblocking(true).unwrap();
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    reader.session.set_allowed(true);
    reader.poll_devices(Duration::from_secs(2)).unwrap();
    assert!(reader.grant.is_some());
    assert!(reader.started);
    assert!(start.elapsed() < RECONCILE_INTERVAL);
}

#[test]
fn missed_lock_unlock_pair_discards_pending_events_held_modifiers_and_quarantine() {
    let dir = tempfile::tempdir().unwrap();
    let mut reader = empty_reader();
    reader.input_dir = dir.path().to_path_buf();
    let (device, mut writer) = stream_device("keyboard".into());
    reader.devices.push(device);
    for event in [key_event(KEY_LEFTSHIFT, 1), key_event(KEY_A, 1)] {
        writer.write_all(&event_bytes(event)).unwrap();
    }
    reader
        .quarantined_until
        .insert("dead".into(), Instant::now() + RECONCILE_INTERVAL);
    let first = reader.poll(Duration::ZERO).unwrap().unwrap();
    assert_eq!(first.raw_code, u32::from(KEY_LEFTSHIFT));
    assert_eq!(reader.pending.len(), 1);
    let old = reader.grant;
    reader.session.set_allowed(false);
    reader.session.set_allowed(true);
    assert!(reader.poll(Duration::ZERO).unwrap().is_none());
    assert_ne!(reader.grant, old);
    assert!(reader.pending.is_empty());
    assert!(reader.devices.is_empty());
    assert!(reader.quarantined_until.is_empty());
    let (fresh, mut writer) = stream_device("keyboard".into());
    reader.devices.push(fresh);
    writer.write_all(&event_bytes(key_event(KEY_B, 1))).unwrap();
    let key = reader.poll(Duration::ZERO).unwrap().unwrap();
    assert_eq!(key.raw_code, u32::from(KEY_B));
    assert_eq!(key.modifiers, ModState::empty());
}

#[test]
fn transient_failures_after_startup_do_not_end_the_input_worker() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input");
    std::fs::create_dir(&input).unwrap();
    let mut reader =
        EvdevReader::open_from_directory(input.clone(), SessionAccess::unmanaged()).unwrap();
    std::fs::remove_dir(&input).unwrap();
    reader.next_reconcile_at = Instant::now();
    assert!(reader.poll(Duration::ZERO).unwrap().is_none());
    reader
        .merge_discovery(blocked_scan("keyboard".into()))
        .unwrap();
    std::fs::create_dir(input).unwrap();
    reader.next_reconcile_at = Instant::now();
    assert!(reader.poll(Duration::ZERO).unwrap().is_none());
    reader
        .merge_discovery(accepted_scan("keyboard".into()))
        .unwrap();
    assert!(reader.has_keyboard());
}

#[test]
fn event_listing_is_sorted_and_ignores_non_event_paths() {
    let dir = std::env::temp_dir().join(format!("kbd53-evdev-list-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("event20"), b"").unwrap();
    std::fs::write(dir.join("event3"), b"").unwrap();
    std::fs::write(dir.join("mouse0"), b"").unwrap();
    std::fs::write(dir.join("event"), b"").unwrap();
    std::fs::write(dir.join("event3.txt"), b"").unwrap();

    let names: Vec<_> = event_paths(&dir)
        .unwrap()
        .into_iter()
        .map(|path| path.file_name().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["event20", "event3"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn listed_node_enoent_is_a_hotplug_skip() {
    let error = PlatformError::io(
        "open(/dev/input/event42)",
        std::io::Error::from_raw_os_error(libc::ENOENT),
    );
    assert!(is_not_found_error(&error));
}

#[test]
fn persistent_listed_hup_is_quarantined_without_reopen_loop() {
    let mut reader = empty_reader();
    let dir = std::env::temp_dir().join(format!("kbd53-evdev-hup-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    reader.input_dir = dir.clone();
    let path = dir.join("event0");
    std::fs::write(&path, b"").unwrap();
    let (device, writer) = stream_device(path.clone());
    drop(writer);
    reader.devices.push(device);
    assert_eq!(reader.poll(Duration::ZERO).unwrap().unwrap().raw_code, 0);
    assert!(reader.devices.is_empty());
    assert!(reader.quarantined_until.contains_key(&path));
    assert!(reader
        .scan_candidates(vec![path.clone()], Instant::now())
        .is_empty());
    assert!(reader.poll(Duration::ZERO).unwrap().is_none());
    assert!(reader.devices.is_empty());
    assert!(reader.next_reconcile_at > Instant::now());
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn recovery_merges_new_device_without_duplicate_then_readds_after_quarantine() {
    let mut reader = empty_reader();
    let path = PathBuf::from("event2");
    reader.merge_discovery(accepted_scan(path.clone())).unwrap();
    assert_eq!(reader.devices.len(), 1);
    // A transient omission from a directory listing does not make an open
    // fd a candidate again, even if the next listing includes it.
    assert!(reader
        .scan_candidates(Vec::new(), Instant::now())
        .is_empty());
    assert!(reader
        .scan_candidates(vec![path.clone()], Instant::now())
        .is_empty());
    reader.remove_devices(vec![0]);
    assert!(reader.devices.is_empty());
    assert!(reader
        .scan_candidates(vec![path.clone()], Instant::now())
        .is_empty());

    let next_scan = Instant::now() + RECONCILE_INTERVAL;
    assert_eq!(
        reader.scan_candidates(vec![path.clone()], next_scan),
        vec![path.clone()]
    );
    reader.merge_discovery(accepted_scan(path)).unwrap();
    assert_eq!(reader.devices.len(), 1);
}

#[test]
fn rejected_path_is_reprobed_when_event_number_is_reused_without_absence() {
    let mut reader = empty_reader();
    let path = PathBuf::from("event1");
    // A hotkey-only node contributes no devices or errors.
    reader.merge_discovery(DiscoveryScan::default()).unwrap();
    assert_eq!(
        reader.scan_candidates(vec![path.clone()], Instant::now()),
        vec![path.clone()]
    );
    reader.merge_discovery(accepted_scan(path.clone())).unwrap();
    assert_eq!(reader.devices.len(), 1);
    assert_eq!(reader.devices[0].path, path);
}

#[test]
fn discovery_blockers_retry_with_healthy_capture_but_fail_at_zero_devices() {
    let path = PathBuf::from("bad");
    let mut healthy = empty_reader();
    let mut scan = accepted_scan("good".into());
    scan.errors = blocked_scan(path.clone()).errors;
    healthy.merge_discovery(scan).unwrap();
    healthy.merge_discovery(blocked_scan(path.clone())).unwrap();
    assert_eq!(healthy.devices.len(), 1);
    let mut empty = empty_reader();
    assert!(empty.merge_discovery(blocked_scan(path)).is_err());
    assert!(empty.merge_discovery(DiscoveryScan::default()).is_ok());
}

struct ErrorReader(i32);

impl Read for ErrorReader {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::from_raw_os_error(self.0))
    }
}

#[test]
fn eof_and_device_gone_read_errors_take_the_recovery_path() {
    let mut out = Vec::new();
    let mut eof = std::io::Cursor::new(Vec::<u8>::new());
    assert_eq!(
        read_events_from(&mut eof, &mut out).unwrap(),
        ReadOutcome::DeviceGone
    );
    for errno in [libc::ENODEV, libc::ENXIO, libc::EIO] {
        let mut reader = ErrorReader(errno);
        assert_eq!(
            read_events_from(&mut reader, &mut out).unwrap(),
            ReadOutcome::DeviceGone
        );
    }
    for errno in [libc::EPERM, libc::EACCES, libc::EBADF, libc::EINVAL] {
        let mut reader = ErrorReader(errno);
        assert!(read_events_from(&mut reader, &mut out).is_err());
    }
}

#[test]
fn transient_read_errors_are_retryable_and_partial_frames_are_rejected() {
    let mut out = Vec::new();
    for errno in [libc::EINTR, libc::EAGAIN] {
        assert_eq!(
            read_events_from(&mut ErrorReader(errno), &mut out).unwrap(),
            ReadOutcome::WouldBlock
        );
    }
    let mut bytes = event_bytes(key_event(KEY_A, 1));
    bytes.extend(event_bytes(key_event(KEY_A, 0)));
    assert!(matches!(
        read_events_from(&mut &bytes[1..], &mut out),
        Err(PlatformError::Malformed(_))
    ));
    assert!(out.is_empty());
    assert_eq!(
        read_events_from(&mut bytes.as_slice(), &mut out).unwrap(),
        ReadOutcome::Events
    );
    assert_eq!(out.len(), 2);
    assert_eq!(out[0].code, KEY_A);
    assert_eq!(out[0].value, 1);
    assert_eq!(out[1].value, 0);
}

#[test]
fn power_sleep_and_hotkey_only_devices_are_rejected() {
    let event_types = bitmap([EV_KEY as usize]);
    for (name, keys) in [
        ("Power Button", bitmap([116])),     // KEY_POWER
        ("Sleep Button", bitmap([142])),     // KEY_SLEEP
        ("WMI hotkeys", bitmap([115, 164])), // KEY_VOLUMEUP, KEY_PLAYPAUSE
    ] {
        assert_eq!(
            classify_typing_device(name, &event_types, &keys),
            Err(EvdevRejectionReason::MissingSpace),
            "{name}"
        );
    }
}

#[test]
fn self_virtual_keyboard_is_rejected_before_capability_checks() {
    let event_types = bitmap([EV_KEY as usize, EV_REL as usize]);
    let key_bits = bitmap(
        [KEY_SPACE as usize, KEY_ENTER as usize]
            .into_iter()
            .chain(ALPHABETIC_KEY_CODES.into_iter().map(usize::from))
            .chain([BTN_MOUSE as usize]),
    );

    assert_eq!(
        classify_typing_device(VIRTUAL_DEVICE_NAME, &event_types, &key_bits),
        Err(EvdevRejectionReason::VirtualDevice)
    );
}

#[test]
fn insufficient_alphabetic_keys_are_rejected() {
    let event_types = bitmap([EV_KEY as usize]);
    let keys = bitmap(
        [KEY_SPACE as usize, KEY_ENTER as usize].into_iter().chain(
            ALPHABETIC_KEY_CODES[..MIN_ALPHABETIC_KEYS - 1]
                .iter()
                .copied()
                .map(usize::from),
        ),
    );

    assert_eq!(
        classify_typing_device("Nearly keyboard", &event_types, &keys),
        Err(EvdevRejectionReason::InsufficientAlphabeticKeys {
            found: MIN_ALPHABETIC_KEYS - 1,
            required: MIN_ALPHABETIC_KEYS,
        })
    );
}
