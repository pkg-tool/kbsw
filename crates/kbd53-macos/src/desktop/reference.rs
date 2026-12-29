//! Read-only by default. Only an opted-in GitHub-hosted Mac temporarily
//! switches layouts, restoring its original sources before returning.
use std::ffi::{c_char, CString};

use super::{preferred_languages, source_info, Layout, LayoutId, SourceMap};
use crate::keys::{physical_code, typing_key};

unsafe extern "C" {
    fn kbd53_reference_map(name: *const c_char, keyboard: u32, map: *mut SourceMap) -> bool;
    fn kbd53_check_secure_fields() -> bool;
    fn kbd53_check_session() -> bool;
    fn kbd53_check_focus_timeout() -> bool;
    fn kbd53_check_symbolic_shortcuts() -> bool;
    fn kbd53_check_tis_switches() -> bool;
}

fn reference(keyboard: u32, index: u32, name: &str, language: &str) -> Layout {
    let full_name = format!("com.apple.keylayout.{name}");
    let identifier = CString::new(full_name.as_str()).unwrap();
    let mut source = SourceMap::new();
    // SAFETY: Both buffers live through this synchronous main-thread call.
    let found = unsafe { kbd53_reference_map(identifier.as_ptr(), keyboard, &mut source) };
    assert!(found, "missing installed Apple keyboard {name}");
    let layout = source.layout(LayoutId(index)).expect("usable Apple layout");
    assert_eq!(layout.display_name, full_name);
    assert_eq!(layout.language, language);
    for code in layout.map.codes() {
        for shift in [false, true] {
            if let Some(ch) = layout.map.decode(code, shift) {
                let (mac, shifted) = typing_key(&layout.map, ch).expect("typeable key");
                assert_eq!(
                    layout.map.decode(physical_code(mac).unwrap(), shifted),
                    Some(ch),
                    "{name} cannot reproduce a mapped character on keyboard {keyboard}"
                );
            }
        }
    }
    layout
}

fn convert(source: &Layout, target: &Layout, text: &str) -> String {
    text.chars()
        .map(|ch| {
            let (key, shift) = typing_key(&source.map, ch).unwrap();
            target
                .map
                .decode(physical_code(key).unwrap(), shift)
                .unwrap()
        })
        .collect()
}

fn check_keyboard(keyboard: u32) -> [Layout; 3] {
    let abc = reference(keyboard, 0, "ABC", "en");
    let german = reference(keyboard, 1, "German", "de");
    let russian = reference(keyboard, 2, "Russian", "ru");
    assert_eq!(convert(&abc, &russian, "Ghbdtn "), "Привет ");
    assert_eq!(convert(&russian, &abc, "руддщ"), "hello");
    assert_eq!(convert(&abc, &german, "Yz  "), "Zy  ");
    assert_eq!(convert(&german, &abc, "Zy  "), "Yz  ");
    assert_eq!(convert(&german, &russian, "Zy  "), "Ня  ");
    assert_eq!(convert(&russian, &german, "Ня  "), "Zy  ");
    assert_eq!(convert(&russian, &abc, "Ня  "), "Yz  ");
    println!("PASS ABC, German, Russian key maps and reverse typing on keyboard type {keyboard}");
    [abc, german, russian]
}

/// Run on the AppKit main thread. Both ANSI and ISO hardware types go
/// through the same UCKeyTranslate, filtering and reverse lookup as the app.
pub fn check_native_layouts() -> [Layout; 3] {
    // SAFETY: private serial queue only. No desktop settings or real input.
    assert!(unsafe { kbd53_check_focus_timeout() });
    println!("PASS delayed focus actions cancelled before resuming the test queue");
    // SAFETY: synthetic notifications on a private center, on the main thread.
    assert!(unsafe { kbd53_check_session() });
    println!("PASS sleep, user activation, permission changes and observer teardown");
    // SAFETY: local AppKit controls only. The test binary runs on the main thread.
    assert!(unsafe { kbd53_check_secure_fields() });
    println!("PASS Secure and ordinary AppKit fields and their field editors");
    // SAFETY: this main-thread check only reads shortcuts and creates local fixtures.
    assert!(unsafe { kbd53_check_symbolic_shortcuts() });
    println!("PASS System keyboard shortcut filtering");
    match super::native::system_shortcuts() {
        Some(keys) => println!(
            "INFO Enabled system shortcuts F12={} Shift+F12={} F15={} Shift+F15={}",
            keys.f12, keys.shift_f12, keys.f15, keys.shift_f15
        ),
        None => println!("SKIP macOS symbolic shortcut list unavailable"),
    }
    assert!(!preferred_languages().is_empty());
    let before = source_info().expect("read enabled TIS sources");
    assert!(!before.layouts.is_empty());
    let layouts = check_keyboard(40);
    check_keyboard(41);
    let after = source_info().expect("re-read enabled TIS sources");
    assert_eq!(before.current, after.current);
    assert!(before
        .layouts
        .iter()
        .map(|l| &l.display_name)
        .eq(after.layouts.iter().map(|l| &l.display_name)));
    // SAFETY: synchronous main-thread test. The native bridge guards its
    // own CI-only opt-in and restores the runner's sources in @finally.
    assert!(unsafe { kbd53_check_tis_switches() }, "TIS layout switches");
    layouts
}
