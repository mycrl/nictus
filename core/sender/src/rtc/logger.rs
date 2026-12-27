use std::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr,
};

use crate::cxx::LoggingSeverity;

unsafe extern "C" fn logging_callback(
    message: *const c_char,
    file: *const c_char,
    line: c_int,
    severity: LoggingSeverity,
    _ctx: *mut c_void,
) {
    if message.is_null() {
        tracing::error!(target: "rtc", "logging callback received a null message");

        return;
    }

    let message = unsafe { CStr::from_ptr(message) }
        .to_string_lossy()
        .trim_end_matches(['\r', '\n'])
        .to_string();

    let file = if !file.is_null() {
        Some(
            unsafe { CStr::from_ptr(file) }
                .to_string_lossy()
                .into_owned(),
        )
    } else {
        None
    };

    let file = file
        .as_deref()
        .filter(|file| !file.is_empty())
        .unwrap_or("");

    match severity {
        LoggingSeverity::LoggingSeverityVerbose => {
            tracing::debug!(target: "rtc", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityInfo => {
            tracing::info!(target: "rtc", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityWarning => {
            tracing::warn!(target: "rtc", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityError => {
            tracing::error!(target: "rtc", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityNone => {}
    }
}

/// Installs a process-wide librtc log handler that forwards messages to the
/// `rtc` tracing target.
///
/// WebRTC verbose messages are emitted at debug level with the original file
/// and line as fields. Installing the handler again replaces the active one.
pub fn set_log_handler() {
    unsafe {
        crate::cxx::rtc_set_log_handler(
            Some(logging_callback),
            LoggingSeverity::LoggingSeverityVerbose,
            ptr::null_mut(),
        );
    }
}

/// Restores librtc's default process-wide log handler.
///
/// Call this only after WebRTC peer connections have stopped using the Rust
/// callback, and before the host tracing subscriber is uninstalled.
pub fn remove_log_handler() {
    unsafe {
        crate::cxx::rtc_remove_log_handler();
    }
}
