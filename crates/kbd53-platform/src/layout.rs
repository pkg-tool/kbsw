//! Active keyboard layout control.

use std::time::Duration;

use kbd53_core::{Layout, LayoutId};

use crate::{InputInjector, PlatformError};

/// Automatic restoration needs both a known owner and a way to reject a
/// stale activation on the desktop itself. A direct switch alone is unsafe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LayoutMemory {
    #[default]
    Unavailable,
    SystemManaged,
    Available,
}

pub trait LayoutController: Send {
    fn list(&self) -> Result<Vec<Layout>, PlatformError>;
    fn current(&self) -> Result<LayoutId, PlatformError>;

    /// How long the reported group must remain stable after a switch.
    /// Direct controllers report the committed keymap immediately.
    fn confirmation_window(&self) -> Duration {
        Duration::ZERO
    }

    /// Reject a stale snapshot before using its key maps for an edit.
    /// Backends that already do this in `current` need no additional probe.
    fn check_layouts(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn layout_memory(&self) -> LayoutMemory {
        LayoutMemory::Unavailable
    }

    /// Attempt exactly one focus-bound restoration. This must not synthesize
    /// keystrokes or override a manual source selection. A late request, an
    /// intervening input event or a system preference takes precedence.
    fn restore_layout(
        &mut self,
        _window: u64,
        _expected: &str,
        _target: &str,
    ) -> Result<bool, PlatformError> {
        Ok(false)
    }

    /// Request a change. The caller must observe the result before editing.
    fn switch_to(
        &mut self,
        id: LayoutId,
        window: u64,
        keyboard: &mut dyn InputInjector,
    ) -> Result<(), PlatformError>;
}
