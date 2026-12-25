//! A TIS source and its physical key map stay paired throughout a session.
//! Unusable levels remain absent, including keys that begin a composition.

use std::ffi::CStr;

use kbd53_core::{Layout, LayoutId, LayoutMap};
use kbd53_platform::window::{Focus, Selection, MAX_SELECTION_CHARS};
use kbd53_platform::PlatformError;

use crate::keys::{is_typing_code, physical_code};

#[cfg(target_os = "macos")]
pub use native::connect;

// AX indexes NSString in UTF-16 units. One Unicode scalar can occupy two.
const MAX_SELECTION_UNITS: usize = 2 * MAX_SELECTION_CHARS;

fn selection_error() -> PlatformError {
    PlatformError::Unavailable("Не удалось подтвердить выделение в текущем поле".into())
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

#[cfg(target_os = "macos")]
mod native {
    use std::ffi::c_void;
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    use kbd53_platform::window::{Focus, Selection};
    use kbd53_platform::{
        ActiveAppObserver, AppId, InputInjector, LayoutController, PlatformError,
    };

    use super::{read_selection, string, Layout, LayoutId, SourceMap};

    unsafe extern "C" {
        fn kbd53_desktop_open(count: *mut usize) -> *mut c_void;
        fn kbd53_desktop_close(handle: *mut c_void);
        fn kbd53_desktop_map(handle: *mut c_void, index: usize, map: *mut SourceMap) -> bool;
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
        fn source(&self, index: isize) -> Option<&Layout> {
            self.layouts.iter().find(|l| l.id.0 as isize == index)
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
            // SAFETY: The retained desktop outlives this call.
            let index = unsafe { kbd53_desktop_current(self.0.handle.as_ptr()) };
            self.0.source(index)
                .map(|l| l.id)
                .ok_or_else(|| PlatformError::Unavailable(
                    "Выберите обычную раскладку клавиатуры. После изменения списка источников перезапустите kbd53.".into()
                ))
        }

        fn switch_to(
            &mut self,
            id: LayoutId,
            window: u64,
            _: &mut dyn InputInjector,
        ) -> Result<(), PlatformError> {
            if self.0.source(id.0 as isize).is_none() {
                return Err(PlatformError::Unsupported(
                    "Неизвестная раскладка macOS".into(),
                ));
            }
            // SAFETY: The handle is live and the selected index belongs to
            // this snapshot. Native code rechecks focus before TIS selection.
            if unsafe { kbd53_desktop_select(self.0.handle.as_ptr(), id.0 as usize, window) } {
                Ok(())
            } else {
                Err(PlatformError::Unavailable(
                    "Сменился фокус или macOS не приняла выбор раскладки".into(),
                ))
            }
        }
    }

    struct Observer {
        desktop: Arc<Desktop>,
        shortcut: Arc<AtomicU32>,
    }

    impl ActiveAppObserver for Observer {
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
            let source = self.desktop.source(index);
            let focus = Focus {
                app: string(&bundle).map(|id| AppId(id.to_owned())),
                token,
                restricted: token == 0 || source.is_none(),
            };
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

        fn controls_changed(&mut self, shortcut: Option<u32>) {
            self.shortcut
                .store(shortcut.unwrap_or(0), Ordering::Release);
        }
    }

    type Controllers = (Box<dyn LayoutController>, Box<dyn ActiveAppObserver>);

    /// Call from a service thread while the main AppKit run loop is running.
    pub fn connect(shortcut: Arc<AtomicU32>) -> Result<Controllers, PlatformError> {
        let mut count = 0;
        // SAFETY: count is a writable size_t. The returned handle is retained
        // exactly once and immediately wrapped for automatic release.
        let handle = NonNull::new(unsafe { kbd53_desktop_open(&mut count) })
            .ok_or_else(|| PlatformError::Unavailable("Нет доступа к раскладкам macOS".into()))?;
        let mut desktop = Desktop {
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
        if desktop.layouts.len() < 2 {
            return Err(PlatformError::Unavailable(
                "Добавьте хотя бы две раскладки в настройках клавиатуры macOS, например ABC и Русская.".into(),
            ));
        }
        let desktop = Arc::new(desktop);
        Ok((
            Box::new(Sources(desktop.clone())),
            Box::new(Observer { desktop, shortcut }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut source = SourceMap::new();
        source.identifier[..2].copy_from_slice(b"ru");
        source.language[..2].copy_from_slice(b"ru");
        source.levels[0x31] = [32, 32];
        let mac = [0x05_u16, 0x04, 0x0b, 0x02, 0x11, 0x2d];
        for ((key, lower), upper) in mac.into_iter().zip("привет".chars()).zip("ПРИВЕТ".chars())
        {
            source.levels[usize::from(key)] = [lower as u32, upper as u32];
        }
        let layout = source.layout(LayoutId(1)).unwrap();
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
