//! Track the open Layouts page without polling the OS registry when idle.

use std::path::Path;

use kbd53_app::{dictionary, sources};
use kbd53_config::Config;
use kbd53_core::{rules::Dictionaries, Layout, LayoutId};
use kbd53_platform::LayoutController;

use super::Status;
use crate::editor::{layout_entries, Event, LayoutEntry, LayoutSnapshot, Note, Page, Registry};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Trigger {
    Idle,
    Refresh,
    Active,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ServiceState {
    Stopped,
    Healthy,
    Stale,
}

impl ServiceState {
    fn of(status: Option<&Status>) -> Self {
        match status {
            None => Self::Stopped,
            Some(s) if s.layouts_changed => Self::Stale,
            Some(_) => Self::Healthy,
        }
    }
}

type ReadResult = (Registry, Option<Box<dyn LayoutController>>);

pub(super) struct Watch {
    dict_config: Vec<String>,
    layouts: Vec<LayoutEntry>,
    current: Option<LayoutId>,
    note: Option<Note>,
    service: ServiceState,
    last_unknown: Option<String>,
    #[cfg(target_os = "linux")]
    controller: Option<Box<dyn LayoutController>>,
}

impl Watch {
    pub(super) fn open(
        cfg: &Config,
        socket: Option<&Path>,
        status: Option<&Status>,
    ) -> (Self, Registry) {
        let service = ServiceState::of(status);
        let (registry, controller) =
            Registry::snapshot_with_controller(socket, service != ServiceState::Healthy);
        let watch = Self::from_snapshot(&cfg.rules.dictionaries, &registry, service, controller);
        (watch, registry)
    }

    fn from_snapshot(
        dict_config: &[String],
        registry: &Registry,
        service: ServiceState,
        controller: Option<Box<dyn LayoutController>>,
    ) -> Self {
        #[cfg(not(target_os = "linux"))]
        let _ = controller;
        Self {
            dict_config: dict_config.to_vec(),
            layouts: layout_entries(&registry.layouts),
            current: registry.current,
            note: registry.note_key(),
            service,
            last_unknown: None,
            #[cfg(target_os = "linux")]
            controller,
        }
    }

    pub(super) fn service_changed(&self, status: Option<&Status>) -> bool {
        self.service != ServiceState::of(status)
    }

    pub(super) fn poll(
        &mut self,
        trigger: Trigger,
        socket: Option<&Path>,
        status: Option<&Status>,
        event: &mut Option<Event>,
    ) {
        self.poll_with(
            trigger,
            socket,
            status,
            event,
            Registry::snapshot_with_controller,
            |configured, layouts| {
                dictionary::build(configured, layouts, &dictionary::default_dirs())
            },
        );
    }

    fn poll_with(
        &mut self,
        trigger: Trigger,
        socket: Option<&Path>,
        status: Option<&Status>,
        event: &mut Option<Event>,
        read: impl FnOnce(Option<&Path>, bool) -> ReadResult,
        dicts: impl FnOnce(&[String], &[Layout]) -> Dictionaries,
    ) {
        let previous = self.service;
        let service = ServiceState::of(status);
        let keep = service != ServiceState::Healthy;
        // While healthy, the UI followed STATUS instead of self.current; always
        // push the fresh OS layout when leaving Healthy.
        let force_emit = previous == ServiceState::Healthy && keep;
        self.service = service;
        #[cfg(target_os = "linux")]
        if !keep {
            self.controller = None;
        }
        let unknown = status
            .filter(|s| !s.layouts_changed && !s.code.is_empty())
            .map(|s| s.code.as_str())
            .filter(|code| !self.layouts.iter().any(|l| l.display_name == *code));
        let retry = unknown.is_some_and(|code| self.last_unknown.as_deref() != Some(code));
        if unknown.is_none() {
            self.last_unknown = None;
        }
        let needed = trigger == Trigger::Refresh
            || (trigger == Trigger::Active && keep)
            || service != previous
            || retry;
        if !needed {
            // Poll only the active source in-process while stopped or stale on Linux.
            #[cfg(target_os = "linux")]
            if keep {
                if let Some(ctl) = &self.controller {
                    let current = ctl.current().ok();
                    if current != self.current {
                        self.current = current;
                        *event = Some(Event::ActiveLayout(current));
                    }
                }
            }
            return;
        }
        if let Some(code) = unknown {
            self.last_unknown = Some(code.to_owned());
        }
        let (registry, controller) = read(socket, keep);
        #[cfg(target_os = "linux")]
        {
            self.controller = controller;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = controller;
        let layouts = layout_entries(&registry.layouts);
        let note = registry.note_key();
        let list_changed = layouts != self.layouts;
        let update = if list_changed || note != self.note {
            let dictionaries = list_changed.then(|| dicts(&self.dict_config, &registry.layouts));
            let mut cfg = Config::default();
            cfg.rules.dictionaries.clone_from(&self.dict_config);
            let sources = sources::describe(&registry.layouts, registry.current, &cfg);
            self.layouts = layouts;
            self.current = registry.current;
            self.note = note;
            if unknown.is_some_and(|code| self.layouts.iter().any(|l| l.display_name == code)) {
                self.last_unknown = None;
            }
            Some(Event::Layouts(Box::new(LayoutSnapshot {
                registry,
                sources,
                dictionaries,
            })))
        } else if registry.current != self.current || force_emit {
            self.current = registry.current;
            Some(Event::ActiveLayout(registry.current))
        } else {
            None
        };
        apply(update, event);
    }
}

fn apply(update: Option<Event>, slot: &mut Option<Event>) {
    match (update, slot) {
        (Some(Event::Layouts(snapshot)), Some(Event::Open(editor)))
            if editor.page == Page::Layouts =>
        {
            editor.apply_layouts(*snapshot);
        }
        (Some(Event::ActiveLayout(current)), Some(Event::Open(editor)))
            if editor.page == Page::Layouts =>
        {
            editor.set_active(current);
        }
        (Some(event), slot) => *slot = Some(event),
        (None, _) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn layout(id: u32, code: &str) -> Layout {
        Layout {
            id: LayoutId(id),
            code: code.into(),
            language: code.into(),
            display_name: code.into(),
            map: kbd53_core::LayoutMap::new(),
        }
    }

    fn registry(layouts: &[&Layout], current: LayoutId) -> Registry {
        Registry::for_test(
            layouts.iter().map(|l| (*l).clone()).collect(),
            Some(current),
        )
    }

    fn status(code: &str, flags: &str) -> Status {
        Status::parse(&format!(
            "OK paused=false layout=Some(\"{code}\") app=None events=1 auto=true corrections=0 hotkey=F12 {flags}"
        ))
        .unwrap()
    }

    struct Fixture {
        watch: Watch,
        event: Option<Event>,
        calls: Cell<usize>,
        dicts: Cell<usize>,
        last_keep: Cell<Option<bool>>,
    }

    impl Fixture {
        fn new(service: ServiceState, layouts: &[&Layout], current: LayoutId) -> Self {
            Self {
                watch: Watch::from_snapshot(&[], &registry(layouts, current), service, None),
                event: None,
                calls: Cell::new(0),
                dicts: Cell::new(0),
                last_keep: Cell::new(None),
            }
        }

        fn poll(
            &mut self,
            trigger: Trigger,
            status: Option<&Status>,
            next: Registry,
        ) -> Option<Event> {
            self.poll_ctl(trigger, status, next, None)
        }

        fn poll_ctl(
            &mut self,
            trigger: Trigger,
            status: Option<&Status>,
            next: Registry,
            ctl: Option<Box<dyn LayoutController>>,
        ) -> Option<Event> {
            let (calls, dicts, last_keep) = (&self.calls, &self.dicts, &self.last_keep);
            self.watch.poll_with(
                trigger,
                None,
                status,
                &mut self.event,
                |_, keep| {
                    calls.set(calls.get() + 1);
                    last_keep.set(Some(keep));
                    (next, keep.then_some(ctl).flatten())
                },
                |_, _| {
                    dicts.set(dicts.get() + 1);
                    Default::default()
                },
            );
            self.event.take()
        }
    }

    #[cfg(target_os = "linux")]
    struct FakeLayout(std::sync::Arc<std::sync::atomic::AtomicU32>);

    #[cfg(target_os = "linux")]
    impl LayoutController for FakeLayout {
        fn list(&self) -> Result<Vec<Layout>, kbd53_platform::PlatformError> {
            Ok(Vec::new())
        }
        fn current(&self) -> Result<LayoutId, kbd53_platform::PlatformError> {
            Ok(LayoutId(self.0.load(std::sync::atomic::Ordering::Relaxed)))
        }
        fn switch_to(
            &mut self,
            _: LayoutId,
            _: u64,
            _: &mut dyn kbd53_platform::InputInjector,
        ) -> Result<(), kbd53_platform::PlatformError> {
            Ok(())
        }
    }

    #[test]
    fn watches_layouts_without_idle_reads_or_stale_state() {
        let (us, ru, de) = (layout(0, "us"), layout(1, "ru"), layout(2, "de"));
        let ok = status("us", "");
        let unknown = status("de", "");
        let stale = status("us", "hint=layouts-changed");
        let mut f = Fixture::new(ServiceState::Healthy, &[&us, &ru], us.id);

        // Healthy: idle ticks and active notifications skip registry reads.
        assert!(f
            .poll(Trigger::Idle, Some(&ok), registry(&[&us, &ru], us.id))
            .is_none());
        assert!(f
            .poll(Trigger::Active, Some(&ok), registry(&[&us, &ru], us.id))
            .is_none());
        assert_eq!((f.calls.get(), f.last_keep.get()), (0, None));

        // Unknown ID in STATUS retries once per distinct code without keeping a controller.
        for _ in 0..2 {
            assert!(f
                .poll(Trigger::Idle, Some(&unknown), registry(&[&us, &ru], us.id))
                .is_none());
        }
        assert_eq!((f.calls.get(), f.last_keep.get()), (1, Some(false)));

        // Leaving Healthy (UI showed ru via STATUS) must push fresh us even if watch.current == us.
        assert!(matches!(
            f.poll(Trigger::Idle, None, registry(&[&us, &ru], us.id)),
            Some(Event::ActiveLayout(Some(id))) if id == us.id
        ));
        assert_eq!(
            (f.calls.get(), f.dicts.get(), f.last_keep.get()),
            (2, 0, Some(true))
        );

        // Stale retains the controller and reloads list + dicts.
        #[cfg(target_os = "linux")]
        let active = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(de.id.0));
        #[cfg(target_os = "linux")]
        let ctl: Option<Box<dyn LayoutController>> = Some(Box::new(FakeLayout(active.clone())));
        #[cfg(not(target_os = "linux"))]
        let ctl = None;
        assert!(matches!(
            f.poll_ctl(Trigger::Idle, Some(&stale), registry(&[&us, &ru, &de], de.id), ctl),
            Some(Event::Layouts(s)) if s.registry.layouts.len() == 3 && s.dictionaries.is_some()
        ));
        assert_eq!(
            (f.calls.get(), f.dicts.get(), f.last_keep.get()),
            (3, 1, Some(true))
        );

        // On Linux, idle poll while Stale reads only controller.current().
        #[cfg(target_os = "linux")]
        {
            assert!(f.watch.controller.is_some());
            active.store(ru.id.0, std::sync::atomic::Ordering::Relaxed);
            assert!(matches!(
                f.poll(Trigger::Idle, Some(&stale), registry(&[&us, &ru, &de], ru.id)),
                Some(Event::ActiveLayout(Some(id))) if id == ru.id
            ));
            assert_eq!(f.calls.get(), 3);
        }

        // Same-list Active notification emits lightweight ActiveLayout on both OSes.
        assert!(matches!(
            f.poll(Trigger::Active, Some(&stale), registry(&[&us, &ru, &de], us.id)),
            Some(Event::ActiveLayout(Some(id))) if id == us.id
        ));
        assert_eq!((f.calls.get(), f.dicts.get()), (4, 1));

        // Returning to Healthy drops the Linux controller.
        assert!(f
            .poll(Trigger::Idle, Some(&ok), registry(&[&us, &ru, &de], us.id))
            .is_none());
        #[cfg(target_os = "linux")]
        assert!(f.watch.controller.is_none());
        assert_eq!(f.last_keep.get(), Some(false));

        // Unchanged refresh stays quiet; OS errors are delivered verbatim.
        f.watch.service = ServiceState::Stale;
        assert!(f
            .poll(
                Trigger::Refresh,
                Some(&stale),
                registry(&[&us, &ru, &de], us.id)
            )
            .is_none());
        let failed = Registry::unavailable("test", "TIS denied".into());
        assert!(matches!(
            f.poll(Trigger::Refresh, None, failed),
            Some(Event::Layouts(s)) if s.registry.layouts.is_empty() && s.registry.note().as_deref() == Some("TIS denied")
        ));
    }

    #[test]
    fn selection_notifications_work_without_a_running_service() {
        let (us, ru) = (layout(0, "us"), layout(1, "ru"));
        let mut f = Fixture::new(ServiceState::Stopped, &[&us, &ru], us.id);
        let snapshot = || registry(&[&us, &ru], ru.id);
        assert!(matches!(
            f.poll(Trigger::Active, None, snapshot()),
            Some(Event::ActiveLayout(Some(id))) if id == ru.id
        ));
        assert!(f.poll(Trigger::Active, None, snapshot()).is_none());
        assert!(f.poll(Trigger::Idle, None, snapshot()).is_none());
        assert_eq!((f.calls.get(), f.dicts.get()), (2, 0));
    }

    #[test]
    fn missing_sources_do_not_trigger_repeated_registry_reads() {
        let (us, ru, de) = (layout(0, "us"), layout(1, "ru"), layout(2, "de"));
        let mut f = Fixture::new(ServiceState::Healthy, &[&us, &ru], us.id);
        let unavailable = status("", "");
        assert!(f
            .poll(
                Trigger::Idle,
                Some(&unavailable),
                registry(&[&us, &ru], us.id)
            )
            .is_none());
        assert_eq!(f.calls.get(), 0);

        // A newly enabled keyboard might still be missing from the first
        // OS snapshot. Retry on refresh, not on every status update.
        let pending = status("fr", "");
        let snapshot = || registry(&[&us, &ru, &de], de.id);
        assert!(matches!(
            f.poll(Trigger::Idle, Some(&pending), snapshot()),
            Some(Event::Layouts(_))
        ));
        assert!(f.poll(Trigger::Idle, Some(&pending), snapshot()).is_none());
        assert_eq!(f.calls.get(), 1);
        assert!(f
            .poll(Trigger::Refresh, Some(&pending), snapshot())
            .is_none());
        assert_eq!(f.calls.get(), 2);
    }

    #[test]
    fn service_change_at_open_merges_into_pending_editor() {
        let (us, ru, de) = (layout(0, "us"), layout(1, "ru"), layout(2, "de"));
        let mut opened = crate::editor::tests::test_editor(Config::default());
        opened.page = Page::Layouts;
        opened.set_active(Some(us.id));
        let mut f = Fixture::new(ServiceState::Stopped, &[&us, &ru], us.id);
        f.event = Some(Event::Open(Box::new(opened)));
        assert!(matches!(
            f.poll(
                Trigger::Idle,
                Some(&status("us", "hint=layouts-changed")),
                registry(&[&us, &ru, &de], de.id),
            ),
            Some(Event::Open(editor)) if editor.registry.layouts.len() == 3 && editor.registry.current == Some(de.id)
        ));
    }
}
