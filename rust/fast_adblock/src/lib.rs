pub mod engine;
pub mod parser;
pub mod simd;
pub mod snapshot;
pub mod url;

use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::c_char;
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Mutex;

use crate::engine::AdblockEngine;

pub struct FastAdblockHandle {
    frozen: AtomicPtr<AdblockEngine>,
    builder: Mutex<Option<Box<AdblockEngine>>>,
}

impl Drop for FastAdblockHandle {
    fn drop(&mut self) {
        let ptr = self.frozen.swap(ptr::null_mut(), Ordering::AcqRel);
        if !ptr.is_null() {
            unsafe {
                drop(Box::from_raw(ptr));
            }
        }
    }
}

impl FastAdblockHandle {
    #[inline(always)]
    fn with_engine<R, F: FnOnce(&AdblockEngine) -> R>(&self, default: R, f: F) -> R {
        let ptr = self.frozen.load(Ordering::Acquire);
        if !ptr.is_null() {
            return f(unsafe { &*ptr });
        }
        if let Ok(guard) = self.builder.lock() {
            if let Some(ref eng) = *guard {
                return f(eng);
            }
        }
        default
    }
}

#[no_mangle]
pub extern "C" fn fast_adblock_init() -> *mut FastAdblockHandle {
    let handle = Box::new(FastAdblockHandle {
        frozen: AtomicPtr::new(ptr::null_mut()),
        builder: Mutex::new(Some(Box::new(AdblockEngine::new()))),
    });
    Box::into_raw(handle)
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_freeze(handle: *mut FastAdblockHandle) {
    if handle.is_null() {
        return;
    }
    let h = &*handle;
    if let Ok(mut guard) = h.builder.lock() {
        if let Some(mut boxed) = guard.take() {
            boxed.compile();
            let raw = Box::into_raw(boxed);
            h.frozen.store(raw, Ordering::Release);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_destroy(handle: *mut FastAdblockHandle) {
    if !handle.is_null() {
        drop(Box::from_raw(handle));
    }
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_set_turbo_mode(
    handle: *mut FastAdblockHandle,
    turbo_flags: u32,
) {
    if handle.is_null() {
        return;
    }
    let h = &*handle;
    if !h.frozen.load(Ordering::Acquire).is_null() {
        return;
    }
    if let Ok(mut guard) = h.builder.lock() {
        if let Some(ref mut eng) = *guard {
            eng.set_turbo_mode(turbo_flags);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_add_js_allow_domain(
    handle: *mut FastAdblockHandle,
    domain_ptr: *const c_char,
    domain_len: usize,
) {
    if handle.is_null() || domain_ptr.is_null() || domain_len == 0 {
        return;
    }
    let h = &*handle;
    if !h.frozen.load(Ordering::Acquire).is_null() {
        return;
    }
    let bytes = slice::from_raw_parts(domain_ptr as *const u8, domain_len);
    if let Ok(dom) = std::str::from_utf8(bytes) {
        if let Ok(mut guard) = h.builder.lock() {
            if let Some(ref mut eng) = *guard {
                eng.add_js_allow_domain(dom);
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_load_js_allowlist_file(
    handle: *mut FastAdblockHandle,
    path_cstr: *const c_char,
) -> i64 {
    if handle.is_null() || path_cstr.is_null() {
        return -1;
    }
    let h = &*handle;
    if !h.frozen.load(Ordering::Acquire).is_null() {
        return -1;
    }
    let path = match CStr::from_ptr(path_cstr).to_str() {
        Ok(p) => p,
        Err(_) => return -1,
    };
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return -1,
    };
    if let Ok(mut guard) = h.builder.lock() {
        if let Some(ref mut eng) = *guard {
            return eng.load_js_allowlist_text(&content) as i64;
        }
    }
    -1
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_load_mmap(
    handle: *mut FastAdblockHandle,
    path_cstr: *const c_char,
) -> i64 {
    if handle.is_null() || path_cstr.is_null() {
        return -1;
    }
    let h = &*handle;
    if !h.frozen.load(Ordering::Acquire).is_null() {
        return -1;
    }
    let path = match CStr::from_ptr(path_cstr).to_str() {
        Ok(p) => p,
        Err(_) => return -1,
    };
    #[cfg(any(unix, windows))]
    if let Ok(mut guard) = h.builder.lock() {
        if let Some(ref mut eng) = *guard {
            return match eng.load_mmap_snapshot(path) {
                Ok(n) => n as i64,
                Err(_) => -1,
            };
        }
    }
    -1
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_load_filter_text(
    handle: *mut FastAdblockHandle,
    text_ptr: *const c_char,
    text_len: usize,
) -> usize {
    if handle.is_null() || text_ptr.is_null() || text_len == 0 {
        return 0;
    }
    let h = &*handle;
    if !h.frozen.load(Ordering::Acquire).is_null() {
        return 0;
    }
    let bytes = slice::from_raw_parts(text_ptr as *const u8, text_len);
    let text = String::from_utf8_lossy(bytes);
    if let Ok(mut guard) = h.builder.lock() {
        if let Some(ref mut eng) = *guard {
            return eng.load_filter_text(&text);
        }
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_load_filter_file(
    handle: *mut FastAdblockHandle,
    path_cstr: *const c_char,
) -> i64 {
    if handle.is_null() || path_cstr.is_null() {
        return -1;
    }
    let h = &*handle;
    if !h.frozen.load(Ordering::Acquire).is_null() {
        return -1;
    }
    let path = match CStr::from_ptr(path_cstr).to_str() {
        Ok(p) => p,
        Err(_) => return -1,
    };
    let content = match fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return -1,
    };
    if let Ok(mut guard) = h.builder.lock() {
        if let Some(ref mut eng) = *guard {
            return eng.load_filter_text(&content) as i64;
        }
    }
    -1
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_should_block(
    handle: *const FastAdblockHandle,
    url_ptr: *const c_char,
    url_len: usize,
    source_url_ptr: *const c_char,
    source_url_len: usize,
    resource_type: u32,
) -> bool {
    if handle.is_null() || url_ptr.is_null() || url_len == 0 {
        return false;
    }
    let url_bytes = slice::from_raw_parts(url_ptr as *const u8, url_len);
    let url = match std::str::from_utf8(url_bytes) {
        Ok(s) => s,
        Err(_) => return false,
    };

    let source_url = if !source_url_ptr.is_null() && source_url_len > 0 {
        let src_bytes = slice::from_raw_parts(source_url_ptr as *const u8, source_url_len);
        std::str::from_utf8(src_bytes).unwrap_or("")
    } else {
        ""
    };

    (*handle).with_engine(false, |eng| eng.should_block(url, source_url, resource_type))
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_should_block_document_js(
    handle: *const FastAdblockHandle,
    host_ptr: *const c_char,
    host_len: usize,
) -> bool {
    if handle.is_null() || host_ptr.is_null() || host_len == 0 {
        return false;
    }
    let host_bytes = slice::from_raw_parts(host_ptr as *const u8, host_len);
    let host = match std::str::from_utf8(host_bytes) {
        Ok(s) => s,
        Err(_) => return false,
    };
    (*handle).with_engine(false, |eng| eng.should_block_document_js(host))
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_cosmetic_css(
    handle: *const FastAdblockHandle,
    host_ptr: *const c_char,
    host_len: usize,
    include_generic: bool,
    out_len: *mut usize,
) -> *mut c_char {
    if handle.is_null() || host_ptr.is_null() || host_len == 0 {
        return ptr::null_mut();
    }
    let host_bytes = slice::from_raw_parts(host_ptr as *const u8, host_len);
    let host = match std::str::from_utf8(host_bytes) {
        Ok(s) => s,
        Err(_) => return ptr::null_mut(),
    };

    let css_opt = (*handle).with_engine(None, |eng| eng.cosmetic_css(host, include_generic));

    match css_opt {
        Some(css) => {
            if !out_len.is_null() {
                *out_len = css.len();
            }
            match CString::new(css) {
                Ok(cstr) => cstr.into_raw(),
                Err(_) => ptr::null_mut(),
            }
        }
        None => {
            if !out_len.is_null() {
                *out_len = 0;
            }
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

#[no_mangle]
pub unsafe extern "C" fn fast_adblock_stats(
    handle: *const FastAdblockHandle,
    out_checked: *mut u64,
    out_blocked: *mut u64,
    out_rule_count: *mut u64,
) {
    if handle.is_null() {
        return;
    }
    (*handle).with_engine((), |eng| {
        let (checked, blocked, rules) = eng.stats();
        if !out_checked.is_null() {
            *out_checked = checked;
        }
        if !out_blocked.is_null() {
            *out_blocked = blocked;
        }
        if !out_rule_count.is_null() {
            *out_rule_count = rules;
        }
    });
}
