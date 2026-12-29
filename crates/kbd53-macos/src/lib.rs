//! Native keyboard, input sources and desktop integration for macOS.

#[cfg(any(test, target_os = "macos"))]
mod delivery;
#[cfg(any(test, target_os = "macos"))]
pub mod desktop;
#[cfg(target_os = "macos")]
pub mod input;
#[cfg(any(test, target_os = "macos"))]
mod keys;

#[cfg(any(test, target_os = "macos"))]
pub mod autolaunch;
#[cfg(test)]
mod scenario;
