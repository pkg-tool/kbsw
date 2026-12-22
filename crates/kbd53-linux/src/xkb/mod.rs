//! Compile the system keymap once. Only plain Rust character data leaves this module.

use std::ffi::{c_char, c_uint, c_void, CStr};
use std::ptr::{self, NonNull};

use kbd53_core::layout::LayoutMap;

use crate::ioc::{KEY_LEFTSHIFT, KEY_SPACE};

// The evdev XKB rules reserve keycodes 0–7.
const XKB_OFFSET: u32 = 8;
const XKB_CONTEXT_NO_ENVIRONMENT_NAMES: c_uint = 1 << 1;
const XKB_LOG_LEVEL_CRITICAL: c_uint = 10;

#[repr(C)]
struct RuleNames {
    rules: *const c_char,
    model: *const c_char,
    layout: *const c_char,
    variant: *const c_char,
    options: *const c_char,
}

// Link to the runtime SONAME so building does not require the -dev symlink.
#[link(name = "libxkbcommon.so.0", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    fn xkb_context_new(flags: c_uint) -> *mut c_void;
    fn xkb_context_set_log_level(context: *mut c_void, level: c_uint);
    fn xkb_context_unref(context: *mut c_void);
    fn xkb_keymap_new_from_names(
        context: *mut c_void,
        names: *const RuleNames,
        flags: c_uint,
    ) -> *mut c_void;
    fn xkb_keymap_unref(keymap: *mut c_void);
    fn xkb_state_new(keymap: *mut c_void) -> *mut c_void;
    fn xkb_state_unref(state: *mut c_void);
    fn xkb_state_key_get_utf32(state: *mut c_void, key: u32) -> u32;
    fn xkb_state_update_key(state: *mut c_void, key: u32, direction: c_uint) -> c_uint;
}

struct State(NonNull<c_void>);

impl State {
    fn new(layout: &CStr, variant: Option<&CStr>) -> Option<Self> {
        let names = RuleNames {
            rules: c"evdev".as_ptr(),
            model: c"pc105".as_ptr(),
            layout: layout.as_ptr(),
            variant: variant.map_or(ptr::null(), CStr::as_ptr),
            options: ptr::null(),
        };
        // SAFETY: all names are live NUL-terminated strings or null. Each
        // constructor retains its parent, so we release our own reference
        // immediately, including when the next constructor returns null.
        unsafe {
            let context = NonNull::new(xkb_context_new(XKB_CONTEXT_NO_ENVIRONMENT_NAMES))?;
            xkb_context_set_log_level(context.as_ptr(), XKB_LOG_LEVEL_CRITICAL);
            let keymap = xkb_keymap_new_from_names(context.as_ptr(), &names, 0);
            xkb_context_unref(context.as_ptr());
            let keymap = NonNull::new(keymap)?;
            let state = xkb_state_new(keymap.as_ptr());
            xkb_keymap_unref(keymap.as_ptr());
            NonNull::new(state).map(Self)
        }
    }

    fn character(&self, code: u32) -> Option<char> {
        // SAFETY: the state is live and the key is from the evdev typing block.
        let cp = unsafe { xkb_state_key_get_utf32(self.0.as_ptr(), code + XKB_OFFSET) };
        // XKB returns zero for dead keys and multi-codepoint outputs.
        char::from_u32(cp).filter(|ch| !ch.is_control())
    }

    fn set_shift(&mut self, down: bool) {
        let shift = u32::from(KEY_LEFTSHIFT) + XKB_OFFSET;
        // SAFETY: exclusive state access; XKB_KEY_UP is 0 and XKB_KEY_DOWN is 1.
        unsafe { xkb_state_update_key(self.0.as_ptr(), shift, c_uint::from(down)) };
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // SAFETY: State owns the single reference returned by xkb_state_new.
        unsafe { xkb_state_unref(self.0.as_ptr()) };
    }
}

pub(super) fn compile(layout: &CStr, variant: Option<&CStr>) -> Option<LayoutMap> {
    let mut state = State::new(layout, variant)?;
    let mut map = LayoutMap::new();
    // Main rows plus Space, ISO and international keys. Keypad characters
    // depend on Num Lock and cannot be replayed safely from Shift alone.
    let keys = (2..=13)
        .chain(16..=27)
        .chain(30..=41)
        .chain(43..=53)
        .chain([u32::from(KEY_SPACE), 86, 89, 124]);
    for code in keys {
        let plain = state.character(code);
        state.set_shift(true);
        let shifted = state.character(code);
        state.set_shift(false);
        map.insert_levels(code, plain, shifted);
    }
    Some(map)
}
