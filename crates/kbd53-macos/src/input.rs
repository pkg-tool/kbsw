//! Quartz callbacks only forward physical events. All focus checks, layout
//! changes and text processing happen outside the event tap.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, Sender};
use kbd53_core::{EventKind, Layout, LayoutId, LayoutMap, RawKeyEvent};
use kbd53_i18n::text;
use kbd53_platform::{InputInjector, InputSource, PlatformError};
use objc2_core_foundation::{
    kCFRunLoopDefaultMode, CFMachPort, CFRetained, CFRunLoop, CFRunLoopRunResult,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};

use crate::delivery::post_batches;
use crate::keys::{load_shortcuts, typing_key, Keyboard};

#[cfg(feature = "native-check")]
mod appkit;
#[cfg(feature = "native-check")]
pub use appkit::check_text_view;

const SESSION: CGEventTapLocation = CGEventTapLocation::SessionEventTap;
const OWN_EVENT: i64 = i64::from_be_bytes(*b"kbd53mac");

fn unavailable(reason: &str) -> PlatformError {
    PlatformError::Unavailable(reason.into())
}

fn check_access() -> Result<(), PlatformError> {
    unsafe extern "C" {
        fn kbd53_access_granted() -> bool;
    }
    // SAFETY: this preflight has no arguments or retained state. It uses
    // only non-prompting TCC queries, including Accessibility trust.
    if !unsafe { kbd53_access_granted() } {
        return Err(PlatformError::PermissionDenied(
            text::mac_permissions_needed().into(),
        ));
    }
    Ok(())
}

fn recover_tap(
    reason: CGEventType,
    preflight: impl FnOnce() -> Result<(), PlatformError>,
    enable: impl FnOnce(),
) -> Result<(), PlatformError> {
    if reason != CGEventType::TapDisabledByTimeout {
        return Err(unavailable(text::mac_tap_disabled()));
    }
    preflight()?;
    enable();
    Ok(())
}

struct Tap {
    keyboard: Cell<Keyboard>,
    disabled: Cell<Option<CGEventType>>,
    shortcut: Arc<AtomicU32>,
    sender: Sender<RawKeyEvent>,
    backlog: Receiver<RawKeyEvent>,
}

impl Tap {
    fn new(shortcut: Arc<AtomicU32>, capacity: usize) -> Self {
        let (sender, backlog) = bounded(capacity);
        Self {
            keyboard: Cell::default(),
            disabled: Cell::default(),
            shortcut,
            sender,
            backlog,
        }
    }

    fn reset(&self) {
        self.keyboard.set(Keyboard::default());
        // The tap is the only sender. Discard the bounded, now unreliable
        // history and ensure the next event seen by the consumer is a reset.
        while self.backlog.try_recv().is_ok() {}
        let _ = self.sender.try_send(RawKeyEvent::reset(Instant::now()));
    }

    fn handle(&self, ty: CGEventType, event: &CGEvent) -> bool {
        let field = |key| CGEvent::integer_value_field(Some(event), key);
        if field(CGEventField::EventSourceUserData) == OWN_EVENT {
            return false;
        }
        let now = Instant::now();
        let (raw, reserved) = match ty {
            CGEventType::KeyDown | CGEventType::KeyUp | CGEventType::FlagsChanged => {
                let mac =
                    u16::try_from(field(CGEventField::KeyboardEventKeycode)).unwrap_or(u16::MAX);
                let phase = match ty {
                    // Fn can be necessary to reach F12 on laptop keyboards.
                    CGEventType::FlagsChanged if mac == 0x3f => return false,
                    CGEventType::FlagsChanged => None,
                    CGEventType::KeyUp => Some(EventKind::Release),
                    _ if field(CGEventField::KeyboardEventAutorepeat) != 0 => {
                        Some(EventKind::Repeat)
                    }
                    _ => Some(EventKind::Press),
                };
                let mut keyboard = self.keyboard.take();
                let key = keyboard.key(
                    mac,
                    phase,
                    CGEvent::flags(Some(event)).bits(),
                    load_shortcuts(&self.shortcut),
                    now,
                );
                self.keyboard.set(keyboard);
                key
            }
            CGEventType::LeftMouseDown
            | CGEventType::RightMouseDown
            | CGEventType::OtherMouseDown
            | CGEventType::ScrollWheel => (RawKeyEvent::press(RawKeyEvent::POINTER, now), false),
            CGEventType::LeftMouseUp => {
                let mut raw = RawKeyEvent::press(RawKeyEvent::POINTER, now);
                raw.kind = EventKind::Release;
                (raw, false)
            }
            _ => return false,
        };
        if self.sender.try_send(raw).is_err() {
            self.reset();
            return false;
        }
        reserved
    }

    fn run(&self, stop: &AtomicBool, ready: Sender<()>) -> Result<(), PlatformError> {
        let mask = [
            CGEventType::KeyDown,
            CGEventType::KeyUp,
            CGEventType::FlagsChanged,
            CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp,
            CGEventType::RightMouseDown,
            CGEventType::OtherMouseDown,
            CGEventType::ScrollWheel,
        ]
        .into_iter()
        .fold(0_u64, |mask, ty| mask | (1 << ty.0));
        let run_loop =
            CFRunLoop::current().ok_or_else(|| unavailable(text::mac_no_quartz_loop()))?;
        // SAFETY: this tap's only source runs on this thread. The borrow of
        // self outlives source removal and Mach port invalidation below.
        let port = unsafe {
            CGEvent::tap_create(
                SESSION,
                CGEventTapPlacement::TailAppendEventTap,
                CGEventTapOptions::Default,
                mask,
                Some(callback),
                ptr::from_ref(self).cast_mut().cast(),
            )
        }
        .ok_or_else(|| unavailable(text::mac_tap_create()))?;
        let source = CFMachPort::new_run_loop_source(None, Some(&port), 0)
            .ok_or_else(|| unavailable(text::mac_tap_schedule()))?;
        // SAFETY: CoreFoundation provides this immutable process-lifetime constant.
        let mode = unsafe { kCFRunLoopDefaultMode };
        run_loop.add_source(Some(&source), mode);
        CGEvent::tap_enable(&port, true);
        let result = if CGEvent::tap_is_enabled(&port) {
            let _ = ready.send(());
            loop {
                if stop.load(Ordering::Acquire) {
                    break Ok(());
                }
                // Bound shutdown latency even when the keyboard is idle.
                let status = CFRunLoop::run_in_mode(mode, 0.1, true);
                match self.disabled.take() {
                    Some(reason) => {
                        if let Err(error) = recover_tap(reason, check_access, || {
                            CGEvent::tap_enable(&port, true);
                        }) {
                            break Err(error);
                        }
                    }
                    None if status == CFRunLoopRunResult::HandledSource => continue,
                    None => {}
                }
                if matches!(
                    status,
                    CFRunLoopRunResult::Finished | CFRunLoopRunResult::Stopped
                ) || !CGEvent::tap_is_enabled(&port)
                {
                    break Err(unavailable(text::mac_tap_stopped()));
                }
            }
        } else {
            Err(unavailable(text::mac_tap_enable()))
        };
        run_loop.remove_source(Some(&source), mode);
        port.invalidate();
        self.reset();
        result
    }
}

unsafe extern "C-unwind" fn callback(
    _: CGEventTapProxy,
    ty: CGEventType,
    event: NonNull<CGEvent>,
    info: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: Tap::run registered this shared reference on its own run loop.
    let tap = unsafe { &*info.cast::<Tap>() };
    if matches!(
        ty,
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
    ) {
        // A timeout must not erase a user's request to disable the tap.
        if tap.disabled.get() != Some(CGEventType::TapDisabledByUserInput) {
            tap.disabled.set(Some(ty));
        }
        tap.reset();
        return event.as_ptr();
    }
    if tap.disabled.get().is_some() {
        return event.as_ptr();
    }
    // SAFETY: Quartz lends the event for this callback. We never retain it.
    if tap.handle(ty, unsafe { event.as_ref() }) {
        return ptr::null_mut();
    }
    event.as_ptr()
}

pub struct MacInput {
    events: Receiver<RawKeyEvent>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<(), PlatformError>>>,
}

impl MacInput {
    pub fn open(shortcut: Arc<AtomicU32>) -> Result<Self, PlatformError> {
        check_access()?;
        let tap = Tap::new(shortcut, 256);
        let events = tap.backlog.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let (ready, started) = bounded(1);
        let worker = thread::Builder::new()
            .name("kbd53-quartz".into())
            .spawn(move || tap.run(&stopping, ready))
            .map_err(|e| PlatformError::io(text::mac_tap_start(), e))?;
        let mut input = Self {
            events,
            stop,
            worker: Some(worker),
        };
        if started.recv().is_err() {
            return Err(input.worker_error());
        }
        Ok(input)
    }

    fn worker_error(&mut self) -> PlatformError {
        if let Some(worker) = self.worker.take() {
            if let Ok(Err(error)) = worker.join() {
                return error;
            }
        }
        unavailable(text::mac_thread_exit())
    }
}

impl InputSource for MacInput {
    fn poll(&mut self, timeout: Duration) -> Result<Option<RawKeyEvent>, PlatformError> {
        match self.events.recv_timeout(timeout) {
            Ok(event) => Ok(Some(event)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(self.worker_error()),
        }
    }
}

impl Drop for MacInput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) struct MacInjector {
    map: Option<LayoutMap>,
    can_write: Box<dyn Fn() -> bool + Send>,
}

impl MacInjector {
    pub(crate) fn open(
        can_write: impl Fn() -> bool + Send + 'static,
    ) -> Result<Self, PlatformError> {
        check_access()?;
        Ok(Self {
            map: None,
            can_write: Box::new(can_write),
        })
    }
}

fn key_pair(
    events: &mut Vec<CFRetained<CGEvent>>,
    source: &CGEventSource,
    code: u16,
    shift: bool,
    ch: char,
) -> Result<(), PlatformError> {
    let flags = if shift {
        CGEventFlags::MaskShift
    } else {
        CGEventFlags::empty()
    };
    let mut buffer = [0; 2];
    let units = ch.encode_utf16(&mut buffer);
    for down in [true, false] {
        let event = CGEvent::new_keyboard_event(Some(source), code, down)
            .ok_or_else(|| unavailable(text::mac_event_failed()))?;
        CGEvent::set_flags(Some(&event), flags);
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::EventSourceUserData,
            OWN_EVENT,
        );
        // SAFETY: Quartz copies exactly this many UTF-16 code units.
        unsafe {
            CGEvent::keyboard_set_unicode_string(Some(&event), units.len() as _, units.as_ptr());
        }
        events.push(event);
    }
    Ok(())
}

// Allocate the entire edit before posting. With an active selection the
// first character replaces it directly, so count is zero.
fn replacement_events(
    source: &CGEventSource,
    map: &LayoutMap,
    count: u32,
    text: &str,
) -> Result<Vec<CFRetained<CGEvent>>, PlatformError> {
    if text.is_empty() {
        return Err(unavailable(text::empty_correction()));
    }
    let mut events = Vec::new();
    for _ in 0..count {
        // AppKit binds backward deletion to NSDeleteCharacter. A bare
        // virtual key can reach a text view without a character to bind.
        key_pair(&mut events, source, 0x33, false, '\x7f')?;
    }
    for ch in text.chars() {
        let (code, shift) =
            typing_key(map, ch).ok_or_else(|| unavailable(text::input_layout_changed()))?;
        key_pair(&mut events, source, code, shift, ch)?;
    }
    Ok(events)
}

impl InputInjector for MacInjector {
    fn set_layout_context(&mut self, layouts: &[Layout], current: LayoutId) {
        self.map = layouts
            .iter()
            .find(|l| l.id == current)
            .map(|l| l.map.clone());
    }

    fn validate_text(&self, layout: &Layout, text: &str) -> Result<(), PlatformError> {
        if text.is_empty() || !text.chars().all(|ch| typing_key(&layout.map, ch).is_some()) {
            return Err(PlatformError::Unsupported(text::input_unsupported().into()));
        }
        Ok(())
    }

    fn replace(
        &mut self,
        count: u32,
        text: &str,
        check_input: &dyn Fn() -> Result<(), PlatformError>,
        _check_field: &mut dyn FnMut() -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let map = self
            .map
            .as_ref()
            .ok_or_else(|| unavailable(text::input_no_layout()))?;
        let source = CGEventSource::new(CGEventSourceStateID::Private)
            .ok_or_else(|| unavailable(text::mac_source_create()))?;
        CGEventSource::set_local_events_suppression_interval(Some(&source), 0.0);
        let events = replacement_events(&source, map, count, text)?;
        // This native probe validates the field, generation, secure input
        // and keyboard source together, including before the first batch.
        let ready = || {
            if !(self.can_write)() {
                return Err(unavailable(text::input_context_changed()));
            }
            let held = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState);
            if held.intersects(
                CGEventFlags::MaskShift
                    | CGEventFlags::MaskAlphaShift
                    | CGEventFlags::MaskControl
                    | CGEventFlags::MaskAlternate
                    | CGEventFlags::MaskCommand,
            ) {
                return Err(unavailable(text::input_modifier()));
            }
            Ok(())
        };
        post_batches(&events, ready, check_input, |event| {
            CGEvent::post(SESSION, Some(event));
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
