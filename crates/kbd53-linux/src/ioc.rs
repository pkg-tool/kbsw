//! Minimal ioctl numbers and FFI structs for evdev and uinput.
//!
//! These are direct ports of selected items from `<linux/ioctl.h>`,
//! `<linux/input.h>`, and `<linux/uinput.h>`. We hand-roll them so we
//! do not have to pull bindgen.
//!
//! All constants are taken from upstream Linux headers; references are
//! given near the relevant items.

#![allow(non_camel_case_types)]
#![allow(clippy::cast_possible_truncation)]

use std::mem::size_of;

// === ioctl encoding ============================================================
// `_IOC*` macros — ported as inline functions. Direction bits, size,
// etc., follow include/uapi/asm-generic/ioctl.h.

pub const IOC_NRBITS: u32 = 8;
pub const IOC_TYPEBITS: u32 = 8;
pub const IOC_SIZEBITS: u32 = 14;

pub const IOC_NRSHIFT: u32 = 0;
pub const IOC_TYPESHIFT: u32 = IOC_NRSHIFT + IOC_NRBITS;
pub const IOC_SIZESHIFT: u32 = IOC_TYPESHIFT + IOC_TYPEBITS;
pub const IOC_DIRSHIFT: u32 = IOC_SIZESHIFT + IOC_SIZEBITS;

pub const IOC_NONE: u32 = 0;
pub const IOC_WRITE: u32 = 1;
pub const IOC_READ: u32 = 2;

#[must_use]
pub const fn ioc(dir: u32, ty: u32, nr: u32, size: u32) -> u32 {
    (dir << IOC_DIRSHIFT) | (ty << IOC_TYPESHIFT) | (nr << IOC_NRSHIFT) | (size << IOC_SIZESHIFT)
}

#[must_use]
pub const fn io(ty: u32, nr: u32) -> u32 {
    ioc(IOC_NONE, ty, nr, 0)
}

#[must_use]
pub const fn iow<T>(ty: u32, nr: u32) -> u32 {
    ioc(IOC_WRITE, ty, nr, size_of::<T>() as u32)
}

// === <linux/input.h> ===========================================================

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;

pub const REL_X: u16 = 0x00;
pub const REL_Y: u16 = 0x01;
pub const REL_MAX: usize = 0x0f;

pub const SYN_REPORT: u16 = 0;
pub(crate) const SYN_DROPPED: u16 = 3;

pub const KEY_RESERVED: u16 = 0;
pub const KEY_LEFTSHIFT: u16 = 42;
pub const KEY_RIGHTSHIFT: u16 = 54;
pub const KEY_LEFTCTRL: u16 = 29;
pub const KEY_RIGHTCTRL: u16 = 97;
pub const KEY_LEFTALT: u16 = 56;
pub const KEY_RIGHTALT: u16 = 100;
pub const KEY_LEFTMETA: u16 = 125;
pub const KEY_RIGHTMETA: u16 = 126;
pub const KEY_CAPSLOCK: u16 = 58;
pub const KEY_BACKSPACE: u16 = 14;
pub const KEY_ENTER: u16 = 28;
pub const KEY_SPACE: u16 = 57;

pub const KEY_Q: u16 = 16;
pub const KEY_W: u16 = 17;
pub const KEY_E: u16 = 18;
pub const KEY_R: u16 = 19;
pub const KEY_T: u16 = 20;
pub const KEY_Y: u16 = 21;
pub const KEY_U: u16 = 22;
pub const KEY_I: u16 = 23;
pub const KEY_O: u16 = 24;
pub const KEY_P: u16 = 25;
pub const KEY_A: u16 = 30;
pub const KEY_S: u16 = 31;
pub const KEY_D: u16 = 32;
pub const KEY_F: u16 = 33;
pub const KEY_G: u16 = 34;
pub const KEY_H: u16 = 35;
pub const KEY_J: u16 = 36;
pub const KEY_K: u16 = 37;
pub const KEY_L: u16 = 38;
pub const KEY_Z: u16 = 44;
pub const KEY_X: u16 = 45;
pub const KEY_C: u16 = 46;
pub const KEY_V: u16 = 47;
pub const KEY_B: u16 = 48;
pub const KEY_N: u16 = 49;
pub const KEY_M: u16 = 50;

// Mouse buttons occupy this range; BTN_JOYSTICK starts the next button group.
// See include/uapi/linux/input-event-codes.h.
pub const BTN_MOUSE: u16 = 0x110;
pub const BTN_JOYSTICK: u16 = 0x120;
pub(crate) const BTN_TOUCH: u16 = 0x14a;

pub const KEY_MAX: usize = 0x2ff;

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct input_event {
    pub time: libc::timeval,
    pub type_: u16,
    pub code: u16,
    pub value: i32,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct input_id {
    pub bustype: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
}

// EVIOCGNAME(len) — read the device name.
#[must_use]
pub fn eviocgname(len: usize) -> u32 {
    ioc(IOC_READ, b'E' as u32, 0x06, len as u32)
}

// EVIOCGBIT(ev, len) — bitmap of supported event types.
#[must_use]
pub fn eviocgbit(ev: u32, len: usize) -> u32 {
    ioc(IOC_READ, b'E' as u32, 0x20 + ev, len as u32)
}

// EVIOCGKEY(len) — snapshot of keys held on this device.
pub(crate) fn eviocgkey(len: usize) -> u32 {
    ioc(IOC_READ, b'E' as u32, 0x18, len as u32)
}

// EVIOCSMASK changes only the event queue on the calling file descriptor.
#[repr(C)]
pub(crate) struct input_mask {
    pub type_: u32,
    pub codes_size: u32,
    pub codes_ptr: u64,
}

pub(crate) fn eviocsmask() -> u32 {
    iow::<input_mask>(b'E' as u32, 0x93)
}

// === <linux/uinput.h> ==========================================================

pub const UINPUT_IOCTL_BASE: u32 = b'U' as u32;
pub const UINPUT_MAX_NAME_SIZE: usize = 80;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct uinput_setup {
    pub id: input_id,
    pub name: [libc::c_char; UINPUT_MAX_NAME_SIZE],
    pub ff_effects_max: u32,
}

pub fn ui_dev_setup() -> u32 {
    iow::<uinput_setup>(UINPUT_IOCTL_BASE, 3)
}
pub fn ui_dev_create() -> u32 {
    io(UINPUT_IOCTL_BASE, 1)
}
pub fn ui_dev_destroy() -> u32 {
    io(UINPUT_IOCTL_BASE, 2)
}
pub fn ui_set_evbit() -> u32 {
    iow::<libc::c_int>(UINPUT_IOCTL_BASE, 100)
}
pub fn ui_set_keybit() -> u32 {
    iow::<libc::c_int>(UINPUT_IOCTL_BASE, 101)
}
