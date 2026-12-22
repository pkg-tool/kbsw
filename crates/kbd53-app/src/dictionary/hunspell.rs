//! Optional Linux Hunspell C API. The library stays loaded while handles exist.
#![allow(unsafe_code)]

use std::ffi::{c_char, c_int, c_void, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};

use libloading::Library;

type Create = unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_void;
type Spell = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
type Destroy = unsafe extern "C" fn(*mut c_void);

struct Api {
    create: Create,
    spell: Spell,
    destroy: Destroy,
    _library: Library,
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        // SAFETY: resolve only the public C ABI from a fixed SONAME.
        // Function pointers stay valid because Api retains the library.
        unsafe {
            let library = Library::new("libhunspell-1.7.so.0").ok()?;
            Some(Api {
                create: *library.get::<Create>(b"Hunspell_create\0").ok()?,
                spell: *library.get::<Spell>(b"Hunspell_spell\0").ok()?,
                destroy: *library.get::<Destroy>(b"Hunspell_destroy\0").ok()?,
                _library: library,
            })
        }
    })
    .as_ref()
}

pub(super) fn available() -> bool {
    api().is_some()
}

struct Handle {
    ptr: NonNull<c_void>,
    api: &'static Api,
}

// SAFETY: an instance has no thread affinity. All accesses to this
// instance, including drop, are exclusive through the owning mutex.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner of the handle created below.
        unsafe { (self.api.destroy)(self.ptr.as_ptr()) };
    }
}

pub(super) struct Hunspell(Mutex<Handle>);

impl Hunspell {
    pub(super) fn open(dic: &Path) -> Option<Self> {
        let api = api()?;
        let aff = CString::new(dic.with_extension("aff").as_os_str().as_bytes()).ok()?;
        let dic = CString::new(dic.as_os_str().as_bytes()).ok()?;
        // SAFETY: Hunspell reads both terminated file names during construction.
        let ptr = NonNull::new(unsafe { (api.create)(aff.as_ptr(), dic.as_ptr()) })?;
        Some(Self(Mutex::new(Handle { ptr, api })))
    }

    pub(super) fn contains(&self, word: &str) -> bool {
        // Hunspell accepts numbers and strips trailing periods. Those would
        // change the detector's choice of how much text to erase.
        if word.len() > 255
            || !word
                .split(['\'', '’'])
                .all(|s| !s.is_empty() && s.chars().all(char::is_alphabetic))
        {
            return false;
        }
        let Ok(handle) = self.0.lock() else {
            return false;
        };
        let check = |spelling: &str| {
            let Ok(key) = CString::new(spelling) else {
                return false;
            };
            // SAFETY: the live handle is locked for the call. The NUL-terminated
            // input belongs to this stack frame and is never retained.
            unsafe { (handle.api.spell)(handle.ptr.as_ptr(), key.as_ptr()) != 0 }
        };
        if check(word) {
            return true;
        }
        // A lowercase keyboard entry can be a German noun or a proper name.
        let mut chars = word.chars();
        match chars.next() {
            Some(first) if first.is_lowercase() => {
                let mut title = first.to_uppercase().collect::<String>();
                title.push_str(chars.as_str());
                check(&title)
            }
            _ => check(&word.to_lowercase()),
        }
    }
}
