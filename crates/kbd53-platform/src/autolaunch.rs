//! Daemon autostart at user login.

use crate::error::PlatformError;

pub trait AutoLaunch: Send {
    fn is_enabled(&self) -> Result<bool, PlatformError>;
    fn enable(&self) -> Result<(), PlatformError>;
    fn disable(&self) -> Result<(), PlatformError>;
}
