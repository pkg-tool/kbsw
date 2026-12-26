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
use kbd53_i18n::tr;
use kbd53_platform::{InputInjector, InputSource, PlatformError};
use objc2_core_foundation::{
    kCFRunLoopDefaultMode, CFMachPort, CFRetained, CFRunLoop, CFRunLoopRunResult,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
    CGPreflightListenEventAccess, CGPreflightPostEventAccess,
};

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
    if !CGPreflightListenEventAccess() || !CGPreflightPostEventAccess() {
        return Err(PlatformError::PermissionDenied(
            tr(
                "Нужны разрешения macOS «Мониторинг ввода» и «Универсальный доступ»",
                "macOS Input Monitoring and Accessibility permissions are required",
            )
            .into(),
        ));
    }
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
        let run_loop = CFRunLoop::current().ok_or_else(|| {
            unavailable(tr("Цикл событий Quartz недоступен", "No Quartz run loop"))
        })?;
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
        .ok_or_else(|| {
            unavailable(tr(
                "Не удалось создать перехватчик событий Quartz",
                "Cannot create Quartz event tap",
            ))
        })?;
        let source = CFMachPort::new_run_loop_source(None, Some(&port), 0).ok_or_else(|| {
            unavailable(tr(
                "Не удалось подключить перехватчик событий Quartz",
                "Cannot schedule Quartz event tap",
            ))
        })?;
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
                    Some(CGEventType::TapDisabledByTimeout) => {
                        if let Err(error) = check_access() {
                            break Err(error);
                        }
                        CGEvent::tap_enable(&port, true);
                    }
                    Some(_) => {
                        break Err(unavailable(tr(
                            "Перехватчик событий Quartz отключён системой или пользователем",
                            "Quartz event tap disabled by user",
                        )));
                    }
                    None if status == CFRunLoopRunResult::HandledSource => continue,
                    None => {}
                }
                if matches!(
                    status,
                    CFRunLoopRunResult::Finished | CFRunLoopRunResult::Stopped
                ) || !CGEvent::tap_is_enabled(&port)
                {
                    break Err(unavailable(tr(
                        "Перехватчик событий Quartz остановлен",
                        "Quartz event tap stopped",
                    )));
                }
            }
        } else {
            Err(unavailable(tr(
                "Не удалось включить перехватчик событий Quartz",
                "Cannot enable Quartz event tap",
            )))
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
        tap.disabled.set(Some(ty));
        tap.reset();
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
            .map_err(|e| {
                PlatformError::io(
                    tr(
                        "запуск перехватчика событий Quartz",
                        "start Quartz event tap",
                    ),
                    e,
                )
            })?;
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
        unavailable(tr(
            "Поток событий Quartz завершился",
            "Quartz event thread exited",
        ))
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

pub struct MacInjector {
    map: Option<LayoutMap>,
}

impl MacInjector {
    pub fn open() -> Result<Self, PlatformError> {
        check_access()?;
        Ok(Self { map: None })
    }
}

fn key_pair(
    events: &mut Vec<CFRetained<CGEvent>>,
    source: &CGEventSource,
    code: u16,
    shift: bool,
    ch: Option<char>,
) -> Result<(), PlatformError> {
    let flags = if shift {
        CGEventFlags::MaskShift
    } else {
        CGEventFlags::empty()
    };
    for down in [true, false] {
        let event = CGEvent::new_keyboard_event(Some(source), code, down).ok_or_else(|| {
            unavailable(tr(
                "Не удалось создать событие клавиатуры Quartz",
                "Cannot allocate Quartz keyboard event",
            ))
        })?;
        CGEvent::set_flags(Some(&event), flags);
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::EventSourceUserData,
            OWN_EVENT,
        );
        if let Some(ch) = ch {
            let mut buffer = [0; 2];
            let units = ch.encode_utf16(&mut buffer);
            // SAFETY: Quartz copies exactly this many UTF-16 code units.
            unsafe {
                CGEvent::keyboard_set_unicode_string(
                    Some(&event),
                    units.len() as _,
                    units.as_ptr(),
                );
            }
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
        return Err(unavailable(tr("Пустое исправление", "Empty correction")));
    }
    let mut events = Vec::new();
    for _ in 0..count {
        key_pair(&mut events, source, 0x33, false, None)?;
    }
    for ch in text.chars() {
        let (code, shift) = typing_key(map, ch).ok_or_else(|| {
            unavailable(tr(
                "Раскладка клавиатуры изменилась",
                "Keyboard layout changed",
            ))
        })?;
        key_pair(&mut events, source, code, shift, Some(ch))?;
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
            return Err(PlatformError::Unsupported(
                tr(
                    "Символы отсутствуют в раскладке клавиатуры",
                    "Text outside keyboard layout",
                )
                .into(),
            ));
        }
        Ok(())
    }

    fn replace(
        &mut self,
        count: u32,
        text: &str,
        check_input: &dyn Fn() -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let map = self.map.as_ref().ok_or_else(|| {
            unavailable(tr(
                "Раскладка клавиатуры не определена",
                "No keyboard layout",
            ))
        })?;
        let source = CGEventSource::new(CGEventSourceStateID::Private).ok_or_else(|| {
            unavailable(tr(
                "Не удалось создать источник событий Quartz",
                "Cannot create Quartz keyboard source",
            ))
        })?;
        CGEventSource::set_local_events_suppression_interval(Some(&source), 0.0);
        let events = replacement_events(&source, map, count, text)?;
        check_access()?;
        let held = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState);
        if held.intersects(
            CGEventFlags::MaskShift
                | CGEventFlags::MaskAlphaShift
                | CGEventFlags::MaskControl
                | CGEventFlags::MaskAlternate
                | CGEventFlags::MaskCommand,
        ) {
            return Err(unavailable(tr(
                "Во время исправления удерживалась клавиша-модификатор",
                "Modifier held during correction",
            )));
        }
        // Give the receiving app time to drain long replacements. Never split
        // a key pair or delay short corrections on the normal typing path.
        for (index, batch) in events.chunks(32).enumerate() {
            if index != 0 {
                thread::sleep(Duration::from_micros(500));
            }
            check_input()?;
            for event in batch {
                CGEvent::post(SESSION, Some(event));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests;
