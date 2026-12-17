mod host;
mod process;
mod session;

use std::ffi::OsString;

use windows_service::{define_windows_service, service_dispatcher};

fn main() -> windows_service::Result<()> {
    service_dispatcher::start(host::SERVICE_NAME, ffi_service_main)
}

fn service_entry(_arguments: Vec<OsString>) {
    if let Err(error) = host::run() {
        tracing::error!(%error, "agent service failed");
    }
}

define_windows_service!(ffi_service_main, service_entry);
