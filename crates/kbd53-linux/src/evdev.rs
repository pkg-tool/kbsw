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
use std::io::{self, Read};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kbd53_core::event::{EventKind, ModState, RawKeyEvent};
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
use crate::VIRTUAL_DEVICE_NAME;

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

/// Relevant udev input-classification properties.  The database is advisory:
/// if it is unavailable we fail open to the positive evdev typing predicate.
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
}

impl Device {
    fn is_keyboard(&self) -> bool {
        matches!(self.role, DeviceRole::Keyboard(_))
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
}

#[derive(Clone, Copy)]
enum ScanMode {
    Inspect,
    Capture,
}

#[derive(Default)]
struct DiscoveryScan {
    keyboards: usize,
    errors: Vec<EvdevDeviceError>,
    devices: Vec<Device>,
}

impl DiscoveryScan {
    fn run(paths: Vec<PathBuf>, mode: ScanMode) -> Self {
        let mut scan = Self::default();
        for path in paths {
            if let Err(error) = scan.probe_device(&path, mode) {
                if !is_not_found_error(&error) {
                    scan.errors.push(summarize_inspection_error(path, error));
                }
            }
        }
        scan
    }

    fn probe_device(&mut self, path: &Path, mode: ScanMode) -> Result<(), PlatformError> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)
            .map_err(|e| PlatformError::io(format!("open({})", path.display()), e))?;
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
        let properties = read_udev_input_properties(&file);
        if properties.is_some_and(|p| p.other_seat) {
            return Ok(());
        }
        let rel_bits = if bit_is_set(&evtypes, usize::from(EV_REL)) {
            read_bits::<{ (REL_MAX + 8) / 8 }>(fd, EV_REL)?
        } else {
            [0; (REL_MAX + 8) / 8]
        };
        // Only a plausible keyboard warrants walking its physical HID tree.
        let siblings = if bit_is_set(&key_bits, usize::from(KEY_SPACE)) {
            read_physical_sibling_roles(&file)
        } else {
            None
        };
        let role = match classify_discovered_device(
            &name,
            &evtypes,
            &key_bits,
            &rel_bits,
            properties,
            siblings.as_deref(),
        ) {
            Ok(()) => {
                debug!(device = %path.display(), "typing keyboard available");
                let held = match mode {
                    ScanMode::Inspect => HeldModifiers::default(),
                    ScanMode::Capture => read_modifiers(fd)?,
                };
                self.keyboards += 1;
                DeviceRole::Keyboard(held)
            }
            Err(reason) => {
                if !has_pointer_buttons(&key_bits) {
                    return Ok(());
                }
                debug!(device = %path.display(), ?reason, "pointer only");
                if properties.is_some_and(|p| p.touchpad) {
                    DeviceRole::Touchpad
                } else {
                    DeviceRole::Pointer
                }
            }
        };
        if matches!(mode, ScanMode::Capture) {
            restrict_event_types(fd);
            self.devices.push(Device {
                file,
                path: path.to_path_buf(),
                role,
                dropped: false,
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
        let scan = DiscoveryScan::run(paths, ScanMode::Inspect);
        // An unrelated inaccessible node is harmless if we have a keyboard.
        if scan.keyboards == 0 && scan.errors.iter().any(|e| e.permission_denied) {
            return Err(PlatformError::PermissionDenied("/dev/input".into()));
        }
        Ok(scan.keyboards)
    }

    /// Open all typing keyboards and watch pointer buttons for focus changes.
    pub fn open_all() -> Result<Self, PlatformError> {
        Self::open_from_directory(PathBuf::from("/dev/input"))
    }

    fn open_from_directory(input_dir: PathBuf) -> Result<Self, PlatformError> {
        let mut reader = Self {
            devices: Vec::new(),
            pending: VecDeque::with_capacity(64),
            input_dir,
            quarantined_until: HashMap::new(),
            next_reconcile_at: Instant::now(),
            last_errors: Vec::new(),
        };
        reader.reconcile_if_due()?;
        Ok(reader)
    }

    fn has_keyboard(&self) -> bool {
        self.devices.iter().any(Device::is_keyboard)
    }

    fn reconcile_if_due(&mut self) -> Result<(), PlatformError> {
        let now = Instant::now();
        if now < self.next_reconcile_at {
            return Ok(());
        }
        self.next_reconcile_at = now + RECONCILE_INTERVAL;
        let listed = match event_paths(&self.input_dir) {
            Ok(paths) => paths,
            Err(error) if self.has_keyboard() => {
                warn!(%error, "could not rescan input directory, keeping open keyboards");
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let paths = self.scan_candidates(listed, now);
        self.merge_discovery(DiscoveryScan::run(paths, ScanMode::Capture))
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
            if let Some(error) = errors.first() {
                return Err(PlatformError::Unavailable(format!(
                    "no readable typing keyboard, failed to inspect {}: {}",
                    error.path.display(),
                    error.message
                )));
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
        let poll_timeout = timeout.min(until_reconcile);
        let mut pollfds: Vec<libc::pollfd> = self
            .devices
            .iter()
            .map(|d| libc::pollfd {
                fd: d.file.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        // Avoid spinning on the final fraction of a millisecond before
        // reconciliation. Explicit non-blocking polls still use zero.
        let timeout_ms = poll_timeout
            .as_nanos()
            .div_ceil(1_000_000)
            .try_into()
            .unwrap_or(i32::MAX);
        // SAFETY: pollfds holds one initialized record per descriptor and
        // remains alive until poll returns. An empty slice waits for hotplug.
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
        if n == 0 {
            return self.reconcile_if_due();
        }
        self.process_polled_devices(&pollfds)
    }

    fn process_polled_devices(&mut self, pollfds: &[libc::pollfd]) -> Result<(), PlatformError> {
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
        if !removed.is_empty() {
            self.remove_devices(removed);
        }
        if let Some(error) = read_error {
            if !self.has_keyboard() {
                return Err(error);
            }
            warn!(%error, "input device read failed, will retry");
        }
        Ok(())
    }
}

impl InputSource for EvdevReader {
    fn poll(&mut self, timeout: Duration) -> Result<Option<RawKeyEvent>, PlatformError> {
        let started = Instant::now();
        while self.pending.is_empty() {
            self.poll_devices(timeout.saturating_sub(started.elapsed()))?;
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
        return Err(PlatformError::Malformed(format!(
            "evdev short read: {n} bytes"
        )));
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

fn read_udev_input_properties(file: &File) -> Option<UdevInputProperties> {
    let rdev = file.metadata().ok()?.rdev();
    let major = libc::major(rdev);
    let minor = libc::minor(rdev);
    let mut props = read_udev_input_properties_for_devnum(major, minor)?;
    if props.keyboard && props.mouse {
        props.virtual_input = std::fs::canonicalize(format!("/sys/dev/char/{major}:{minor}"))
            .is_ok_and(|path| path.starts_with("/sys/devices/virtual/input"));
    }
    Some(props)
}

fn read_udev_input_properties_for_devnum(
    major: libc::c_uint,
    minor: libc::c_uint,
) -> Option<UdevInputProperties> {
    let raw = std::fs::read_to_string(format!("/run/udev/data/c{major}:{minor}")).ok()?;
    let seat = std::env::var("XDG_SEAT").unwrap_or_default();
    Some(parse_udev_input_properties(&raw, &seat))
}

/// Collect udev roles for all event nodes below the nearest physical USB/HID
/// parent.  Razer-style devices expose the pointer and macro-keyboard
/// interfaces on different USB HID interfaces, so looking only at the
/// current event node misses the primary-mouse role.
///
/// Failure is deliberately non-fatal and represented as `None`: containers
/// often lack `/sys` or `/run/udev`, where the positive typing predicate is
/// the safe fallback.
fn read_physical_sibling_roles(file: &File) -> Option<Vec<InputNodeRole>> {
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
        let Some(properties) = read_udev_input_properties_for_devnum(major, minor) else {
            continue;
        };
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
mod tests {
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
        let keychron =
            parse_udev_input_properties("E:ID_INPUT=1\nE:ID_INPUT_KEYBOARD=1\n", "seat0");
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
        EvdevReader {
            devices: Vec::new(),
            pending: VecDeque::new(),
            input_dir: std::env::temp_dir(),
            quarantined_until: HashMap::new(),
            next_reconcile_at: Instant::now() + Duration::from_secs(60),
            last_errors: Vec::new(),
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
        reader.process_polled_devices(&pollfds).unwrap();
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
        let mut reader = EvdevReader::open_from_directory(dir.clone()).unwrap();
        assert!(reader.devices.is_empty());
        reader.next_reconcile_at = Instant::now();
        reader.reconcile_if_due().unwrap();
        assert!(reader.devices.is_empty());
        assert!(reader.next_reconcile_at > Instant::now());
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn event_listing_is_sorted_and_ignores_non_event_paths() {
        let dir =
            std::env::temp_dir().join(format!("kbd53-evdev-list-test-{}", std::process::id()));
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
}
