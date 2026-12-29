//! Read keyboard strokes and pointer clicks without grabbing input devices.
//!
//! A typing keyboard must expose Space, Enter and enough alphabetic keys.
//! Composite keyboard/TrackPoint devices can expose relative or absolute axes.
//! Pointer-only nodes contribute context resets, never keystrokes or positions.
//! Our own uinput device is ignored, including during hotplug discovery.
//!
//! Layout decoding happens in the orchestrator after it processes preceding
//! layout switches. The reader keeps only physical, per-device modifier state.

use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kbd53_core::event::{EventKind, ModState, RawKeyEvent};
use kbd53_i18n::text;
use kbd53_platform::error::PlatformError;
use kbd53_platform::input::InputSource;
use tracing::{debug, info, warn};

use crate::ioc::{
    eviocgbit, eviocgkey, eviocgname, eviocsmask, input_event, input_mask, BTN_JOYSTICK, BTN_MOUSE,
    BTN_TOUCH, EV_KEY, EV_REL, EV_SYN, KEY_A, KEY_B, KEY_C, KEY_CAPSLOCK, KEY_D, KEY_E, KEY_ENTER,
    KEY_F, KEY_G, KEY_H, KEY_I, KEY_J, KEY_K, KEY_L, KEY_LEFTALT, KEY_LEFTCTRL, KEY_LEFTMETA,
    KEY_LEFTSHIFT, KEY_M, KEY_MAX, KEY_N, KEY_O, KEY_P, KEY_Q, KEY_R, KEY_RESERVED, KEY_RIGHTALT,
    KEY_RIGHTCTRL, KEY_RIGHTMETA, KEY_RIGHTSHIFT, KEY_S, KEY_SPACE, KEY_T, KEY_U, KEY_V, KEY_W,
    KEY_X, KEY_Y, KEY_Z, REL_MAX, REL_X, REL_Y, SYN_DROPPED, SYN_REPORT,
};
use crate::{SessionAccess, VIRTUAL_DEVICE_NAME};

const KEY_BYTES: usize = (KEY_MAX + 8) / 8;

/// The minimum number of alphabetic keys that distinguish an ordinary
/// typing keyboard from buttons, media controls, and hotkey-only devices.
const MIN_ALPHABETIC_KEYS: usize = 20;

/// Discovery cadence.  The source polling loop has a shorter timeout, so
/// this is an upper bound rather than a busy reconnect loop.
const RECONCILE_INTERVAL: Duration = Duration::from_secs(1);

const ALPHABETIC_KEY_CODES: [u16; 26] = [
    KEY_A, KEY_B, KEY_C, KEY_D, KEY_E, KEY_F, KEY_G, KEY_H, KEY_I, KEY_J, KEY_K, KEY_L, KEY_M,
    KEY_N, KEY_O, KEY_P, KEY_Q, KEY_R, KEY_S, KEY_T, KEY_U, KEY_V, KEY_W, KEY_X, KEY_Y, KEY_Z,
];

/// Why an event device was not accepted as a typing keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
enum EvdevRejectionReason {
    /// The device is kbd53's own uinput keyboard and would form a feedback loop.
    VirtualDevice,
    /// The device cannot emit key events at all.
    MissingEvKey,
    /// The device is not capable of entering spaces.
    MissingSpace,
    /// The device is not capable of entering line breaks / confirming input.
    MissingEnter,
    /// The device exposes too few alphabetic keys for normal typing.
    InsufficientAlphabeticKeys { found: usize, required: usize },
    /// udev identifies the node as a primary relative mouse, not a touchpad
    /// or pointing-stick composite.  Some gaming mice falsely advertise all
    /// `KEY_*` codes for macro binding.
    PrimaryRelativeMouse,
}

#[derive(Debug, PartialEq, Eq)]
struct EvdevDeviceError {
    path: PathBuf,
    permission_denied: bool,
    message: String,
}

/// Relevant udev input-classification properties. The seat assignment
/// distinguishes an explicit denial from missing device metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct UdevInputProperties {
    mouse: bool,
    keyboard: bool,
    virtual_input: bool,
    touchpad: bool,
    pointing_stick: bool,
    other_seat: bool,
}

/// A single event-node role as seen through udev plus its relative-axis
/// capability.  The role is intentionally small so physical-device
/// aggregation remains deterministic and unit-testable without sysfs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct InputNodeRole {
    properties: UdevInputProperties,
    has_rel_xy: bool,
}

/// Track left and right independently. A release only clears its own side.
#[derive(Clone, Copy, Debug, Default)]
struct HeldModifiers {
    left: ModState,
    right: ModState,
}

const MODIFIER_KEYS: [(u16, ModState); 9] = [
    (KEY_LEFTSHIFT, ModState::SHIFT),
    (KEY_RIGHTSHIFT, ModState::SHIFT),
    (KEY_LEFTCTRL, ModState::CTRL),
    (KEY_RIGHTCTRL, ModState::CTRL),
    (KEY_LEFTALT, ModState::ALT),
    (KEY_RIGHTALT, ModState::ALT),
    (KEY_LEFTMETA, ModState::META),
    (KEY_RIGHTMETA, ModState::META),
    (KEY_CAPSLOCK, ModState::CAPS_LOCK),
];

impl HeldModifiers {
    fn from_bitmap(bits: &[u8]) -> Self {
        let mut held = Self::default();
        for (code, bit) in MODIFIER_KEYS {
            if bit_is_set(bits, usize::from(code)) {
                *held.side(code) |= bit;
            }
        }
        held
    }

    fn side(&mut self, code: u16) -> &mut ModState {
        match code {
            KEY_RIGHTSHIFT | KEY_RIGHTCTRL | KEY_RIGHTALT | KEY_RIGHTMETA => &mut self.right,
            _ => &mut self.left,
        }
    }

    fn snapshot(self) -> ModState {
        self.left | self.right
    }
}

fn mod_bit_for(code: u16) -> Option<ModState> {
    MODIFIER_KEYS
        .iter()
        .find(|(key, _)| *key == code)
        .map(|(_, bit)| *bit)
}

enum DeviceRole {
    Keyboard(HeldModifiers),
    Pointer,
    Touchpad,
}

struct Device {
    file: File,
    path: PathBuf,
    role: DeviceRole,
    dropped: bool,
    seat_record: Option<SeatRecord>,
}

// udev can reassign an active device without producing an evdev hangup.
// Check the small database entry before reading a batch, and re-probe the
// node on any replacement or in-place update.
struct SeatRecord {
    path: PathBuf,
    stamp: (u64, i64, i64),
}

impl SeatRecord {
    fn stamp(meta: &std::fs::Metadata) -> (u64, i64, i64) {
        (meta.ino(), meta.ctime(), meta.ctime_nsec())
    }

    fn current(&self) -> bool {
        self.path
            .metadata()
            .is_ok_and(|info| Self::stamp(&info) == self.stamp)
    }
}

impl Device {
    fn is_keyboard(&self) -> bool {
        matches!(self.role, DeviceRole::Keyboard(_))
    }

    fn seat_current(&self) -> bool {
        self.seat_record.as_ref().is_none_or(SeatRecord::current)
    }

    fn read_batch(
        &mut self,
        clock: &EventClock,
        events: &mut Vec<input_event>,
        pending: &mut VecDeque<RawKeyEvent>,
    ) -> Result<ReadOutcome, PlatformError> {
        events.clear();
        let outcome = read_events_from(&mut self.file, events)?;
        self.queue_batch(events, clock, pending, read_modifiers)?;
        Ok(outcome)
    }

    fn queue_batch(
        &mut self,
        events: &[input_event],
        clock: &EventClock,
        pending: &mut VecDeque<RawKeyEvent>,
        snapshot: impl FnOnce(RawFd) -> Result<HeldModifiers, PlatformError>,
    ) -> Result<(), PlatformError> {
        // A separator before an overrun could trigger an edit at a stale
        // cursor position. Only the last overrun in a batch matters.
        let mut events = events;
        if let Some(index) = events.iter().rposition(is_overrun) {
            self.dropped = true;
            pending.push_back(RawKeyEvent::reset(clock.timestamp(events[index].time)));
            events = &events[index + 1..];
        }
        if self.dropped {
            if events
                .iter()
                .any(|ev| ev.type_ == EV_SYN && ev.code == SYN_REPORT)
            {
                if let DeviceRole::Keyboard(modifiers) = &mut self.role {
                    *modifiers = snapshot(self.file.as_raw_fd())?;
                }
                self.dropped = false;
            }
            // EVIOCGKEY includes every change that predates the ioctl,
            // including the rest of this read. Replaying a buffered Shift
            // press here could overwrite a later release in the snapshot.
            return Ok(());
        }
        pending.extend(
            events
                .iter()
                .filter_map(|ev| self.translate(*ev, clock.timestamp(ev.time))),
        );
        Ok(())
    }

    fn translate(&mut self, ev: input_event, timestamp: Instant) -> Option<RawKeyEvent> {
        if ev.type_ != EV_KEY || ev.code == KEY_RESERVED {
            return None;
        }
        if ev.code == BTN_TOUCH && matches!(self.role, DeviceRole::Touchpad) {
            let kind = match ev.value {
                1 => EventKind::Press,
                0 => EventKind::Release,
                _ => return None,
            };
            return Some(RawKeyEvent {
                raw_code: RawKeyEvent::TOUCHPAD,
                kind,
                modifiers: ModState::empty(),
                timestamp,
            });
        }
        if is_pointer_button(ev.code) {
            let mut raw = RawKeyEvent::press(RawKeyEvent::POINTER, timestamp);
            match ev.value {
                1 => {}
                0 if ev.code == BTN_MOUSE || ev.code == BTN_TOUCH => raw.kind = EventKind::Release,
                _ => return None,
            }
            return Some(raw);
        }
        let DeviceRole::Keyboard(modifiers) = &mut self.role else {
            // Some mice expose a full keyboard bitmap for macro keys.
            return None;
        };
        let kind = match ev.value {
            0 => EventKind::Release,
            1 => EventKind::Press,
            2 => EventKind::Repeat,
            _ => return None,
        };
        if let Some(bit) = mod_bit_for(ev.code) {
            let side = modifiers.side(ev.code);
            match kind {
                EventKind::Press => *side |= bit,
                EventKind::Release => *side = side.remove(bit),
                EventKind::Repeat => return None,
            }
        }
        Some(RawKeyEvent {
            raw_code: u32::from(ev.code),
            modifiers: modifiers.snapshot(),
            kind,
            timestamp,
        })
    }
}

/// A reader can wait for a Bluetooth keyboard even if all typing devices
/// are currently disconnected. Pointer devices never count as keyboards.
pub struct EvdevReader {
    devices: Vec<Device>,
    pending: VecDeque<RawKeyEvent>,
    input_dir: PathBuf,
    /// A hung-up node can remain listed briefly. Delay reopening it through
    /// the next scan to avoid a tight open/HUP loop.
    quarantined_until: HashMap<PathBuf, Instant>,
    next_reconcile_at: Instant,
    last_errors: Vec<EvdevDeviceError>,
    session: SessionAccess,
    grant: Option<u64>,
    wake: Arc<File>,
    started: bool,
}

// Wake poll even when all input descriptors have been closed. A single
// eventfd read consumes every notification since the last sample. The
// session generation, not this counter, decides whether work is stale.
fn session_waker(session: &SessionAccess) -> Result<Arc<File>, PlatformError> {
    // SAFETY: eventfd returns an owned descriptor on success.
    let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
    if fd < 0 {
        return Err(PlatformError::io("eventfd", io::Error::last_os_error()));
    }
    // SAFETY: the new descriptor has exactly one owner.
    let wake = Arc::new(unsafe { File::from_raw_fd(fd) });
    let notify = Arc::clone(&wake);
    session.set_waker(Box::new(move || {
        // A saturated nonblocking counter already has a pending wake.
        let _ = (&*notify).write_all(&1u64.to_ne_bytes());
    }));
    Ok(wake)
}

#[derive(Clone, Copy)]
enum ScanMode<'a> {
    Inspect,
    Capture(&'a SessionAccess, u64),
}

impl ScanMode<'_> {
    fn active(self) -> bool {
        match self {
            Self::Inspect => true,
            Self::Capture(session, grant) => session.grant() == Some(grant),
        }
    }
}

#[derive(Default)]
struct DiscoveryScan {
    keyboards: usize,
    errors: Vec<EvdevDeviceError>,
    devices: Vec<Device>,
}

impl DiscoveryScan {
    fn run(paths: Vec<PathBuf>, mode: ScanMode<'_>, seat: &str) -> Self {
        let mut scan = Self::default();
        for path in paths {
            if !mode.active() {
                break;
            }
            if let Err(error) = scan.probe_device(&path, mode, seat) {
                if !is_not_found_error(&error) {
                    scan.errors.push(summarize_inspection_error(path, error));
                }
            }
        }
        scan
    }

    fn probe_device(
        &mut self,
        path: &Path,
        mode: ScanMode<'_>,
        seat: &str,
    ) -> Result<(), PlatformError> {
        // Check the seat before opening a device. Recheck the device number
        // in case the event node was replaced between stat and open.
        let rdev = path
            .symlink_metadata()
            .map_err(|e| PlatformError::io(format!("stat({})", path.display()), e))?
            .rdev();
        let Some((properties, seat_record)) =
            read_udev_input_properties(Path::new("/run/udev/data"), rdev, seat)
        else {
            return Ok(());
        };
        if !mode.active() {
            return Ok(());
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)
            .map_err(|e| PlatformError::io(format!("open({})", path.display()), e))?;
        if file
            .metadata()
            .map_err(|e| PlatformError::io("fstat", e))?
            .rdev()
            != rdev
        {
            return Ok(());
        }
        let fd = file.as_raw_fd();
        let name = read_device_name(fd)?;
        // Our uinput device may advertise every button code too. It must
        // never be reopened as a pointer, even by a later hotplug scan.
        if name == VIRTUAL_DEVICE_NAME {
            return Ok(());
        }

        let evtypes = read_bits::<32>(fd, 0)?;
        let key_bits = if bit_is_set(&evtypes, usize::from(EV_KEY)) {
            read_bits::<KEY_BYTES>(fd, EV_KEY)?
        } else {
            [0; KEY_BYTES]
        };
        let rel_bits = if bit_is_set(&evtypes, usize::from(EV_REL)) {
            read_bits::<{ (REL_MAX + 8) / 8 }>(fd, EV_REL)?
        } else {
            [0; (REL_MAX + 8) / 8]
        };
        // Only a plausible keyboard warrants walking its physical HID tree.
        let siblings = if bit_is_set(&key_bits, usize::from(KEY_SPACE)) {
            read_physical_sibling_roles(&file, seat)
        } else {
            None
        };
        let role = match classify_discovered_device(
            &name,
            &evtypes,
            &key_bits,
            &rel_bits,
            Some(properties),
            siblings.as_deref(),
        ) {
            Ok(()) => {
                debug!(device = %path.display(), "typing keyboard available");
                let held = match mode {
                    ScanMode::Inspect => HeldModifiers::default(),
                    ScanMode::Capture(..) => {
                        if !mode.active()
                            || seat_record.as_ref().is_some_and(|record| !record.current())
                        {
                            return Ok(());
                        }
                        read_modifiers(fd)?
                    }
                };
                self.keyboards += 1;
                DeviceRole::Keyboard(held)
            }
            Err(reason) => {
                if !has_pointer_buttons(&key_bits) {
                    return Ok(());
                }
                debug!(device = %path.display(), ?reason, "pointer only");
                if properties.touchpad {
                    DeviceRole::Touchpad
                } else {
                    DeviceRole::Pointer
                }
            }
        };
        if matches!(mode, ScanMode::Capture(..)) {
            restrict_event_types(fd);
            self.devices.push(Device {
                file,
                path: path.to_path_buf(),
                role,
                dropped: false,
                seat_record,
            });
        }
        Ok(())
    }
}

fn event_paths(dir: &Path) -> Result<Vec<PathBuf>, PlatformError> {
    let read_error = |e| PlatformError::io(format!("read_dir({})", dir.display()), e);
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(read_error)? {
        let entry = entry.map_err(read_error)?;
        if entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix("event"))
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
        {
            paths.push(entry.path());
        }
    }
    paths.sort();
    Ok(paths)
}

fn is_not_found_error(error: &PlatformError) -> bool {
    matches!(error, PlatformError::Io { source, .. } if matches!(
        source.raw_os_error(), Some(libc::ENOENT | libc::ENODEV | libc::ENXIO)
    ))
}

impl EvdevReader {
    /// Classify event nodes for diagnostics without reading held-key state.
    pub fn count_keyboards() -> Result<usize, PlatformError> {
        let paths = event_paths(Path::new("/dev/input"))?;
        let seat = std::env::var("XDG_SEAT").unwrap_or_default();
        let scan = DiscoveryScan::run(paths, ScanMode::Inspect, &seat);
        // An unrelated inaccessible node is harmless if we have a keyboard.
        if scan.keyboards == 0 && scan.errors.iter().any(|e| e.permission_denied) {
            return Err(PlatformError::PermissionDenied("/dev/input".into()));
        }
        Ok(scan.keyboards)
    }

    /// Open all typing keyboards and watch pointer buttons for focus changes.
    pub fn open_all() -> Result<Self, PlatformError> {
        Self::open_for_session(SessionAccess::unmanaged())
    }

    /// Open input only after the login observer grants this session access.
    pub fn open_for_session(session: SessionAccess) -> Result<Self, PlatformError> {
        Self::open_from_directory(PathBuf::from("/dev/input"), session)
    }

    fn open_from_directory(
        input_dir: PathBuf,
        session: SessionAccess,
    ) -> Result<Self, PlatformError> {
        let mut reader = Self {
            devices: Vec::new(),
            pending: VecDeque::with_capacity(64),
            input_dir,
            quarantined_until: HashMap::new(),
            next_reconcile_at: Instant::now(),
            last_errors: Vec::new(),
            wake: session_waker(&session)?,
            grant: session.grant(),
            session,
            started: false,
        };
        reader.reconcile_if_due()?;
        Ok(reader)
    }

    fn has_keyboard(&self) -> bool {
        self.devices.iter().any(Device::is_keyboard)
    }

    fn sync_session(&mut self) {
        let grant = self.session.grant();
        if grant != self.grant {
            self.grant = grant;
            self.pending.clear();
            self.devices.clear();
            self.quarantined_until.clear();
            self.next_reconcile_at = Instant::now();
        }
    }

    fn reconcile_if_due(&mut self) -> Result<(), PlatformError> {
        let now = Instant::now();
        let Some(grant) = self.grant else {
            return Ok(());
        };
        if now < self.next_reconcile_at {
            return Ok(());
        }
        // Relinquish a reassigned keyboard even when it stays idle.
        let previous = self.devices.len();
        self.devices.retain(Device::seat_current);
        if previous != self.devices.len() {
            self.pending.push_back(RawKeyEvent::reset(now));
        }
        self.next_reconcile_at = now + RECONCILE_INTERVAL;
        let listed = match event_paths(&self.input_dir) {
            Ok(paths) => paths,
            Err(error) if self.started => {
                warn!(%error, "could not rescan input directory, will retry");
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let paths = self.scan_candidates(listed, now);
        let scan = DiscoveryScan::run(
            paths,
            ScanMode::Capture(&self.session, grant),
            self.session.seat(),
        );
        if self.session.grant() != self.grant {
            self.sync_session();
            return Ok(());
        }
        self.merge_discovery(scan)?;
        self.started = true;
        Ok(())
    }

    /// Only open fds are remembered. Rejected event numbers may be reused
    /// without ever being absent from a directory listing.
    fn scan_candidates(&mut self, mut paths: Vec<PathBuf>, now: Instant) -> Vec<PathBuf> {
        self.quarantined_until.retain(|_, until| *until > now);
        paths.retain(|path| {
            !self.quarantined_until.contains_key(path)
                && !self.devices.iter().any(|d| d.path == *path)
        });
        paths
    }

    fn merge_discovery(&mut self, scan: DiscoveryScan) -> Result<(), PlatformError> {
        let errors = scan.errors;
        if !scan.devices.is_empty() {
            if !self.devices.is_empty() {
                self.pending.push_back(RawKeyEvent::reset(Instant::now()));
            }
            info!(
                keyboards = scan.keyboards,
                pointers = scan.devices.iter().filter(|d| !d.is_keyboard()).count(),
                "monitoring new input devices"
            );
            self.devices.extend(scan.devices);
        }
        if !self.has_keyboard() {
            if let Some(error) = errors.first().filter(|_| !self.started) {
                return Err(PlatformError::Unavailable(
                    text::platform_keyboard_inspection(&error.message, error.path.display()),
                ));
            }
            debug!("waiting for a typing keyboard");
        }
        if errors != self.last_errors {
            if !errors.is_empty() {
                warn!(
                    count = errors.len(),
                    "some input devices are unavailable, see 'kbd53 doctor' for details"
                );
            }
            self.last_errors = errors;
        }
        Ok(())
    }

    fn remove_devices(&mut self, mut indices: Vec<usize>) {
        indices.sort_unstable();
        indices.dedup();
        let now = Instant::now();
        for index in indices.into_iter().rev() {
            let device = self.devices.remove(index);
            info!(path = %device.path.display(), "input device disconnected");
            self.quarantined_until
                .insert(device.path, now + RECONCILE_INTERVAL);
        }
        let before_batch = self.pending.front().map_or(now, |event| event.timestamp);
        self.pending.push_front(RawKeyEvent::reset(before_batch));
        self.next_reconcile_at = now;
    }

    fn poll_devices(&mut self, timeout: Duration) -> Result<(), PlatformError> {
        self.reconcile_if_due()?;
        if !self.pending.is_empty() {
            return Ok(());
        }
        let until_reconcile = self
            .next_reconcile_at
            .saturating_duration_since(Instant::now());
        let poll_timeout = if self.grant.is_some() {
            timeout.min(until_reconcile)
        } else {
            timeout
        };
        let mut pollfds: Vec<libc::pollfd> = self
            .devices
            .iter()
            .map(|d| libc::pollfd {
                fd: d.file.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        pollfds.push(libc::pollfd {
            fd: self.wake.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        // Avoid spinning on the final fraction of a millisecond before
        // reconciliation. Explicit non-blocking polls still use zero.
        let timeout_ms = poll_timeout
            .as_nanos()
            .div_ceil(1_000_000)
            .try_into()
            .unwrap_or(i32::MAX);
        // SAFETY: pollfds holds one initialized record per descriptor and
        // remains alive until poll returns.
        let n = unsafe {
            libc::poll(
                pollfds.as_mut_ptr(),
                pollfds.len() as libc::nfds_t,
                timeout_ms,
            )
        };
        if n < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                return Ok(());
            }
            return Err(PlatformError::io("poll(/dev/input/event*)", error));
        }
        if pollfds.pop().expect("session wake").revents != 0 {
            let _ = (&*self.wake).read_exact(&mut [0u8; 8]);
        }
        if self.session.grant() != self.grant {
            self.sync_session();
            return self.reconcile_if_due();
        }
        if n == 0 {
            return self.reconcile_if_due();
        }
        self.process_polled_devices(&pollfds);
        Ok(())
    }

    fn process_polled_devices(&mut self, pollfds: &[libc::pollfd]) {
        let mut removed = Vec::new();
        let mut events = Vec::with_capacity(64);
        let mut read_error = None;
        let clock = EventClock::now();
        for (i, pfd) in pollfds.iter().enumerate() {
            if dead_revents(pfd.revents) {
                removed.push(i);
                continue;
            }
            if pfd.revents & libc::POLLIN == 0 {
                continue;
            }
            if self.session.grant() != self.grant {
                self.sync_session();
                return;
            }
            if !self.devices[i].seat_current() {
                removed.push(i);
                continue;
            }
            let start = self.pending.len();
            match self.devices[i].read_batch(&clock, &mut events, &mut self.pending) {
                Ok(ReadOutcome::DeviceGone) => removed.push(i),
                Ok(ReadOutcome::Events | ReadOutcome::WouldBlock) => {}
                Err(error) => {
                    // A device can disappear between SYN_REPORT and
                    // EVIOCGKEY. Keep the healthy siblings' events.
                    self.pending.truncate(start);
                    if !matches!(&error, PlatformError::Io { source, .. } if is_device_gone_error(source))
                    {
                        read_error = Some(error);
                    }
                    removed.push(i);
                }
            }
        }
        // Clicks and strokes can be queued on different fds. Preserve their
        // real order even when poll reports the keyboard first.
        self.pending
            .make_contiguous()
            .sort_by_key(|event| event.timestamp);
        // A missing click on a second device can invalidate a pending
        // keyboard edit. Do not send an older separator ahead of its reset.
        if let Some(index) = self.pending.iter().rposition(|event| event.raw_code == 0) {
            self.pending.drain(..index);
        }
        if !removed.is_empty() {
            self.remove_devices(removed);
        }
        if let Some(error) = read_error {
            warn!(%error, "input device read failed, will retry");
        }
    }
}

impl InputSource for EvdevReader {
    fn poll(&mut self, timeout: Duration) -> Result<Option<RawKeyEvent>, PlatformError> {
        let started = Instant::now();
        self.sync_session();
        while self.pending.is_empty() {
            self.poll_devices(timeout.saturating_sub(started.elapsed()))?;
            self.sync_session();
            if started.elapsed() >= timeout {
                break;
            }
        }
        Ok(self.pending.pop_front())
    }
}

/// By default evdev timestamps use CLOCK_REALTIME. Preserve the age of
/// queued keys for the orchestrator's monotonic idle-time checks.
struct EventClock {
    now: Instant,
    realtime: Duration,
}

impl EventClock {
    fn now() -> Self {
        Self {
            now: Instant::now(),
            realtime: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default(),
        }
    }

    fn timestamp(&self, time: libc::timeval) -> Instant {
        if time.tv_sec <= 0 || !(0..1_000_000).contains(&time.tv_usec) {
            return self.now;
        }
        let recorded = Duration::new(time.tv_sec as u64, time.tv_usec as u32 * 1_000);
        self.now
            .checked_sub(self.realtime.saturating_sub(recorded))
            .unwrap_or(self.now)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadOutcome {
    Events,
    DeviceGone,
    WouldBlock,
}

fn dead_revents(revents: i16) -> bool {
    revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
}

fn is_overrun(event: &input_event) -> bool {
    event.type_ == EV_SYN && event.code == SYN_DROPPED
}

fn is_pointer_button(code: u16) -> bool {
    (BTN_MOUSE..BTN_JOYSTICK).contains(&code) || code == BTN_TOUCH
}

fn has_pointer_buttons(bits: &[u8]) -> bool {
    (BTN_MOUSE..BTN_JOYSTICK)
        .chain([BTN_TOUCH])
        .any(|code| bit_is_set(bits, usize::from(code)))
}

fn is_device_gone_error(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENODEV | libc::ENXIO | libc::EIO)
    )
}

fn read_events_from(
    reader: &mut impl Read,
    out: &mut Vec<input_event>,
) -> Result<ReadOutcome, PlatformError> {
    const EVENT_SIZE: usize = std::mem::size_of::<input_event>();
    let mut buf = [0u8; EVENT_SIZE * 64];
    let n = match reader.read(&mut buf) {
        Ok(0) => return Ok(ReadOutcome::DeviceGone),
        Ok(n) => n,
        Err(error) if is_device_gone_error(&error) => return Ok(ReadOutcome::DeviceGone),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            return Ok(ReadOutcome::WouldBlock);
        }
        Err(error) => return Err(PlatformError::io("read(/dev/input/event*)", error)),
    };
    if n % EVENT_SIZE != 0 {
        return Err(PlatformError::Malformed(text::input_evdev_partial(n)));
    }
    out.extend(buf[..n].chunks_exact(EVENT_SIZE).map(|bytes| {
        // SAFETY: Each initialized chunk has exactly the size of one C
        // input_event (integer fields only). A byte buffer need not have
        // the alignment required by timeval, so never cast it into a slice.
        unsafe { bytes.as_ptr().cast::<input_event>().read_unaligned() }
    }));
    Ok(ReadOutcome::Events)
}

fn read_device_name(fd: RawFd) -> Result<String, PlatformError> {
    let mut buf = [0u8; 256];
    // SAFETY: The ioctl encodes the exact size of the writable buffer.
    let rc = unsafe { libc::ioctl(fd, eviocgname(buf.len()) as _, buf.as_mut_ptr()) };
    if rc < 0 {
        return Err(PlatformError::io(
            "ioctl(EVIOCGNAME)",
            io::Error::last_os_error(),
        ));
    }
    // HID device names need not be UTF-8. Avoid leaking control sequences
    // through the human-readable diagnostic output.
    Ok(device_name(&buf[..buf.len().min(rc as usize)]))
}

fn device_name(buf: &[u8]) -> String {
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..len])
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

fn read_bits<const N: usize>(fd: RawFd, ty: u16) -> Result<[u8; N], PlatformError> {
    let mut bits = [0; N];
    // SAFETY: The ioctl encodes exactly N bytes, matching the output array.
    let rc = unsafe { libc::ioctl(fd, eviocgbit(u32::from(ty), N) as _, bits.as_mut_ptr()) };
    if rc < 0 {
        return Err(PlatformError::io(
            "ioctl(EVIOCGBIT)",
            io::Error::last_os_error(),
        ));
    }
    Ok(bits)
}

fn read_modifiers(fd: RawFd) -> Result<HeldModifiers, PlatformError> {
    let mut bits = [0u8; KEY_BYTES];
    // SAFETY: EVIOCGKEY writes at most the encoded size into bits.
    let rc = unsafe { libc::ioctl(fd, eviocgkey(bits.len()) as _, bits.as_mut_ptr()) };
    if rc < 0 {
        return Err(PlatformError::io(
            "ioctl(EVIOCGKEY)",
            io::Error::last_os_error(),
        ));
    }
    Ok(HeldModifiers::from_bitmap(&bits))
}

/// A type mask on this fd keeps high-rate motion and axis events out of
/// our queue. Older kernels can reject EVIOCSMASK, so translation also
/// ignores all non-key input except synchronization messages.
fn restrict_event_types(fd: RawFd) {
    let types: libc::c_ulong = (1 << EV_SYN) | (1 << EV_KEY);
    let mask = input_mask {
        type_: u32::from(EV_SYN),
        codes_size: std::mem::size_of_val(&types) as u32,
        codes_ptr: std::ptr::addr_of!(types) as u64,
    };
    // SAFETY: The ioctl reads the repr(C) mask and its specified number of
    // bytes from types. Both stack locals remain alive through this call.
    let _ = unsafe { libc::ioctl(fd, eviocsmask() as _, &mask) };
}

fn read_udev_input_properties(
    database: &Path,
    rdev: libc::dev_t,
    seat: &str,
) -> Option<(UdevInputProperties, Option<SeatRecord>)> {
    let major = libc::major(rdev);
    let minor = libc::minor(rdev);
    let path = database.join(format!("c{major}:{minor}"));
    // A just-plugged node can appear before udev publishes its seat.
    // Only a system with no database can use the seat0 fallback.
    let Ok(mut entry) = File::open(&path) else {
        return (matches!(seat, "" | "seat0") && matches!(database.try_exists(), Ok(false)))
            .then_some((UdevInputProperties::default(), None));
    };
    let stamp = SeatRecord::stamp(&entry.metadata().ok()?);
    let mut raw = String::new();
    entry.read_to_string(&mut raw).ok()?;
    let mut props = parse_udev_input_properties(&raw, seat);
    if props.other_seat {
        return None;
    }
    if props.keyboard && props.mouse {
        props.virtual_input = std::fs::canonicalize(format!("/sys/dev/char/{major}:{minor}"))
            .is_ok_and(|path| path.starts_with("/sys/devices/virtual/input"));
    }
    Some((props, Some(SeatRecord { path, stamp })))
}

/// Collect udev roles for all event nodes below the nearest physical USB/HID
/// parent.  Razer-style devices expose the pointer and macro-keyboard
/// interfaces on different USB HID interfaces, so looking only at the
/// current event node misses the primary-mouse role.
///
/// Failure is deliberately non-fatal and represented as `None`: containers
/// often lack `/sys` or `/run/udev`, where the positive typing predicate is
/// the safe fallback.
fn read_physical_sibling_roles(file: &File, seat: &str) -> Option<Vec<InputNodeRole>> {
    let rdev = file.metadata().ok()?.rdev();
    let input_node = std::fs::canonicalize(format!(
        "/sys/dev/char/{}:{}/device",
        libc::major(rdev),
        libc::minor(rdev)
    ))
    .ok()?;
    let physical_parent = physical_input_parent(&input_node)?;
    let mut event_nodes = Vec::new();
    collect_event_nodes(&physical_parent, 0, &mut event_nodes).ok()?;

    let mut roles = Vec::new();
    for event_node in event_nodes {
        let Some((major, minor)) = read_devnum(&event_node.join("dev")) else {
            continue;
        };
        let Ok(raw) = std::fs::read_to_string(format!("/run/udev/data/c{major}:{minor}")) else {
            continue;
        };
        let properties = parse_udev_input_properties(&raw, seat);
        if properties.other_seat {
            continue;
        }
        let Some(input_dir) = event_node.parent() else {
            continue;
        };
        roles.push(InputNodeRole {
            properties,
            has_rel_xy: read_sysfs_rel_xy(input_dir).unwrap_or(false),
        });
    }
    (!roles.is_empty()).then_some(roles)
}

/// Find a physical device root that can include multiple HID interfaces.  A
/// USB device directory has `idVendor`/`idProduct`; Bluetooth/direct-HID
/// devices fall back to their nearest HID (`0003:`/`0005:`) ancestor.
fn physical_input_parent(input_node: &Path) -> Option<PathBuf> {
    let mut hid_fallback = None;
    for ancestor in input_node.ancestors() {
        if ancestor.join("idVendor").is_file() && ancestor.join("idProduct").is_file() {
            return Some(ancestor.to_path_buf());
        }
        let name = ancestor
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if hid_fallback.is_none() && (name.starts_with("0003:") || name.starts_with("0005:")) {
            hid_fallback = Some(ancestor.to_path_buf());
        }
    }
    hid_fallback
}

/// The physical parent tree is shallow (USB device -> interface -> HID ->
/// input -> inputN -> eventN).  Keep traversal bounded so malformed sysfs
/// cannot turn device classification into a broad recursive walk.
fn collect_event_nodes(
    directory: &Path,
    depth: usize,
    out: &mut Vec<PathBuf>,
) -> std::io::Result<()> {
    const MAX_PHYSICAL_INPUT_DEPTH: usize = 7;
    if depth > MAX_PHYSICAL_INPUT_DEPTH {
        return Ok(());
    }
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name();
        if name.to_str().is_some_and(|name| name.starts_with("event")) {
            out.push(path);
        } else {
            collect_event_nodes(&path, depth + 1, out)?;
        }
    }
    Ok(())
}

fn read_devnum(path: &Path) -> Option<(libc::c_uint, libc::c_uint)> {
    let raw = std::fs::read_to_string(path).ok()?;
    let (major, minor) = raw.trim().split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

fn read_sysfs_rel_xy(input_dir: &Path) -> Option<bool> {
    let raw = std::fs::read_to_string(input_dir.join("capabilities/rel")).ok()?;
    let low_word = raw.split_whitespace().last()?;
    let bits = u64::from_str_radix(low_word, 16).ok()?;
    Some(bits & ((1 << REL_X) | (1 << REL_Y)) == (1 << REL_X) | (1 << REL_Y))
}

fn parse_udev_input_properties(raw: &str, seat: &str) -> UdevInputProperties {
    let seat = if seat.is_empty() { "seat0" } else { seat };
    // udev omits ID_SEAT on the default seat.
    let mut properties = UdevInputProperties {
        other_seat: seat != "seat0",
        ..Default::default()
    };
    for line in raw.lines() {
        let line = line.strip_prefix("E:").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key == "ID_SEAT" {
            properties.other_seat = value != seat;
        }
        if value != "1" {
            continue;
        }
        match key {
            "ID_INPUT_MOUSE" => properties.mouse = true,
            "ID_INPUT_KEYBOARD" => properties.keyboard = true,
            "ID_INPUT_TOUCHPAD" => properties.touchpad = true,
            "ID_INPUT_POINTINGSTICK" => properties.pointing_stick = true,
            _ => {}
        }
    }
    properties
}

fn classify_typing_device(
    name: &str,
    event_type_bits: &[u8],
    key_bits: &[u8],
) -> Result<(), EvdevRejectionReason> {
    if name == VIRTUAL_DEVICE_NAME {
        return Err(EvdevRejectionReason::VirtualDevice);
    }
    if !bit_is_set(event_type_bits, EV_KEY as usize) {
        return Err(EvdevRejectionReason::MissingEvKey);
    }
    // Do not reject a node merely because it also exposes pointer buttons.
    // Keyboard/touchpad and TrackPoint composites are common.  Pointer clicks
    // invalidate context without being exposed as keyboard strokes.
    if !bit_is_set(key_bits, KEY_SPACE as usize) {
        return Err(EvdevRejectionReason::MissingSpace);
    }
    if !bit_is_set(key_bits, KEY_ENTER as usize) {
        return Err(EvdevRejectionReason::MissingEnter);
    }

    let alphabetic_keys = ALPHABETIC_KEY_CODES
        .into_iter()
        .filter(|key| bit_is_set(key_bits, usize::from(*key)))
        .count();
    if alphabetic_keys < MIN_ALPHABETIC_KEYS {
        return Err(EvdevRejectionReason::InsufficientAlphabeticKeys {
            found: alphabetic_keys,
            required: MIN_ALPHABETIC_KEYS,
        });
    }
    Ok(())
}

fn classify_discovered_device(
    name: &str,
    event_type_bits: &[u8],
    key_bits: &[u8],
    rel_bits: &[u8],
    udev_properties: Option<UdevInputProperties>,
    sibling_roles: Option<&[InputNodeRole]>,
) -> Result<(), EvdevRejectionReason> {
    classify_typing_device(name, event_type_bits, key_bits)?;
    if physical_device_has_primary_relative_mouse(rel_bits, udev_properties, sibling_roles) {
        return Err(EvdevRejectionReason::PrimaryRelativeMouse);
    }
    Ok(())
}

fn physical_device_has_primary_relative_mouse(
    rel_bits: &[u8],
    udev_properties: Option<UdevInputProperties>,
    physical_roles: Option<&[InputNodeRole]>,
) -> bool {
    if let Some(properties) = udev_properties {
        let current_role = InputNodeRole {
            properties,
            has_rel_xy: bit_is_set(rel_bits, usize::from(REL_X))
                && bit_is_set(rel_bits, usize::from(REL_Y)),
        };
        if is_primary_relative_mouse_role(&current_role) {
            return true;
        }
    }

    physical_roles.is_some_and(|roles| {
        roles
            .iter()
            .any(|role| role.properties.keyboard && is_primary_relative_mouse_role(role))
    })
}

fn is_primary_relative_mouse_role(role: &InputNodeRole) -> bool {
    // Remappers such as Kanata grab the physical keyboard and emit both
    // keyboard and pointer events on one virtual node. Physical gaming mice
    // still go through the full sibling check. Our own device is filtered first.
    let p = role.properties;
    if p.keyboard && p.virtual_input {
        return false;
    }
    p.mouse && !p.touchpad && !p.pointing_stick && role.has_rel_xy
}

fn bit_is_set(buf: &[u8], bit: usize) -> bool {
    buf.get(bit / 8).is_some_and(|b| (b >> (bit % 8)) & 1 == 1)
}

fn summarize_inspection_error(path: PathBuf, error: PlatformError) -> EvdevDeviceError {
    let permission_denied = match &error {
        PlatformError::PermissionDenied(_) => true,
        PlatformError::Io { source, .. } => source.kind() == io::ErrorKind::PermissionDenied,
        _ => false,
    };
    EvdevDeviceError {
        path,
        permission_denied,
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests;
