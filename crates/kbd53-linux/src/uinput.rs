//! A single virtual keyboard shared by layout shortcuts and text corrections.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::time::Duration;

use kbd53_core::{Layout, LayoutId, LayoutMap};
use kbd53_platform::{InputInjector, PlatformError};

use crate::ioc::{
    input_event, input_id, ui_dev_create, ui_dev_destroy, ui_dev_setup, ui_set_evbit,
    ui_set_keybit, uinput_setup, EV_KEY, EV_SYN, KEY_BACKSPACE, KEY_LEFTSHIFT, KEY_SPACE,
    SYN_REPORT, UINPUT_MAX_NAME_SIZE,
};
use crate::VIRTUAL_DEVICE_NAME;

// The text keys and supported desktop shortcuts are all in this range.
// Registering KEY_MAX would also advertise mouse and gamepad buttons.
const LAST_KEY: u16 = 127;
// Keep individual writes below the small event queues of evdev clients.
const BATCH_SIZE: usize = 24;
// A short replacement fits in one write below evdev's minimum 64-event
// ring size. Avoid a cancellation point between deleting and retyping it.
const SINGLE_EDIT_LIMIT: usize = 60;

pub struct UinputInjector {
    file: File,
    map: Option<LayoutMap>,
}

impl UinputInjector {
    pub fn open() -> Result<Self, PlatformError> {
        let file = OpenOptions::new()
            .write(true)
            .open("/dev/uinput")
            .map_err(|e| PlatformError::io("open(/dev/uinput)", e))?;
        let fd = file.as_raw_fd();
        let enable = |request: u32, bit: u16| {
            // SAFETY: UI_SET_EVBIT and UI_SET_KEYBIT take an integer value.
            let rc = unsafe { libc::ioctl(fd, request as _, libc::c_int::from(bit)) };
            check_ioctl(rc, "enable uinput keyboard bit")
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
        Ok(Self { file, map: None })
    }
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

fn send(
    file: &mut impl Write,
    mut events: &[input_event],
    check_input: Option<&dyn Fn() -> Result<(), PlatformError>>,
) -> Result<(), PlatformError> {
    let erase_only = matches!(events, [.., last, _] if last.code == KEY_BACKSPACE);
    let (batch, gap) = pacing(events.len(), erase_only);
    while !events.is_empty() {
        let mut len = events.len().min(batch);
        if let Some(check) = check_input {
            // Replacement chords occupy four events, or eight with Shift.
            // A press before the final SYN_REPORT means both keys are down.
            if events[len - 2].value == 1 {
                len -= 4;
            }
            if len == 0 {
                return Err(PlatformError::Malformed("incomplete key chord".into()));
            }
            check()?;
        }
        let (chunk, rest) = events.split_at(len);
        // SAFETY: input_event has the C kernel layout. All fields are initialized
        // and its size (timeval + 2*u16 + i32) has no inter-field or tail padding.
        let bytes = unsafe {
            std::slice::from_raw_parts(chunk.as_ptr().cast::<u8>(), std::mem::size_of_val(chunk))
        };
        file.write_all(bytes)
            .map_err(|e| PlatformError::io("write(/dev/uinput)", e))?;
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

impl Drop for UinputInjector {
    fn drop(&mut self) {
        // SAFETY: UI_DEV_DESTROY has no argument and the owning file is live.
        unsafe {
            libc::ioctl(self.file.as_raw_fd(), ui_dev_destroy() as _);
        }
    }
}

fn encode(map: &LayoutMap, ch: char) -> Result<(u16, bool), PlatformError> {
    let (code, shift) = match ch {
        ' ' => return Ok((KEY_SPACE, false)),
        _ => map
            .encode(ch)
            .filter(|(code, _)| (1..=u32::from(LAST_KEY)).contains(code))
            .ok_or_else(|| {
                PlatformError::Unsupported(
                    "replacement contains a character unavailable in the target layout".into(),
                )
            })?,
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
        text.chars()
            .try_for_each(|ch| encode(&layout.map, ch).map(|_| ()))
    }

    fn replace(
        &mut self,
        count: u32,
        text: &str,
        check_input: &dyn Fn() -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let map = self
            .map
            .as_ref()
            .ok_or_else(|| PlatformError::Unavailable("no active keyboard map".into()))?;
        let events = replacement_events(map, count, text)?;
        send(&mut self.file, &events, Some(check_input))
    }

    fn shortcut(&mut self, keys: &[u16]) -> Result<(), PlatformError> {
        if keys.is_empty() || keys.iter().any(|key| !(1..=LAST_KEY).contains(key)) {
            return Err(PlatformError::Unsupported("unknown layout shortcut".into()));
        }
        let mut events = Vec::new();
        chord(&mut events, keys);
        send(&mut self.file, &events, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interrupted_replacement_never_leaves_shift_down() {
        let mut map = LayoutMap::new();
        map.insert(35, 'р', 'Р');
        let events = replacement_events(&map, 5, "Рррррррррр").unwrap();
        let checks = std::cell::Cell::new(0);
        let mut written = Vec::new();
        let check = || {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                return Err(PlatformError::Unavailable("input changed".into()));
            }
            Ok(())
        };
        let result = send(&mut written, &events, Some(&check));
        assert!(matches!(result, Err(PlatformError::Unavailable(_))));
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
        let result = send(
            &mut written,
            &events[..4],
            Some(&|| panic!("must reject a broken chord before starting a batch")),
        );
        assert!(matches!(result, Err(PlatformError::Malformed(_))));
        assert!(written.is_empty());
    }

    #[test]
    fn long_replacements_pace_complete_keystrokes_and_check_each_batch() {
        let map = crate::keymap::build_for_code("ru+mac").unwrap();
        let events = replacement_events(&map, 12, "приветпривет").unwrap();
        let mut written = Vec::new();
        let checks = std::cell::RefCell::new(Vec::new());
        send(
            &mut written,
            &events,
            Some(&|| {
                checks.borrow_mut().push(std::time::Instant::now());
                Ok(())
            }),
        )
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
            send(
                &mut written,
                &events,
                Some(&|| {
                    checks.set(checks.get() + 1);
                    Ok(())
                }),
            )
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
            send(
                &mut written,
                &events,
                Some(&|| {
                    starts.borrow_mut().push(std::time::Instant::now());
                    Ok(())
                }),
            )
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
        let injector = UinputInjector {
            file: File::open("/dev/null").unwrap(),
            map: None,
        };
        for (count, ms) in [(0, 0), (15, 0), (16, 9), (17, 12), (121, 90), (256, 189)] {
            assert_eq!(injector.erase_delay(count), Duration::from_millis(ms));
        }
    }

    #[test]
    fn a_mixed_write_with_more_deletions_than_letters_keeps_normal_batching() {
        let events = replacement_events(&LayoutMap::new(), 16, "  ").unwrap();
        let batches = std::cell::Cell::new(0);
        send(
            &mut Vec::new(),
            &events,
            Some(&|| {
                batches.set(batches.get() + 1);
                Ok(())
            }),
        )
        .unwrap();
        assert_eq!(batches.get(), 3);
    }

    #[test]
    fn input_before_the_first_batch_prevents_deletion() {
        let events = replacement_events(&LayoutMap::new(), 6, " ").unwrap();
        let mut written = Vec::new();
        let stop = || Err(PlatformError::Unavailable("input changed".into()));
        assert!(send(&mut written, &events, Some(&stop)).is_err());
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
