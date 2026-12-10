use std::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr,
};

use crate::cxx::streamer::LoggingSeverity;

unsafe extern "C" fn logging_callback(
    message: *const c_char,
    file: *const c_char,
    line: c_int,
    severity: LoggingSeverity,
    _ctx: *mut c_void,
) {
    if message.is_null() {
        tracing::error!(target: "streamer", "logging callback received a null message");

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
            tracing::debug!(target: "streamer", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityInfo => {
            tracing::info!(target: "streamer", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityWarning => {
            tracing::warn!(target: "streamer", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityError => {
            tracing::error!(target: "streamer", webrtc_file = file, webrtc_line = line, "{message}");
        }
        LoggingSeverity::LoggingSeverityNone => {}
    }
}

/// Sets the log handler for the WebRTC library.
pub fn set_log_handler() {
    unsafe {
        crate::cxx::streamer::rtc_set_log_handler(
            Some(logging_callback),
            LoggingSeverity::LoggingSeverityVerbose,
            ptr::null_mut(),
        );
    }
}

/// Removes the log handler for the WebRTC library.
pub fn remove_log_handler() {
    unsafe {
        crate::cxx::streamer::rtc_remove_log_handler();
    }
}
