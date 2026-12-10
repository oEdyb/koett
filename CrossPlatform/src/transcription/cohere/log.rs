use std::ffi::{CStr, c_char, c_int, c_void};
use std::io::Write;

const TRANSCRIBE_LOG_LEVEL_INFO: c_int = 1;
const TRANSCRIBE_LOG_LEVEL_ERROR: c_int = 3;

type LogCallback = unsafe extern "C" fn(c_int, *const c_char, *mut c_void);

/// The engine's debug log writes lines on every decode; keep only the rest.
pub(super) fn drop_debug(library: &libloading::Library) {
    // SAFETY: the signature matches transcribe.h, and this runs once, before any model loads.
    unsafe {
        if let Ok(set) =
            library.get::<unsafe extern "C" fn(LogCallback, *mut c_void)>(b"transcribe_log_set\0")
        {
            set(forward, std::ptr::null_mut());
        }
    }
}

unsafe extern "C" fn forward(level: c_int, message: *const c_char, _userdata: *mut c_void) {
    if message.is_null()
        || !(TRANSCRIBE_LOG_LEVEL_INFO..=TRANSCRIBE_LOG_LEVEL_ERROR).contains(&level)
    {
        return;
    }
    // SAFETY: the engine passes a NUL-terminated string that lives for this call.
    let message = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let _ = writeln!(std::io::stderr(), "{}", message.trim_end());
}
