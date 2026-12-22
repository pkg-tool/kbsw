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

    fn send(&mut self, events: &[input_event]) -> Result<(), PlatformError> {
        // Keep individual writes below the small event queues of evdev clients.
        // Each event pair is a complete key transition followed by SYN_REPORT.
        for (index, chunk) in events.chunks(24).enumerate() {
            if index != 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            // SAFETY: input_event has the C kernel layout. All fields are initialized
            // and its size (timeval + 2*u16 + i32) has no inter-field or tail padding.
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    chunk.as_ptr().cast::<u8>(),
                    std::mem::size_of_val(chunk),
                )
            };
            self.file
                .write_all(bytes)
                .map_err(|e| PlatformError::io("write(/dev/uinput)", e))?;
        }
        Ok(())
    }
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

    fn replace(&mut self, count: u32, text: &str) -> Result<(), PlatformError> {
        let map = self
            .map
            .as_ref()
            .ok_or_else(|| PlatformError::Unavailable("no active keyboard map".into()))?;
        let events = replacement_events(map, count, text)?;
        self.send(&events)
    }

    fn shortcut(&mut self, keys: &[u16]) -> Result<(), PlatformError> {
        if keys.is_empty() || keys.iter().any(|key| !(1..=LAST_KEY).contains(key)) {
            return Err(PlatformError::Unsupported("unknown layout shortcut".into()));
        }
        let mut events = Vec::new();
        chord(&mut events, keys);
        self.send(&events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
