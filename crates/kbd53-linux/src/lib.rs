//! Linux keyboard input, XKB layout maps, desktop integration and synthetic input.

#![cfg(target_os = "linux")]

pub mod autolaunch;
pub mod evdev;
mod ioc;
pub mod keymap;
pub mod layout;
pub mod uinput;
mod window;
mod xkb;

pub use autolaunch::XdgAutoLaunch;
pub use evdev::EvdevReader;
pub use uinput::UinputInjector;
pub use window::SessionAccess;

/// Name of our virtual uinput device. evdev readers use it for
/// self-filtering.
pub(crate) const VIRTUAL_DEVICE_NAME: &str = "kbd53-virtual-keyboard";
