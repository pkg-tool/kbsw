//! A single virtual keyboard shared by layout shortcuts and text corrections.

use std::cell::OnceCell;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

use kbd53_core::{Layout, LayoutId, LayoutMap};
use kbd53_i18n::text;
use kbd53_platform::{InputInjector, PlatformError};

use crate::ioc::{
    input_event, input_id, ui_dev_create, ui_dev_destroy, ui_dev_setup, ui_set_evbit,
    ui_set_keybit, uinput_setup, EV_KEY, EV_SYN, KEY_BACKSPACE, KEY_LEFTSHIFT, KEY_SPACE,
    SYN_REPORT, UINPUT_MAX_NAME_SIZE,
};
use crate::{SessionAccess, VIRTUAL_DEVICE_NAME};

// The text keys and supported desktop shortcuts are all in this range.
// Registering KEY_MAX would also advertise mouse and gamepad buttons.
const LAST_KEY: u16 = 127;
// Keep individual writes below the small event queues of evdev clients.
const BATCH_SIZE: usize = 24;
// A short replacement fits in one write below evdev's minimum 64-event
// ring size. Avoid a cancellation point between deleting and retyping it.
const SINGLE_EDIT_LIMIT: usize = 60;

pub struct UinputInjector {
    keyboard: OnceCell<Keyboard>,
    create: fn() -> Result<File, PlatformError>,
    map: Option<LayoutMap>,
    session: SessionAccess,
}

struct Keyboard {
    file: File,
    ready_at: Instant,
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        // SAFETY: UI_DEV_DESTROY takes no argument. Closing the last fd
        // also tears down the keyboard if the ioctl fails.
        unsafe {
            libc::ioctl(self.file.as_raw_fd(), ui_dev_destroy() as _);
        }
    }
}

impl UinputInjector {
    pub fn open() -> Result<Self, PlatformError> {
        Self::open_for_session(SessionAccess::unmanaged())
    }

    pub fn open_for_session(session: SessionAccess) -> Result<Self, PlatformError> {
        Self::open_with(session, Self::create_keyboard)
    }

    fn open_with(
        session: SessionAccess,
        create: fn() -> Result<File, PlatformError>,
    ) -> Result<Self, PlatformError> {
        Ok(Self {
            keyboard: OnceCell::from(Keyboard {
                file: create()?,
                ready_at: Instant::now(),
            }),
            create,
            map: None,
            session,
        })
    }

    fn create_keyboard() -> Result<File, PlatformError> {
        let file = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open("/dev/uinput")
            .map_err(|e| PlatformError::io("open(/dev/uinput)", e))?;
        let fd = file.as_raw_fd();
        let operation = text::input_uinput_bit();
        let enable = |request: u32, bit: u16| {
            // SAFETY: UI_SET_EVBIT and UI_SET_KEYBIT take an integer value.
            let rc = unsafe { libc::ioctl(fd, request as _, libc::c_int::from(bit)) };
            check_ioctl(rc, operation)
        };
        enable(ui_set_evbit(), EV_KEY)?;
        for code in 1..=LAST_KEY {
            enable(ui_set_keybit(), code)?;
        }

        let mut name = [0 as libc::c_char; UINPUT_MAX_NAME_SIZE];
        for (out, byte) in name.iter_mut().zip(VIRTUAL_DEVICE_NAME.bytes()) {
            *out = byte as libc::c_char;
        }
        let setup = uinput_setup {
            id: input_id {
                bustype: 0x06,
                vendor: 0x4b62,
                product: 0x3533,
                version: 1,
            },
            name,
            ff_effects_max: 0,
        };
        // SAFETY: setup is an initialized kernel ABI structure valid for this call.
        let rc = unsafe { libc::ioctl(fd, ui_dev_setup() as _, &setup) };
        check_ioctl(rc, "UI_DEV_SETUP")?;
        // SAFETY: UI_DEV_CREATE has no argument and fd is still open.
        let rc = unsafe { libc::ioctl(fd, ui_dev_create() as _) };
        check_ioctl(rc, "UI_DEV_CREATE")?;
        Ok(file)
    }

    fn restore_keyboard(&self) -> Result<(), PlatformError> {
        if self.keyboard.get().is_none() {
            // The desktop needs time to notice a replacement input device.
            // Never delay an in-progress edit waiting for it.
            let _ = self.keyboard.set(Keyboard {
                file: (self.create)()?,
                ready_at: Instant::now() + Duration::from_millis(250),
            });
        }
        Ok(())
    }

    fn grant(&self) -> Result<(u64, &File), PlatformError> {
        let grant = self.session.grant().ok_or_else(context_changed)?;
        self.restore_keyboard()?;
        let keyboard = self.keyboard.get().expect("keyboard initialized");
        if Instant::now() < keyboard.ready_at {
            return Err(PlatformError::Unavailable("/dev/uinput".into()));
        }
        Ok((grant, &keyboard.file))
    }

    fn dispatch(
        &mut self,
        events: &[input_event],
        check_input: &dyn Fn() -> Result<(), PlatformError>,
        check_field: &mut dyn FnMut() -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let (grant, mut file) = self.grant()?;
        let guard = || {
            check_input()?;
            if self.session.grant() != Some(grant) {
                return Err(context_changed());
            }
            Ok(())
        };
        let result = send(&mut file, events, |continuation| {
            guard()?;
            if continuation {
                check_field()?;
                guard()?;
            }
            Ok(())
        });
        match result {
            Ok(()) => Ok(()),
            Err(SendError::Stopped(error)) => Err(error),
            Err(SendError::Write(error)) => {
                // A failed write can stop in the middle of Shift+key. Release
                // all virtual keys by tearing down this device. Never continue
                // the interrupted operation on the replacement keyboard.
                self.keyboard.take();
                if self.session.grant() == Some(grant) {
                    if let Err(error) = self.restore_keyboard() {
                        tracing::warn!(%error, "could not restore virtual keyboard, will retry");
                    }
                }
                Err(PlatformError::io("write(/dev/uinput)", error))
            }
        }
    }
}

fn context_changed() -> PlatformError {
    PlatformError::Unavailable(text::input_context_changed().into())
}

fn pacing(events: usize, erase_only: bool) -> (usize, Duration) {
    if events <= SINGLE_EDIT_LIMIT {
        (SINGLE_EDIT_LIMIT, Duration::ZERO)
    } else if erase_only {
        // A separate erase pass precedes an asynchronous text commit.
        // Give the editor time to process long runs of Backspace. A burst
        // of more than a hundred can still be queued when insertion starts.
        (16, Duration::from_millis(3))
    } else {
        (BATCH_SIZE, Duration::from_millis(1))
    }
}

#[derive(Debug)]
enum SendError {
    Stopped(PlatformError),
    Write(io::Error),
}

fn send(
    file: &mut impl Write,
    mut events: &[input_event],
    mut check: impl FnMut(bool) -> Result<(), PlatformError>,
) -> Result<(), SendError> {
    let erase_only = matches!(events, [.., last, _] if last.code == KEY_BACKSPACE);
    let total = events.len();
    let (batch, gap) = pacing(total, erase_only);
    if total % 4 != 0 || matches!(events, [.., last, _] if last.value != 0) {
        return Err(SendError::Stopped(PlatformError::Malformed(
            text::input_key_chord().into(),
        )));
    }
    while !events.is_empty() {
        let mut len = events.len().min(batch);
        // Replacement chords occupy four events, or eight with Shift.
        // A press before the final SYN_REPORT means both keys are down.
        // Desktop shortcuts are always sent as one complete packet.
        // Only a split can cut a chord. The final release was checked
        // above and the final batch must always make forward progress.
        if len != events.len() && events[len - 2].value == 1 {
            len -= 4;
        }
        if let Err(error) = check(events.len() != total) {
            return Err(SendError::Stopped(match error {
                PlatformError::InputQueued if events.len() != total => context_changed(),
                other => other,
            }));
        }
        let (chunk, rest) = events.split_at(len);
        // SAFETY: input_event has the C kernel layout. All fields are initialized
        // and its size (timeval + 2*u16 + i32) has no inter-field or tail padding.
        let bytes = unsafe {
            std::slice::from_raw_parts(chunk.as_ptr().cast::<u8>(), std::mem::size_of_val(chunk))
        };
        // A short kernel write may have consumed complete transitions or
        // half a chord. Never replay the rest against an unverified target.
        match file.write(bytes) {
            Ok(n) if n == bytes.len() => {}
            Ok(_) => return Err(SendError::Write(io::ErrorKind::WriteZero.into())),
            Err(error) => return Err(SendError::Write(error)),
        }
        events = rest;
        if !events.is_empty() {
            std::thread::sleep(gap);
        }
    }
    Ok(())
}

fn check_ioctl(rc: libc::c_int, operation: &str) -> Result<(), PlatformError> {
    if rc < 0 {
        Err(PlatformError::io(
            operation,
            std::io::Error::last_os_error(),
        ))
    } else {
        Ok(())
    }
}

fn encode(map: &LayoutMap, ch: char) -> Result<(u16, bool), PlatformError> {
    let (code, shift) = match ch {
        ' ' => return Ok((KEY_SPACE, false)),
        _ => map
            .encode(ch)
            .filter(|(code, _)| (1..=u32::from(LAST_KEY)).contains(code))
            .ok_or_else(|| PlatformError::Unsupported(text::input_unsupported().into()))?,
    };
    Ok((code as u16, shift))
}

fn transition(out: &mut Vec<input_event>, code: u16, pressed: bool) {
    let time = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    out.push(input_event {
        time,
        type_: EV_KEY,
        code,
        value: i32::from(pressed),
    });
    out.push(input_event {
        time,
        type_: EV_SYN,
        code: SYN_REPORT,
        value: 0,
    });
}

fn chord(out: &mut Vec<input_event>, keys: &[u16]) {
    for &code in keys {
        transition(out, code, true);
    }
    for &code in keys.iter().rev() {
        transition(out, code, false);
    }
}

/// Build the entire batch before performing the first destructive action.
fn replacement_events(
    map: &LayoutMap,
    count: u32,
    text: &str,
) -> Result<Vec<input_event>, PlatformError> {
    let mut events = Vec::new();
    for _ in 0..count {
        chord(&mut events, &[KEY_BACKSPACE]);
    }
    for ch in text.chars() {
        let (key, shifted) = encode(map, ch)?;
        if shifted {
            chord(&mut events, &[KEY_LEFTSHIFT, key]);
        } else {
            chord(&mut events, &[key]);
        }
    }
    Ok(events)
}

impl InputInjector for UinputInjector {
    fn erase_delay(&self, count: u32) -> Duration {
        // A press and a release, each followed by SYN_REPORT. No sleep
        // follows the final batch, even when it is full.
        let events = count.saturating_mul(4);
        let (batch, gap) = pacing(events as usize, true);
        gap.saturating_mul(events.saturating_sub(1) / batch as u32)
    }

    fn set_layout_context(&mut self, layouts: &[Layout], current: LayoutId) {
        self.map = layouts
            .iter()
            .find(|l| l.id == current)
            .map(|l| l.map.clone());
    }

    fn validate_text(&self, layout: &Layout, text: &str) -> Result<(), PlatformError> {
        self.grant()?;
        text.chars()
            .try_for_each(|ch| encode(&layout.map, ch).map(|_| ()))
    }

    fn replace(
        &mut self,
        count: u32,
        text: &str,
        check_input: &dyn Fn() -> Result<(), PlatformError>,
        check_field: &mut dyn FnMut() -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let map = self
            .map
            .as_ref()
            .ok_or_else(|| PlatformError::Unavailable(text::input_no_layout().into()))?;
        let events = replacement_events(map, count, text)?;
        self.dispatch(&events, check_input, check_field)
    }

    fn shortcut(&mut self, keys: &[u16]) -> Result<(), PlatformError> {
        if keys.is_empty()
            || keys.len() > SINGLE_EDIT_LIMIT / 4
            || keys.iter().any(|key| !(1..=LAST_KEY).contains(key))
        {
            return Err(PlatformError::Unsupported(
                text::input_layout_shortcut().into(),
            ));
        }
        let mut events = Vec::new();
        chord(&mut events, keys);
        self.dispatch(&events, &|| Ok(()), &mut || Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_injector() -> UinputInjector {
        let mut injector = UinputInjector::open_with(SessionAccess::unmanaged(), || {
            tempfile::tempfile().map_err(|e| PlatformError::io("temporary keyboard", e))
        })
        .unwrap();
        injector.map = Some(crate::keymap::build_for_code("ru+mac").unwrap());
        injector
    }

    fn bytes_sent(injector: &UinputInjector) -> usize {
        injector
            .keyboard
            .get()
            .unwrap()
            .file
            .metadata()
            .unwrap()
            .len() as usize
    }

    #[test]
    fn denied_session_blocks_shortcuts_and_edits_until_revalidated() {
        let mut injector = mock_injector();
        injector.session.set_allowed(false);
        assert!(injector.shortcut(&[125, KEY_SPACE]).is_err());
        assert!(injector
            .replace(2, "пр", &|| Ok(()), &mut || Ok(()))
            .is_err());
        assert_eq!(bytes_sent(&injector), 0);
        injector.session.set_allowed(true);
        injector.shortcut(&[125, KEY_SPACE]).unwrap();
        injector
            .replace(2, "пр", &|| Ok(()), &mut || panic!("short edit"))
            .unwrap();
        assert_eq!(
            bytes_sent(&injector),
            24 * std::mem::size_of::<input_event>()
        );
    }

    #[test]
    fn revalidates_the_field_after_every_pause_between_batches() {
        let mut injector = mock_injector();
        let checks = std::cell::Cell::new(0);
        let mut fields = Vec::new();
        injector
            .replace(
                12,
                "приветпривет",
                &|| {
                    checks.set(checks.get() + 1);
                    Ok(())
                },
                &mut || {
                    fields.push(checks.get());
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(fields, [2, 4, 6]);
        assert_eq!(checks.get(), 7);
        assert_eq!(
            bytes_sent(&injector),
            96 * std::mem::size_of::<input_event>()
        );
    }

    #[test]
    fn field_refusal_or_a_brief_lock_during_revalidation_stops_the_second_batch() {
        for lose_session in [false, true] {
            let mut injector = mock_injector();
            let session = injector.session.clone();
            let result = injector.replace(0, "ПППППППППП", &|| Ok(()), &mut || {
                if lose_session {
                    session.set_allowed(false);
                    session.set_allowed(true);
                    Ok(())
                } else {
                    Err(PlatformError::InputQueued)
                }
            });
            assert!(matches!(result, Err(PlatformError::Unavailable(_))));
            assert_eq!(
                bytes_sent(&injector),
                BATCH_SIZE * std::mem::size_of::<input_event>()
            );
        }
    }

    #[test]
    fn queued_physical_input_between_batches_stops_before_querying_the_field() {
        let mut injector = mock_injector();
        let first = std::cell::Cell::new(true);
        let result = injector.replace(
            16,
            "",
            &|| {
                if first.replace(false) {
                    Ok(())
                } else {
                    Err(PlatformError::InputQueued)
                }
            },
            &mut || panic!("input already arrived"),
        );
        assert!(matches!(result, Err(PlatformError::Unavailable(_))));
        assert_eq!(
            bytes_sent(&injector),
            16 * std::mem::size_of::<input_event>()
        );
    }

    #[test]
    fn short_write_never_replays_part_of_a_chord() {
        struct ShortWrite(usize);
        impl Write for ShortWrite {
            fn write(&mut self, data: &[u8]) -> io::Result<usize> {
                self.0 += 1;
                Ok(data.len().min(2 * std::mem::size_of::<input_event>()))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut keyboard = ShortWrite(0);
        let mut events = Vec::new();
        chord(&mut events, &[KEY_LEFTSHIFT, 35]);
        assert!(matches!(
            send(&mut keyboard, &events, |_| Ok(())),
            Err(SendError::Write(_))
        ));
        assert_eq!(keyboard.0, 1);
    }

    #[test]
    fn a_failed_write_recreates_the_keyboard_without_retrying_the_edit() {
        let mut injector = mock_injector();
        let read_only = tempfile::NamedTempFile::new().unwrap();
        injector.keyboard.get_mut().unwrap().file = File::open(read_only.path()).unwrap();
        let result = injector.replace(5, "Привет", &|| Ok(()), &mut || Ok(()));
        assert!(matches!(result, Err(PlatformError::Io { .. })));
        assert_eq!(bytes_sent(&injector), 0);
        assert!(injector.shortcut(&[KEY_SPACE]).is_err());
        injector.keyboard.get_mut().unwrap().ready_at = Instant::now();
        injector.shortcut(&[KEY_SPACE]).unwrap();
        assert_eq!(
            bytes_sent(&injector),
            4 * std::mem::size_of::<input_event>()
        );
    }

    #[test]
    fn an_interrupted_replacement_never_leaves_shift_down() {
        let mut map = LayoutMap::new();
        map.insert(35, 'р', 'Р');
        let events = replacement_events(&map, 5, "Рррррррррр").unwrap();
        let checks = std::cell::Cell::new(0);
        let mut written = Vec::new();
        let check = |_| {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                return Err(PlatformError::Unavailable("input changed".into()));
            }
            Ok(())
        };
        let result = send(&mut written, &events, check);
        assert!(matches!(
            result,
            Err(SendError::Stopped(PlatformError::Unavailable(_)))
        ));
        assert_eq!(checks.get(), 2);
        // Five complete Backspaces. Shift and the letter start the next batch.
        assert_eq!(written.len(), 20 * std::mem::size_of::<input_event>());
    }

    #[test]
    fn an_incomplete_shift_chord_is_rejected_without_typing() {
        let mut map = LayoutMap::new();
        map.insert(35, 'р', 'Р');
        let events = replacement_events(&map, 0, "Р").unwrap();
        let mut written = Vec::new();
        let result = send(&mut written, &events[..4], |_| {
            panic!("must reject a broken chord before starting a batch")
        });
        assert!(matches!(
            result,
            Err(SendError::Stopped(PlatformError::Malformed(_)))
        ));
        assert!(written.is_empty());
    }

    #[test]
    fn long_replacements_pace_complete_keystrokes_and_check_each_batch() {
        let map = crate::keymap::build_for_code("ru+mac").unwrap();
        let events = replacement_events(&map, 12, "приветпривет").unwrap();
        let mut written = Vec::new();
        let checks = std::cell::RefCell::new(Vec::new());
        send(&mut written, &events, |_| {
            checks.borrow_mut().push(std::time::Instant::now());
            Ok(())
        })
        .unwrap();
        let checks = checks.into_inner();
        assert_eq!(checks.len(), 4);
        assert!(checks
            .windows(2)
            .all(|pair| pair[1].duration_since(pair[0]) >= Duration::from_millis(1)));
        assert_eq!(
            written.len(),
            events.len() * std::mem::size_of::<input_event>()
        );
    }

    #[test]
    fn a_short_word_and_its_replacement_share_a_write() {
        let map = crate::keymap::build_for_code("ru+mac").unwrap();
        for (count, text) in [(6, "привет"), (7, "Привет ")] {
            let events = replacement_events(&map, count, text).unwrap();
            assert!(events.len() < 64);
            let checks = std::cell::Cell::new(0);
            let mut written = Vec::new();
            send(&mut written, &events, |_| {
                checks.set(checks.get() + 1);
                Ok(())
            })
            .unwrap();
            assert_eq!(checks.get(), 1);
            assert_eq!(
                written.len(),
                events.len() * std::mem::size_of::<input_event>()
            );
        }
    }

    #[test]
    fn a_long_erase_only_pass_yields_between_groups_of_four_backspaces() {
        let map = LayoutMap::new();
        for (count, batches) in [(15, 1), (16, 4), (17, 5)] {
            let events = replacement_events(&map, count, "").unwrap();
            let mut written = Vec::new();
            let starts = std::cell::RefCell::new(Vec::new());
            send(&mut written, &events, |_| {
                starts.borrow_mut().push(std::time::Instant::now());
                Ok(())
            })
            .unwrap();
            let starts = starts.into_inner();
            assert_eq!(starts.len(), batches);
            assert!(starts
                .windows(2)
                .all(|p| p[1].duration_since(p[0]) >= Duration::from_millis(3)));
            assert_eq!(
                written.len(),
                events.len() * std::mem::size_of::<input_event>()
            );
        }
    }

    #[test]
    fn erase_estimate_uses_the_same_batches_as_the_writer() {
        let injector = mock_injector();
        for (count, ms) in [(0, 0), (15, 0), (16, 9), (17, 12), (121, 90), (256, 189)] {
            assert_eq!(injector.erase_delay(count), Duration::from_millis(ms));
        }
    }

    #[test]
    fn a_mixed_write_with_more_deletions_than_letters_keeps_normal_batching() {
        let events = replacement_events(&LayoutMap::new(), 16, "  ").unwrap();
        let batches = std::cell::Cell::new(0);
        send(&mut Vec::new(), &events, |_| {
            batches.set(batches.get() + 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(batches.get(), 3);
    }

    #[test]
    fn input_before_the_first_batch_prevents_deletion() {
        let events = replacement_events(&LayoutMap::new(), 6, " ").unwrap();
        let mut written = Vec::new();
        let stop = |_| Err(PlatformError::InputQueued);
        assert!(matches!(
            send(&mut written, &events, stop),
            Err(SendError::Stopped(PlatformError::InputQueued))
        ));
        assert!(written.is_empty());
    }

    #[test]
    fn preflight_rejects_an_untypable_suffix_before_deletion() {
        let mut map = LayoutMap::new();
        map.insert(35, 'р', 'Р');
        assert!(replacement_events(&map, 7, "р🙂").is_err());
        map.insert(0, 'q', 'Q');
        assert!(replacement_events(&map, 1, "q").is_err());
    }

    #[test]
    fn replacement_is_ordered_and_releases_shift_before_space() {
        let map = crate::keymap::build_for_code("ru+mac").unwrap();
        let events = replacement_events(&map, 1, "Пр ").unwrap();
        let keys: Vec<_> = events
            .chunks_exact(2)
            .map(|pair| {
                assert_eq!(pair[0].type_, EV_KEY);
                assert_eq!(pair[1].type_, EV_SYN);
                (pair[0].code, pair[0].value)
            })
            .collect();
        assert_eq!(
            keys,
            [
                (14, 1),
                (14, 0),
                (42, 1),
                (34, 1),
                (34, 0),
                (42, 0),
                (35, 1),
                (35, 0),
                (57, 1),
                (57, 0)
            ]
        );
    }
}
