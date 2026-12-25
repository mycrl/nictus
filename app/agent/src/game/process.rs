use std::{
    ffi::c_void,
    mem::size_of,
    os::windows::io::AsRawHandle,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use tokio::{
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    sync::watch,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ELEVATION_REQUIRED, HANDLE, HLOCAL, HWND, LocalFree},
        Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation,
            QueryInformationJobObject, SetInformationJobObject,
        },
        UI::WindowsAndMessaging::{
            IsIconic, IsWindow, SW_RESTORE, SetForegroundWindow, ShowWindow,
        },
    },
    core::{BOOL, PCWSTR},
};

const MAX_FRAME_SIZE: u32 = 1024 * 1024;
const MAX_JOB_PROCESS_IDS: usize = 256;

/// One private Agent-to-game control endpoint.
pub struct PipeIdentity {
    pub path: String,
    pub token: String,
}

impl PipeIdentity {
    /// Creates a random pipe name and one-time authentication token.
    pub fn create() -> Result<Self> {
        let mut token = [0u8; 32];
        getrandom::fill(&mut token).context("failed to generate the bridge token")?;

        let mut suffix = [0u8; 8];
        getrandom::fill(&mut suffix).context("failed to generate the bridge pipe name")?;
        let suffix = suffix
            .into_iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();

        Ok(Self {
            path: format!(r"\\.\pipe\nictus-agent-{}-{suffix}", std::process::id()),
            token: token
                .into_iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        })
    }

    /// Creates the first Named Pipe server instance with an owner-only DACL.
    pub fn create_server(&self) -> Result<NamedPipeServer> {
        let descriptor = SecurityDescriptor::owner_only()?;
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0.0,
            bInheritHandle: BOOL(0),
        };

        let mut options = ServerOptions::new();
        options
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .max_instances(1)
            .out_buffer_size(MAX_FRAME_SIZE)
            .in_buffer_size(MAX_FRAME_SIZE);

        // SAFETY: the security attributes and descriptor remain alive until
        // CreateNamedPipeW returns, and descriptor ownership remains local.
        let server = unsafe {
            options.create_with_security_attributes_raw(
                &self.path,
                &mut attributes as *mut SECURITY_ATTRIBUTES as *mut c_void,
            )
        }
        .with_context(|| format!("failed to create bridge pipe {}", self.path))?;

        Ok(server)
    }
}

/// Current-user-only security descriptor for the bridge pipe.
struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl SecurityDescriptor {
    fn owner_only() -> Result<Self> {
        let sddl = "D:P(A;;GA;;;OW)\0".encode_utf16().collect::<Vec<_>>();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();

        // SAFETY: sddl is NUL-terminated and descriptor is written on success.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                1,
                &mut descriptor,
                None,
            )
        }
        .context("failed to create the Named Pipe security descriptor")?;

        Ok(Self(descriptor))
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: this allocation came from
            // ConvertStringSecurityDescriptorToSecurityDescriptorW.
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0.0)));
            }
        }
    }
}

/// A launched game kept alive only while the Agent owns the job.
pub struct GameProcess {
    job: JobHandle,
    exited: watch::Receiver<bool>,
    exit_detail: Arc<Mutex<Option<String>>>,
}

impl GameProcess {
    /// Launches the configured game and assigns it to a kill-on-close job.
    pub fn launch(
        executable: &Path,
        arguments: &[String],
        identity: &PipeIdentity,
    ) -> Result<Self> {
        Self::launch_inner(executable, arguments, Some(identity))
    }

    /// Launches a WGC game without enabling the Unreal bridge environment.
    pub fn launch_without_bridge(executable: &Path, arguments: &[String]) -> Result<Self> {
        Self::launch_inner(executable, arguments, None)
    }

    fn launch_inner(
        executable: &Path,
        arguments: &[String],
        identity: Option<&PipeIdentity>,
    ) -> Result<Self> {
        let mut command = Command::new(executable);
        command
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());

        if let Some(identity) = identity {
            command
                .env("NICTUS_BRIDGE_PIPE", &identity.path)
                .env("NICTUS_BRIDGE_TOKEN", &identity.token);
        }

        if let Some(directory) = executable
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
        {
            command.current_dir(directory);
        }

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) if error.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED.0 as i32) => {
                bail!(
                    "game {} requires administrator privileges; restart the Agent as administrator",
                    executable.display()
                );
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to launch game {}", executable.display()));
            }
        };

        let job = match JobHandle::create_for(&child) {
            Ok(job) => job,
            Err(error) => {
                let _ = child.kill();
                return Err(error);
            }
        };

        let (exited, exit_receiver) = watch::channel(false);
        let exit_detail = Arc::new(Mutex::new(None));
        let detail = exit_detail.clone();

        tokio::task::spawn_blocking(move || {
            let status = child.wait();
            let text = match status {
                Ok(status) => format_exit_status(status),
                Err(error) => format!("failed to wait for the game process: {error}"),
            };

            *detail.lock() = Some(text);
            let _ = exited.send(true);
        });

        Ok(Self {
            job,
            exited: exit_receiver,
            exit_detail,
        })
    }

    /// Waits until the game exits and returns a diagnostic description.
    pub async fn closed(&mut self) -> String {
        while !*self.exited.borrow() && self.exited.changed().await.is_ok() {}

        self.exit_reason()
    }

    /// Returns whether the launched game has exited.
    pub fn has_exited(&self) -> bool {
        *self.exited.borrow()
    }

    /// Returns a diagnostic description for an exited game.
    pub fn exit_reason(&self) -> String {
        self.exit_detail
            .lock()
            .clone()
            .unwrap_or_else(|| "game process exited".to_owned())
    }

    /// Returns all live process identifiers assigned to this game's Job Object.
    pub fn process_ids(&self) -> Result<Vec<u32>> {
        self.job.process_ids()
    }
}

impl Drop for GameProcess {
    fn drop(&mut self) {
        self.job.close();
    }
}

fn format_exit_status(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("game process exited with code {code}"),
        None => "game process terminated without an exit code".to_owned(),
    }
}

/// Owned Win32 Job Object configured to terminate the game with the Agent.
struct JobHandle(HANDLE);

impl JobHandle {
    fn create_for(child: &Child) -> Result<Self> {
        // SAFETY: a null name creates an unnamed job owned by this process.
        let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
            .context("failed to create the game Job Object")?;
        let job = Self(handle);

        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        // SAFETY: limits is the correctly sized information structure for
        // JobObjectExtendedLimitInformation.
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .context("failed to configure the game Job Object")?;

        // SAFETY: the handle belongs to the live child process returned by
        // Command::spawn.
        unsafe { AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())) }
            .context("failed to assign the game process to its Job Object")?;

        Ok(job)
    }

    fn close(&mut self) {
        let handle = std::mem::take(&mut self.0);
        if !handle.is_invalid() {
            // SAFETY: this handle is uniquely owned by JobHandle.
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
    }

    fn process_ids(&self) -> Result<Vec<u32>> {
        let mut storage = vec![0usize; 2 + MAX_JOB_PROCESS_IDS];
        let size = u32::try_from(storage.len() * size_of::<usize>()).unwrap_or(u32::MAX);
        let list = storage
            .as_mut_ptr()
            .cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();

        // SAFETY: storage is aligned for usize and large enough for the fixed
        // header plus MAX_JOB_PROCESS_IDS process identifiers.
        unsafe {
            QueryInformationJobObject(
                Some(self.0),
                JobObjectBasicProcessIdList,
                list.cast(),
                size,
                None,
            )
        }
        .context("failed to query game Job Object processes")?;

        let count = unsafe {
            (*list)
                .NumberOfProcessIdsInList
                .min(MAX_JOB_PROCESS_IDS as u32) as usize
        };
        let mut process_ids = Vec::with_capacity(count);

        for index in 0..count {
            // SAFETY: count came from the API and storage contains at least
            // MAX_JOB_PROCESS_IDS entries following the fixed header.
            let process_id = unsafe { *(*list).ProcessIdList.as_ptr().add(index) };
            process_ids.push(
                u32::try_from(process_id)
                    .context("game Job Object returned an invalid process identifier")?,
            );
        }

        Ok(process_ids)
    }
}

impl Drop for JobHandle {
    fn drop(&mut self) {
        self.close();
    }
}

// SAFETY: Win32 kernel handles may be used from any thread in the process.
unsafe impl Send for JobHandle {}

/// Brings one captured game window to the foreground for input injection.
pub fn activate_window(hwnd: HWND) {
    // SAFETY: hwnd was returned from an enumerated live top-level window.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }

        if !SetForegroundWindow(hwnd).as_bool() {
            tracing::warn!(?hwnd, "Windows refused to focus the game window");
        }
    }
}

/// Returns whether a captured game window still exists.
pub fn is_window_open(hwnd: HWND) -> bool {
    // SAFETY: callers pass an HWND previously returned by WGC discovery.
    unsafe { IsWindow(Some(hwnd)).as_bool() }
}
