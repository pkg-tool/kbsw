//! Platform-independent traits that the concrete backends
//! (`kbd53-linux`, `kbd53-macos`) implement.
//!
//! All traits are object-safe (`Box<dyn ...>`) so the orchestrator can
//! wire the pipeline via DI and tests can substitute mocks.

#![forbid(unsafe_code)]

pub mod autolaunch;
pub mod error;
pub mod input;
pub mod layout;
pub mod mock;
pub mod window;

pub use autolaunch::AutoLaunch;
pub use error::PlatformError;
pub use input::{InputInjector, InputSource};
pub use layout::LayoutController;
pub use window::{ActiveAppObserver, AppId};
