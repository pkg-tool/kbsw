//! A TIS source and its physical key map stay paired throughout a session.
//! Unusable levels remain absent, including keys that begin a composition.

use std::ffi::CStr;

use kbd53_core::{Layout, LayoutId, LayoutMap, ModState};
use kbd53_i18n::tr;
use kbd53_platform::window::{Focus, Selection, MAX_SELECTION_CHARS};
use kbd53_platform::PlatformError;

use crate::keys::{is_typing_code, physical_code};

pub(crate) const SELECT_ALL_MODIFIER: ModState = ModState::META;

#[cfg(target_os = "macos")]
pub use native::{connect, preferred_languages, source_info};

#[cfg(all(target_os = "macos", feature = "native-check"))]
mod reference;
#[cfg(all(target_os = "macos", feature = "native-check"))]
pub use reference::check_native_layouts;

#[cfg(any(test, target_os = "macos"))]
fn decode_languages(buffer: &[u8], length: usize) -> String {
    buffer
        .get(..length)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .unwrap_or_default()
        .to_owned()
}

/// Diagnostics can show the current keyboard even before a second one is enabled.
pub struct SourceInfo {
    pub layouts: Vec<Layout>,
    pub current: Option<LayoutId>,
    pub setup_hint: Option<&'static str>,
}

fn setup_hint(layouts: &[Layout]) -> Option<&'static str> {
    (layouts.len() < 2).then(|| {
        tr(
            "Добавьте хотя бы две раскладки в настройках клавиатуры macOS, например ABC и Русская. Затем в kbd53 нажмите «Запустить».",
            "Add at least two input sources in macOS Keyboard settings, such as ABC and Russian. Then click Start in kbd53.",
        )
    })
}

// TIS may include an unsupported layout between two usable keyboards.
fn source_at(layouts: &[Layout], index: isize) -> Option<&Layout> {
    layouts.iter().find(|l| l.id.0 as isize == index)
}

impl SourceInfo {
    fn new(layouts: Vec<Layout>, index: isize) -> Self {
        Self {
            current: source_at(&layouts, index).map(|layout| layout.id),
            setup_hint: setup_hint(&layouts),
            layouts,
        }
    }
}

// AX indexes NSString in UTF-16 units. One Unicode scalar can occupy two.
const MAX_SELECTION_UNITS: usize = 2 * MAX_SELECTION_CHARS;

fn selection_error() -> PlatformError {
    PlatformError::Unavailable(
        tr(
            "Не удалось подтвердить выделение в текущем поле",
            "Could not verify selection in the current field",
        )
        .into(),
    )
}

// Keep the focus check ahead of the AX call. A protected field must never
// be queried, even if the caller only wants to know whether a range exists.
fn read_selection(
    focus: &Focus,
    read: impl FnOnce(u64, &mut [u16], &mut u64) -> isize,
) -> Result<Option<Selection>, PlatformError> {
    if focus.restricted || focus.token == 0 {
        return Err(selection_error());
    }
    let mut buffer = [0; MAX_SELECTION_UNITS];
    let mut location = 0;
    let length = read(focus.token, &mut buffer, &mut location);
    decode_selection(&buffer, length, location)
}

fn decode_selection(
    buffer: &[u16; MAX_SELECTION_UNITS],
    length: isize,
    location: u64,
) -> Result<Option<Selection>, PlatformError> {
    if length == 0 {
        return Ok(None);
    }
    let length = usize::try_from(length).map_err(|_| selection_error())?;
    let units = buffer.get(..length).ok_or_else(selection_error)?;
    let text = String::from_utf16(units).map_err(|_| selection_error())?;
    if text.chars().count() > MAX_SELECTION_CHARS || text.chars().any(char::is_control) {
        return Err(selection_error());
    }
    // Distinguish repeated text at different positions without truncating
    // long document offsets. The observer separately checks field identity.
    let token = location
        .checked_mul(MAX_SELECTION_UNITS as u64 + 1)
        .and_then(|base| base.checked_add(length as u64))
        .ok_or_else(selection_error)?;
    Ok(Some(Selection { text, token }))
}

// Matches SourceMap in desktop.m. Each key has a plain and shifted level.
#[repr(C)]
struct SourceMap {
    identifier: [u8; 256],
    language: [u8; 64],
    levels: [[u32; 2]; 128],
}

fn string(bytes: &[u8]) -> Option<&str> {
    let value = CStr::from_bytes_until_nul(bytes).ok()?.to_str().ok()?;
    (!value.is_empty() && !value.chars().any(char::is_control)).then_some(value)
}

impl SourceMap {
    fn new() -> Self {
        Self {
            identifier: [0; 256],
            language: [0; 64],
            levels: [[0; 2]; 128],
        }
    }

    fn layout(&self, id: LayoutId) -> Option<Layout> {
        let name = string(&self.identifier)?;
        let language = string(&self.language)?
            .split(['-', '_'])
            .next()?
            .to_ascii_lowercase();
        if !(2..=3).contains(&language.len()) || !language.bytes().all(|b| b.is_ascii_lowercase()) {
            return None;
        }
        let code = match name.rsplit('.').next()? {
            "ABC" | "US" | "USInternational-PC" => "us",
            "British" | "British-PC" => "gb",
            _ => &language,
        };
        let mut map = LayoutMap::new();
        for (mac_key, levels) in self.levels.iter().enumerate() {
            // UCKeyTranslate also maps navigation, keypad and function keys.
            let Some(key) = physical_code(mac_key as u16).filter(|&k| is_typing_code(k)) else {
                continue;
            };
            let [plain, shifted] = levels.map(|v| char::from_u32(v).filter(|ch| !ch.is_control()));
            map.insert_levels(key, plain, shifted);
        }
        if map.decode(57, false) != Some(' ')
            || !map
                .codes()
                .any(|key| map.decode(key, false).is_some_and(char::is_alphabetic))
        {
            return None;
        }
        Some(Layout {
            id,
            code: code.into(),
            language,
            display_name: name.into(),
            map,
        })
    }
}

// Exercise the same TIS identifier, language and Quartz key conversion as
// the native adapter when the service test runs without a macOS desktop.
#[cfg(test)]
pub(super) fn test_layout(
    index: u32,
    identifier: &str,
    language: &str,
    levels: impl IntoIterator<Item = (u16, char)>,
) -> Layout {
    let mut source = SourceMap::new();
    source.identifier[..identifier.len()].copy_from_slice(identifier.as_bytes());
    source.language[..language.len()].copy_from_slice(language.as_bytes());
    source.levels[0x31] = [32, 32];
    for (mac, ch) in levels {
        source.levels[usize::from(mac)] = [ch as u32, ch.to_uppercase().next().unwrap() as u32];
    }
    source.layout(LayoutId(index)).unwrap()
}

#[cfg(target_os = "macos")]
mod native {
    use std::ffi::c_void;
    use std::ptr::NonNull;
    use std::sync::atomic::AtomicU32;
    use std::sync::Arc;

    use kbd53_platform::window::{Focus, Selection, Shortcuts};
    use kbd53_platform::{
        ActiveAppObserver, AppId, InputInjector, LayoutController, PlatformError,
    };

    use super::{
        decode_languages, read_selection, setup_hint, source_at, string, tr, Layout, LayoutId,
        SourceInfo, SourceMap,
    };
    use crate::keys::SystemShortcuts;

    unsafe extern "C" {
        fn kbd53_preferred_languages(buffer: *mut u8, capacity: usize) -> usize;
        fn kbd53_system_shortcuts(keys: *mut SystemShortcuts) -> bool;
        fn kbd53_desktop_open(count: *mut usize) -> *mut c_void;
        fn kbd53_desktop_close(handle: *mut c_void);
        fn kbd53_desktop_watch(
            handle: *mut c_void,
            context: *const c_void,
            notify: unsafe extern "C" fn(*const c_void),
        ) -> *mut c_void;
        fn kbd53_desktop_unwatch(subscription: *mut c_void);
        fn kbd53_desktop_map(handle: *mut c_void, index: usize, map: *mut SourceMap) -> bool;
        fn kbd53_desktop_check_layouts(handle: *mut c_void) -> bool;
        fn kbd53_desktop_current(handle: *mut c_void) -> isize;
        fn kbd53_desktop_select(handle: *mut c_void, index: usize, expected: u64) -> bool;
        fn kbd53_desktop_focus(
            handle: *mut c_void,
            bundle: *mut u8,
            size: usize,
            source: *mut isize,
        ) -> u64;
        fn kbd53_desktop_selection(
            handle: *mut c_void,
            expected: u64,
            buffer: *mut u16,
            capacity: usize,
            location: *mut u64,
        ) -> isize;
    }

    struct Desktop {
        handle: NonNull<c_void>,
        layouts: Vec<Layout>,
    }

    impl Desktop {
        fn open() -> Result<Self, PlatformError> {
            let mut count = 0;
            // SAFETY: count is a writable size_t. The returned handle is retained
            // exactly once and immediately wrapped for automatic release.
            let handle =
                NonNull::new(unsafe { kbd53_desktop_open(&mut count) }).ok_or_else(|| {
                    PlatformError::Unavailable(
                        tr(
                            "Нет доступа к раскладкам macOS",
                            "Cannot access macOS input sources",
                        )
                        .into(),
                    )
                })?;
            let mut desktop = Self {
                handle,
                layouts: Vec::new(),
            };
            for index in 0..count {
                let mut source = SourceMap::new();
                // SAFETY: SourceMap has the C representation used by the bridge.
                // Keep the original index even when skipping an unsupported map.
                if unsafe { kbd53_desktop_map(handle.as_ptr(), index, &mut source) } {
                    desktop
                        .layouts
                        .extend(source.layout(LayoutId(index as u32)));
                }
            }
            Ok(desktop)
        }

        fn current_index(&self) -> isize {
            // SAFETY: The retained desktop outlives this call.
            unsafe { kbd53_desktop_current(self.handle.as_ptr()) }
        }
    }

    // SAFETY: The pointer owns a retained object through the final Arc. Every
    // access, including release, is serialized on the AppKit main queue.
    unsafe impl Send for Desktop {}
    // SAFETY: No native storage is borrowed across calls or read from Rust.
    unsafe impl Sync for Desktop {}

    impl Drop for Desktop {
        fn drop(&mut self) {
            // SAFETY: Release the one retain from kbd53_desktop_open.
            unsafe { kbd53_desktop_close(self.handle.as_ptr()) };
        }
    }

    struct Sources(Arc<Desktop>);

    impl LayoutController for Sources {
        fn list(&self) -> Result<Vec<Layout>, PlatformError> {
            Ok(self.0.layouts.clone())
        }

        fn current(&self) -> Result<LayoutId, PlatformError> {
            source_at(&self.0.layouts, self.0.current_index())
                .map(|l| l.id)
                .ok_or_else(|| {
                    PlatformError::Unavailable(
                        tr(
                            "Выберите обычную раскладку клавиатуры. После изменения списка источников перезапустите kbd53.",
                            "Select a standard keyboard layout. Restart kbd53 after changing input sources.",
                        )
                        .into(),
                    )
                })
        }

        fn check_layouts(&self) -> Result<(), PlatformError> {
            // SAFETY: The retained desktop owns the snapshot being checked.
            if unsafe { kbd53_desktop_check_layouts(self.0.handle.as_ptr()) } {
                Ok(())
            } else {
                Err(PlatformError::LayoutsChanged(
                    tr(
                        "Изменились раскладки или тип клавиатуры macOS. Перезапустите службу kbd53.",
                        "macOS input sources or keyboard type changed. Restart the kbd53 service.",
                    )
                    .into(),
                ))
            }
        }

        fn switch_to(
            &mut self,
            id: LayoutId,
            window: u64,
            _: &mut dyn InputInjector,
        ) -> Result<(), PlatformError> {
            if source_at(&self.0.layouts, id.0 as isize).is_none() {
                return Err(PlatformError::Unsupported(
                    tr("Неизвестная раскладка macOS", "Unknown macOS input source").into(),
                ));
            }
            // SAFETY: The handle is live and the selected index belongs to
            // this snapshot. Native code rechecks focus before TIS selection.
            if unsafe { kbd53_desktop_select(self.0.handle.as_ptr(), id.0 as usize, window) } {
                Ok(())
            } else {
                self.check_layouts()?;
                Err(PlatformError::Unavailable(
                    tr(
                        "Сменился фокус или macOS не приняла выбор раскладки",
                        "Focus changed or macOS rejected the layout switch",
                    )
                    .into(),
                ))
            }
        }
    }

    struct Wake(Box<dyn Fn() + Send + Sync>);

    unsafe extern "C" fn activated(context: *const c_void) {
        // SAFETY: FocusWatch keeps the allocation alive until unwatch has
        // excluded queued callbacks and completed any in-flight call.
        let wake = unsafe { &*context.cast::<Wake>() };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (wake.0)()));
    }

    struct FocusWatch {
        handle: NonNull<c_void>,
        _wake: Arc<Wake>,
    }

    // SAFETY: The native cancellation gate can be closed from any thread.
    unsafe impl Send for FocusWatch {}

    impl Drop for FocusWatch {
        fn drop(&mut self) {
            // SAFETY: This registration owns the sole retained subscription.
            // After the call returns the native side cannot reach _wake.
            unsafe { kbd53_desktop_unwatch(self.handle.as_ptr()) };
        }
    }

    struct Observer {
        watch: Option<FocusWatch>,
        desktop: Arc<Desktop>,
        shortcut: Arc<AtomicU32>,
        requested: Shortcuts,
        foreground: Option<AppId>,
    }

    pub(super) fn system_shortcuts() -> Option<SystemShortcuts> {
        let mut system = SystemShortcuts::default();
        // SAFETY: the synchronous main-queue query borrows the output only for the call.
        unsafe { kbd53_system_shortcuts(&mut system) }.then_some(system)
    }

    impl Observer {
        fn publish_shortcuts(&self) {
            let active = SystemShortcuts::resolve(self.requested, system_shortcuts);
            crate::keys::store_shortcuts(&self.shortcut, active);
        }
    }

    impl ActiveAppObserver for Observer {
        fn select_all_modifier(&self) -> kbd53_core::ModState {
            super::SELECT_ALL_MODIFIER
        }

        fn watch_focus(&mut self, notify: Box<dyn Fn() + Send + Sync>) -> bool {
            self.watch = None;
            let wake = Arc::new(Wake(notify));
            // SAFETY: The desktop is live and the callback address remains
            // stable while this observer owns the returned subscription.
            let handle = unsafe {
                kbd53_desktop_watch(
                    self.desktop.handle.as_ptr(),
                    Arc::as_ptr(&wake).cast(),
                    activated,
                )
            };
            self.watch = NonNull::new(handle).map(|handle| FocusWatch {
                handle,
                _wake: wake,
            });
            self.watch.is_some()
        }

        fn focus(&mut self) -> Result<Focus, PlatformError> {
            self.context().map(|(focus, _)| focus)
        }

        fn context(&mut self) -> Result<(Focus, Option<String>), PlatformError> {
            let mut bundle = [0; 256];
            let mut index = -1;
            // SAFETY: Both outputs are writable for this synchronous call.
            // Fetching the source and focus together keeps per-window layout
            // changes within one main-queue operation.
            let token = unsafe {
                kbd53_desktop_focus(
                    self.desktop.handle.as_ptr(),
                    bundle.as_mut_ptr(),
                    bundle.len(),
                    &mut index,
                )
            };
            let source = source_at(&self.desktop.layouts, index);
            let focus = Focus {
                app: string(&bundle).map(|id| AppId(id.to_owned())),
                token,
                restricted: token == 0 || source.is_none(),
            };
            // Catch changes made in System Settings on returning to an app.
            // Neither typing nor polling the same app enumerates shortcuts.
            if focus.app != self.foreground {
                self.foreground.clone_from(&focus.app);
                if !focus.restricted && self.requested != Shortcuts::default() {
                    self.publish_shortcuts();
                }
            }
            Ok((focus, source.map(|l| l.display_name.clone())))
        }

        fn selection(
            &mut self,
            focus: &Focus,
            _gesture: kbd53_platform::window::SelectionGesture,
        ) -> Result<Option<Selection>, PlatformError> {
            // SAFETY: The handle and writable outputs outlive the synchronous
            // AX call. The capacity and returned length count UTF-16 units.
            read_selection(focus, |token, buffer, location| unsafe {
                kbd53_desktop_selection(
                    self.desktop.handle.as_ptr(),
                    token,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    location,
                )
            })
        }

        fn has_panel(&self) -> bool {
            true
        }

        fn controls_changed(&mut self, keys: Shortcuts) {
            if self.requested != keys {
                self.requested = keys;
                self.publish_shortcuts();
            }
        }

        fn active_shortcuts(&self, _: Shortcuts) -> Shortcuts {
            crate::keys::load_shortcuts(&self.shortcut)
        }
    }

    type Controllers = (Box<dyn LayoutController>, Box<dyn ActiveAppObserver>);

    /// Return macOS preferred languages as a bounded colon-separated list.
    /// Safe on any thread without Accessibility or WindowServer access.
    pub fn preferred_languages() -> String {
        let mut buffer = [0u8; 512];
        // SAFETY: buffer is writable for buffer.len() bytes and the bridge
        // writes a bounded UTF-8/ASCII list returning its length without NUL.
        let length = unsafe { kbd53_preferred_languages(buffer.as_mut_ptr(), buffer.len()) };
        decode_languages(&buffer, length)
    }

    /// Read all usable TIS layouts, even on a Mac with a single input source.
    /// No Accessibility query, event tap, change of source or subscription.
    /// Call on the process main thread or with an active AppKit run loop.
    ///
    /// ```standalone_crate
    /// if objc2_core_graphics::CGSessionCopyCurrentDictionary().is_none() {
    ///     return;
    /// }
    /// let info = kbd53_macos::desktop::source_info().unwrap();
    /// assert!(!info.layouts.is_empty());
    /// assert_eq!(info.setup_hint.is_some(), info.layouts.len() < 2);
    /// if let Some(active) = info.current {
    ///     assert!(info.layouts.iter().any(|layout| layout.id == active));
    /// }
    /// for layout in info.layouts {
    ///     assert_eq!(layout.map.decode(57, false), Some(' '));
    ///     if layout.display_name == "com.apple.keylayout.ABC" {
    ///         assert_eq!(layout.map.decode(21, false), Some('y'));
    ///         assert_eq!(layout.map.decode(21, true), Some('Y'));
    ///     }
    /// }
    /// ```
    pub fn source_info() -> Result<SourceInfo, PlatformError> {
        let mut desktop = Desktop::open()?;
        let current = desktop.current_index();
        Ok(SourceInfo::new(
            std::mem::take(&mut desktop.layouts),
            current,
        ))
    }

    /// Call from a service thread while the main AppKit run loop is running.
    pub fn connect(shortcut: Arc<AtomicU32>) -> Result<Controllers, PlatformError> {
        let desktop = Desktop::open()?;
        if let Some(message) = setup_hint(&desktop.layouts) {
            return Err(PlatformError::Unavailable(message.into()));
        }
        let desktop = Arc::new(desktop);
        Ok((
            Box::new(Sources(desktop.clone())),
            Box::new(Observer {
                watch: None,
                desktop,
                shortcut,
                requested: Shortcuts::default(),
                foreground: None,
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferred_languages_decoder_rejects_out_of_bounds_and_invalid_utf8() {
        let sample = b"ru-RU:en-US";
        assert_eq!(decode_languages(sample, sample.len()), "ru-RU:en-US");
        assert_eq!(decode_languages(sample, 0), "");
        assert_eq!(decode_languages(sample, sample.len() + 1), "");
        assert_eq!(decode_languages(&[0xff, 0xfe], 2), "");
    }

    #[test]
    fn diagnostics_keep_the_only_usable_keyboard_without_guessing_an_ime() {
        let abc = test_layout(2, "com.apple.keylayout.ABC", "en", [(0x10, 'y')]);
        let info = SourceInfo::new(vec![abc.clone()], 2);
        assert_eq!(info.current, Some(LayoutId(2)));
        assert_eq!(info.layouts[0].display_name, "com.apple.keylayout.ABC");
        assert!(info.setup_hint.is_some());
        for index in [-1, 0, 3] {
            assert!(SourceInfo::new(vec![abc.clone()], index).current.is_none());
        }
        let ru = test_layout(4, "com.apple.keylayout.Russian", "ru", [(0x10, 'н')]);
        let pair = SourceInfo::new(vec![abc, ru], 4);
        assert_eq!(pair.current, Some(LayoutId(4)));
        assert!(pair.setup_hint.is_none());
        assert!(SourceInfo::new(vec![], -1).setup_hint.is_some());
    }

    #[test]
    fn query_only_the_verified_field_and_keep_its_range() {
        let mut focus = Focus::default();
        let forbidden = |_: u64, _: &mut [u16], _: &mut u64| -> isize {
            panic!("must not query Accessibility")
        };
        assert!(read_selection(&focus, forbidden).is_err());
        focus.token = 7;
        focus.restricted = true;
        assert!(read_selection(&focus, forbidden).is_err());
        focus.restricted = false;
        let selection = read_selection(&focus, |token, buffer, location| {
            assert_eq!(token, 7);
            assert_eq!(buffer.len(), MAX_SELECTION_UNITS);
            *location = 4096;
            buffer[0] = 'я' as u16;
            1
        })
        .unwrap()
        .unwrap();
        assert_eq!(selection.text, "я");
        assert_eq!(selection.token, 4096 * (MAX_SELECTION_UNITS as u64 + 1) + 1);
        assert!(read_selection(&focus, |_, _, _| -1).is_err());
    }

    #[test]
    fn selection_identity_covers_the_exact_utf16_range() {
        let mut buffer = [0; MAX_SELECTION_UNITS];
        buffer[..3].copy_from_slice(&[0x0444, 0xd83d, 0xde00]);
        let selected = decode_selection(&buffer, 3, 0).unwrap().unwrap();
        assert_eq!(selected.text, "ф😀");
        assert_ne!(
            selected.token,
            decode_selection(&buffer, 1, 0).unwrap().unwrap().token
        );
        assert_ne!(
            selected.token,
            decode_selection(&buffer, 3, 1).unwrap().unwrap().token
        );
        assert!(decode_selection(&buffer, 0, 0).unwrap().is_none());
        assert!(decode_selection(&buffer, -1, 0).is_err());
        assert!(decode_selection(&buffer, 2, 0).is_err()); // split surrogate
        assert!(decode_selection(&buffer, 4, 0).is_err()); // embedded NUL
        assert!(decode_selection(&buffer, 3, u64::MAX).is_err());
        for control in [b'\n', b'\r', b'\t'] {
            buffer[3] = u16::from(control);
            assert!(decode_selection(&buffer, 4, 0).is_err());
        }
    }

    #[test]
    fn selection_limit_counts_scalars_and_rejects_truncation() {
        let mut buffer = [0; MAX_SELECTION_UNITS];
        for pair in buffer.chunks_exact_mut(2) {
            pair.copy_from_slice(&[0xd83d, 0xde00]);
        }
        let length = buffer.len() as isize;
        let selected = decode_selection(&buffer, length, 0).unwrap().unwrap();
        assert_eq!(selected.text.chars().count(), MAX_SELECTION_CHARS);
        let next = decode_selection(&buffer, 2, 1).unwrap().unwrap();
        assert_eq!(next.token - selected.token, 3);
        assert!(decode_selection(&buffer, length + 1, 0).is_err());
        buffer.fill(0x0444);
        assert!(decode_selection(&buffer, MAX_SELECTION_CHARS as isize + 1, 0).is_err());
    }

    #[test]
    fn ghbdtn_round_trip_preserves_quartz_keys_and_case() {
        let mac = [0x05_u16, 0x04, 0x0b, 0x02, 0x11, 0x2d];
        let layout = test_layout(1, "ru", "ru", mac.into_iter().zip("привет".chars()));
        let strokes = [
            (34, true),
            (35, false),
            (48, false),
            (32, false),
            (20, false),
            (49, false),
        ];
        let text = kbd53_core::layout::retype_word(&strokes, &layout.map).unwrap();
        assert_eq!(text, "Привет");
        for (i, ch) in text.chars().enumerate() {
            assert_eq!(
                crate::keys::typing_key(&layout.map, ch),
                Some((mac[i], i == 0))
            );
        }
    }

    #[test]
    fn native_levels_preserve_system_ids_and_leave_dead_keys_unmapped() {
        let mut source = SourceMap::new();
        let id = "com.apple.keylayout.ABC";
        source.identifier[..id.len()].copy_from_slice(id.as_bytes());
        source.language[..5].copy_from_slice(b"en-US");
        source.levels[0x31] = [32, 32];
        source.levels[0x00] = ['a' as u32, 'A' as u32];
        source.levels[0x0a] = [0, '±' as u32];
        source.levels[0x7b] = [0xf702, 0xf702]; // left arrow
        let layout = source.layout(LayoutId(3)).unwrap();
        assert_eq!(layout.id, LayoutId(3));
        assert_eq!(layout.display_name, id);
        assert_eq!(layout.language, "en");
        assert_eq!(layout.code, "us");
        assert_eq!(layout.map.decode(30, true), Some('A'));
        assert_eq!(layout.map.decode(86, false), None);
        assert_eq!(layout.map.decode(86, true), Some('±'));
        assert_eq!(layout.map.decode(105, false), None);
    }

    #[test]
    fn unusable_maps_are_not_replaced_with_a_fallback_alphabet() {
        let mut source = SourceMap::new();
        source.identifier[..2].copy_from_slice(b"ru");
        source.language[..5].copy_from_slice(b"ru-RU");
        source.levels[0x31] = [32, 32];
        source.levels[0] = [0xd800, 0];
        assert!(source.layout(LayoutId(1)).is_none());
        source.levels[0] = ['ф' as u32, 'Ф' as u32];
        let layout = source.layout(LayoutId(1)).unwrap();
        assert_eq!(layout.language, "ru");
        assert_eq!(layout.map.decode(30, false), Some('ф'));
    }
}
