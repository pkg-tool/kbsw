//! Active keyboard layout control.

use kbd53_core::{Layout, LayoutId};

use crate::{InputInjector, PlatformError};

pub trait LayoutController: Send {
    fn list(&self) -> Result<Vec<Layout>, PlatformError>;
    fn current(&self) -> Result<LayoutId, PlatformError>;

    /// Request a change. The caller must observe the result before editing.
    fn switch_to(
        &mut self,
        id: LayoutId,
        window: u64,
        keyboard: &mut dyn InputInjector,
    ) -> Result<(), PlatformError>;
}
