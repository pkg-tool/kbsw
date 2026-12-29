//! Main-thread integration check for the production Quartz edit planner.

use std::ffi::{c_char, CStr, CString};
use std::ptr;

use objc2_core_graphics::CGSessionCopyCurrentDictionary;

use super::{
    post_batches, replacement_events, CFRetained, CGEvent, CGEventSource, CGEventSourceStateID,
    Layout,
};

unsafe extern "C" {
    fn kbd53_check_caret_offsets() -> bool;
    fn kbd53_check_text_view(
        before: *const c_char,
        after: *const c_char,
        selected: bool,
        edit: *const *const CGEvent,
        edit_len: usize,
        undo: *const *const CGEvent,
        undo_len: usize,
    ) -> *const c_char;
}

fn pointers(events: &[CFRetained<CGEvent>]) -> Vec<*const CGEvent> {
    let mut delivered = Vec::with_capacity(events.len());
    post_batches(
        events,
        || Ok(()),
        &|| Ok(()),
        |event| delivered.push(ptr::from_ref(&**event)),
    )
    .expect("offscreen delivery");
    assert_eq!(delivered.len(), events.len());
    delivered
}

fn round_trip(from: &Layout, to: &Layout, before: &str, after: &str, selected: bool) {
    let source = CGEventSource::new(CGEventSourceStateID::Private).expect("private Quartz source");
    let erase = if selected {
        0
    } else {
        before.chars().count() as u32
    };
    let edit = replacement_events(&source, &to.map, erase, after).expect("prepare replacement");
    let undo = replacement_events(&source, &from.map, after.chars().count() as u32, before)
        .expect("prepare undo");
    let edit_refs = pointers(&edit);
    let undo_refs = pointers(&undo);
    let original = CString::new(before).unwrap();
    let corrected = CString::new(after).unwrap();
    // SAFETY: the two C strings, event owners and pointer arrays live through
    // this synchronous call. The native side borrows all of them.
    let error = unsafe {
        kbd53_check_text_view(
            original.as_ptr(),
            corrected.as_ptr(),
            selected,
            edit_refs.as_ptr(),
            edit_refs.len(),
            undo_refs.as_ptr(),
            undo_refs.len(),
        )
    };
    if !error.is_null() {
        // SAFETY: all non-null results are static NUL-terminated literals.
        let reason = unsafe { CStr::from_ptr(error) }.to_string_lossy();
        panic!("NSTextView {before:?} -> {after:?} (selection={selected}): {reason}");
    }
}

/// Run on the AppKit main thread with the three reference TIS layouts.
/// All events stay in a private, offscreen text view.
pub fn check_text_view(abc: &Layout, german: &Layout, russian: &Layout) {
    // SAFETY: this test owns its synthetic AX ranges and never queries a field.
    assert!(unsafe { kbd53_check_caret_offsets() });
    assert!(
        CGSessionCopyCurrentDictionary().is_some(),
        "NSTextView requires WindowServer"
    );
    for (from, to, before, after) in [
        (abc, russian, "Ghbdtn", "Привет"),
        (russian, abc, "Привет", "Ghbdtn"),
        (abc, german, "Yzy  ", "Zyz  "),
        (german, abc, "Zyz  ", "Yzy  "),
        (german, russian, "Zyz  ", "Нян  "),
        (russian, german, "Нян  ", "Zyz  "),
    ] {
        for selected in [false, true] {
            round_trip(from, to, before, after, selected);
        }
    }
    // Verify the physical positions used by the short-word scenarios against
    // Apple's own maps, then exercise the entire edit and undo in NSTextView.
    for (before, after) in [
        ("b ghbdtn ", "и привет "),
        ("f rfr ", "а как "),
        ("b z [jxe ", "и я хочу "),
        ("ghbdtn b vbh ", "привет и мир "),
    ] {
        assert!(
            before
                .chars()
                .map(|ch| abc.map.encode(ch).unwrap())
                .eq(after.chars().map(|ch| russian.map.encode(ch).unwrap())),
            "{before:?} -> {after:?}"
        );
        round_trip(abc, russian, before, after, false);
    }
    round_trip(russian, russian, "Привет ё", "ПРИВЕТ Ё", true);
    round_trip(abc, abc, "HELLO!", "hello!", true);
    // The correction expands ß to SS. Undo must delete the longer result.
    round_trip(german, german, "äöüß", "ÄÖÜSS", true);
    println!("PASS AppKit word replacement and selection on all six layout pairs, case and undo");
    println!("PASS AX caret offsets and AppKit short-word phrases with undo");
}
