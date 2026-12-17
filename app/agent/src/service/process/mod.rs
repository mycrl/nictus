mod worker;

use std::{
    ffi::{OsStr, c_void},
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr, slice,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use anyhow::{Context, Result, bail};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Security::{DuplicateTokenEx, SecurityImpersonation, TOKEN_ALL_ACCESS, TokenPrimary},
        System::{
            Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject,
            },
            RemoteDesktop::{
                WTS_SESSION_INFOW, WTSActive, WTSEnumerateSessionsW, WTSFreeMemory,
                WTSQueryUserToken,
            },
            Threading::{
                CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
                CreateProcessAsUserW, GetExitCodeProcess, INFINITE, PROCESS_INFORMATION,
                ResumeThread, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
            },
        },
    },
    core::{PCWSTR, PWSTR},
};

use tokio::sync::oneshot;

pub use self::worker::WorkerProcess;

/// Enumerates logged-in interactive Windows Sessions.
pub struct SessionCatalog;

impl SessionCatalog {
    pub fn active_ids() -> Result<Vec<u32>> {
        let mut raw = ptr::null_mut();
        let mut count = 0;
        unsafe { WTSEnumerateSessionsW(None, 0, 1, &mut raw, &mut count) }
            .context("failed to enumerate Windows Sessions")?;

        let memory = SessionMemory(raw);
        if memory.0.is_null() || count == 0 {
            return Ok(Vec::new());
        }

        let mut sessions = unsafe { slice::from_raw_parts(memory.0, count as usize) }
            .iter()
            .filter(|session| session.SessionId != 0 && session.State == WTSActive)
            .map(|session| session.SessionId)
            .collect::<Vec<_>>();
        sessions.sort_unstable();

        Ok(sessions)
    }
}

struct SessionMemory(*mut WTS_SESSION_INFOW);

impl Drop for SessionMemory {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WTSFreeMemory(self.0.cast());
            }
        }
    }
}

pub fn wide(value: &str) -> Vec<u16> {
    OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn wide_os(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

pub struct OwnedHandle(HANDLE);

unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    pub fn new(handle: HANDLE) -> Result<Self> {
        if handle.is_invalid() {
            bail!("Windows returned an invalid handle");
        }

        Ok(Self(handle))
    }

    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub struct UserToken {
    handle: OwnedHandle,
}

impl UserToken {
    /// Queries the token belonging to one logged-in user Session.
    pub fn for_session(session_id: u32) -> Result<Self> {
        let mut raw = HANDLE::default();

        unsafe { WTSQueryUserToken(session_id, &mut raw) }
            .with_context(|| format!("failed to query user token for Session {session_id}"))?;

        let source = OwnedHandle::new(raw)?;
        let mut primary = HANDLE::default();
        unsafe {
            DuplicateTokenEx(
                source.raw(),
                TOKEN_ALL_ACCESS,
                None,
                SecurityImpersonation,
                TokenPrimary,
                &mut primary,
            )
        }
        .with_context(|| format!("failed to duplicate primary token for Session {session_id}"))?;

        let handle = OwnedHandle::new(primary)?;

        Ok(Self { handle })
    }
}

pub struct Environment(*mut c_void);

impl Environment {
    pub fn raw(&self) -> *mut c_void {
        self.0
    }

    pub fn new(user: &UserToken) -> Result<Self> {
        let mut environment = ptr::null_mut();
        unsafe {
            CreateEnvironmentBlock(&mut environment, Some(user.handle.0), false)?;
        }

        Ok(Self(environment))
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyEnvironmentBlock(self.0);
        }
    }
}

pub struct Job(OwnedHandle);

impl Job {
    pub fn handle(&self) -> &OwnedHandle {
        &self.0
    }

    pub fn create() -> Result<Self> {
        let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
            .context("failed to create Agent Job Object")?;

        let mut information = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        information.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&information as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .context("failed to configure Agent Job Object")?;

        Ok(Self(OwnedHandle::new(handle)?))
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateJobObject(self.0.raw(), 1);
        }
    }
}

pub struct Process {
    handle: Option<Arc<OwnedHandle>>,
    id: u32,
}

unsafe impl Send for Process {}
unsafe impl Sync for Process {}

impl Process {
    pub fn create(
        job: &Job,
        user: &UserToken,
        executable: &Path,
        command: &str,
        desktop: &str,
    ) -> Result<Self> {
        let environment = Environment::new(user)?;

        let mut command = wide_os(OsStr::new(command));
        let application = wide_os(executable.as_os_str());

        let desktop = wide(desktop);
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_ptr() as *mut u16),
            ..STARTUPINFOW::default()
        };

        let directory = wide_os(
            executable
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .as_os_str(),
        );

        let mut process = PROCESS_INFORMATION::default();
        unsafe {
            CreateProcessAsUserW(
                Some(user.handle.0),
                PCWSTR(application.as_ptr()),
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED | CREATE_NO_WINDOW,
                Some(environment.raw()),
                PCWSTR(directory.as_ptr()),
                &startup,
                &mut process,
            )
        }
        .with_context(|| format!("failed to start {}", executable.display()))?;

        let process_handle = Arc::new(OwnedHandle::new(process.hProcess)?);
        let agent = Self {
            handle: Some(process_handle.clone()),
            id: process.dwProcessId,
        };

        if let Err(error) =
            unsafe { AssignProcessToJobObject(job.handle().raw(), process_handle.raw()) }
        {
            return Err(error).context("failed to assign Agent to its Job Object");
        }

        let thread_handle = OwnedHandle::new(process.hThread)?;
        if unsafe { ResumeThread(thread_handle.raw()) } == u32::MAX {
            return Err(std::io::Error::last_os_error()).context("failed to resume Agent process");
        }

        Ok(agent)
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub async fn wait_exit(&self) -> Result<u32> {
        if let Some(handle) = self.handle.clone() {
            let (sender, receiver) = oneshot::channel::<Result<u32, windows::core::Error>>();

            std::thread::spawn(move || {
                let wait_ret = unsafe { WaitForSingleObject(handle.raw(), INFINITE) };
                if wait_ret != WAIT_OBJECT_0 {
                    let _ = sender.send(Err(windows::core::Error::from_thread()));

                    return;
                }

                let mut exit_code: u32 = 0;
                unsafe {
                    if GetExitCodeProcess(handle.raw(), &mut exit_code).is_err() {
                        exit_code = 1;
                    }
                }

                let _ = sender.send(Ok(exit_code));
            });

            Ok(receiver.await??)
        } else {
            Ok(0)
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            unsafe {
                let _ = TerminateProcess(handle.raw(), 0);
            }
        }
    }
}

static ID: LazyLock<AtomicUsize> = LazyLock::new(|| AtomicUsize::new(0));

pub struct IncrementId;

impl IncrementId {
    fn get() -> usize {
        ID.fetch_add(1, Ordering::Relaxed)
    }
}
