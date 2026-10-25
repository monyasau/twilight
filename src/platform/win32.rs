//! Thin helpers over the raw Win32 API.
//!
//! Twilight deliberately uses `windows-sys` (the raw bindings) rather than the
//! higher level wrapper crate: this module is the only place that has to deal
//! with null terminated buffers, `SYSTEMTIME` and error codes.

use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, SYSTEMTIME};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND,
};

/// The name of the mutex that keeps Twilight to one instance per user session.
const INSTANCE_MUTEX: &str = "Twilight.SingleInstance";

/// A UTF-16 buffer for the wide Win32 entry points. Keep it alive for as long as
/// the pointer is handed out.
pub fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The most recent Win32 error code, for diagnostics.
pub fn last_error() -> u32 {
    unsafe { GetLastError() }
}

/// Ensures only one copy of Twilight runs, by holding a named mutex for the
/// lifetime of the process (the handle is intentionally never closed).
pub fn claim_single_instance() -> Result<(), String> {
    let name = to_wide(INSTANCE_MUTEX);
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return Err(format!(
            "Twilight could not create its instance mutex (error {}).",
            last_error()
        ));
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err(
            "Twilight is already running. Look for its icon in the notification area.".into(),
        );
    }
    Ok(())
}

/// The local time of day, as seconds since local midnight.
///
/// This is the whole of Twilight's clock. The switch points are wall-clock times
/// and the wait until the next one is measured on that same clock, so neither
/// the schedule nor this function needs dates or time zones. Windows applies the
/// daylight saving rules before handing the time over.
pub fn local_seconds_of_day() -> i64 {
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut local) };

    local.wHour as i64 * 3600 + local.wMinute as i64 * 60 + local.wSecond as i64
}

/// Reports a problem the user should know about and that cannot be handled.
pub fn fatal(message: &str) {
    show(message, MB_ICONERROR | MB_SETFOREGROUND);
}

/// Reports a problem caused by something the user just asked for.
pub fn warn(message: &str) {
    show(message, MB_ICONWARNING);
}

fn show(message: &str, style: u32) {
    let message = to_wide(message);
    let title = to_wide("Twilight");
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | style,
        );
    }
}
