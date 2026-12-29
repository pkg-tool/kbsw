//! In-memory implementations of the platform traits — used for tests of
//! the orchestrator layer.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kbd53_core::{Layout, LayoutId, RawKeyEvent};

use crate::error::PlatformError;
use crate::input::{InputInjector, InputSource};
use crate::layout::LayoutController;
use crate::window::{ActiveAppObserver, AppId, Focus};

/// A pre-populated queue of key presses. Typing starts when the service
/// begins polling, after dictionary loading and IPC setup.
#[derive(Default)]
pub struct MockInputSource {
    queue: VecDeque<u32>,
}

impl MockInputSource {
    #[must_use]
    pub fn new(keys: &[u32]) -> Self {
        Self {
            queue: keys.iter().copied().collect(),
        }
    }
}

impl InputSource for MockInputSource {
    fn reports_releases(&self) -> bool {
        false
    }
    fn poll(&mut self, timeout: Duration) -> Result<Option<RawKeyEvent>, PlatformError> {
        match self.queue.pop_front() {
            Some(code) => Ok(Some(RawKeyEvent::press(code, Instant::now()))),
            None => {
                std::thread::sleep(timeout);
                Ok(None)
            }
        }
    }
}

/// Injector that records every call into a shared log — tests verify
/// the orchestrator emitted the right commands in the right order.
#[derive(Debug, Default, Clone)]
pub struct MockInjector {
    pub log: Arc<Mutex<Vec<InjectorCall>>>,
    /// Layout contexts received by the injector.  Unlike input sources,
    /// injectors still need this to encode replacement text into keycodes.
    pub layout_contexts: Arc<Mutex<Vec<LayoutId>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InjectorCall {
    Backspace(u32),
    Text(String),
}

impl MockInjector {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn calls(&self) -> Vec<InjectorCall> {
        self.log.lock().expect("mock log poisoned").clone()
    }
}

impl InputInjector for MockInjector {
    fn replace(
        &mut self,
        count: u32,
        text: &str,
        check_input: &dyn Fn() -> Result<(), PlatformError>,
        _check_field: &mut dyn FnMut() -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        check_input()?;
        let mut log = self.log.lock().expect("mock log poisoned");
        if count > 0 {
            log.push(InjectorCall::Backspace(count));
        }
        log.push(InjectorCall::Text(text.to_string()));
        Ok(())
    }

    fn set_layout_context(&mut self, _layouts: &[Layout], current: LayoutId) {
        self.layout_contexts
            .lock()
            .expect("mock context log poisoned")
            .push(current);
    }
}

/// Layout controller with a pre-set list and current layout.
#[derive(Debug, Clone)]
pub struct MockLayoutController {
    layouts: Vec<Layout>,
    pub current: Arc<Mutex<LayoutId>>,
    pub switch_log: Arc<Mutex<Vec<LayoutId>>>,
}

impl MockLayoutController {
    #[must_use]
    pub fn new(layouts: Vec<Layout>, current: LayoutId) -> Self {
        Self {
            layouts,
            current: Arc::new(Mutex::new(current)),
            switch_log: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl LayoutController for MockLayoutController {
    fn list(&self) -> Result<Vec<Layout>, PlatformError> {
        Ok(self.layouts.clone())
    }

    fn current(&self) -> Result<LayoutId, PlatformError> {
        Ok(*self.current.lock().expect("poisoned"))
    }

    fn switch_to(
        &mut self,
        id: LayoutId,
        _: u64,
        _: &mut dyn InputInjector,
    ) -> Result<(), PlatformError> {
        *self.current.lock().expect("poisoned") = id;
        self.switch_log.lock().expect("poisoned").push(id);
        Ok(())
    }
}

/// A fixed focus for tests.
pub struct MockActiveAppObserver {
    pub next: Option<AppId>,
}

impl ActiveAppObserver for MockActiveAppObserver {
    fn focus(&mut self) -> Result<Focus, PlatformError> {
        Ok(Focus {
            app: self.next.clone(),
            ..Focus::default()
        })
    }
}
