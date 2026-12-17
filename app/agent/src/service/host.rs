use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use clap::Parser;
use nictus_agent::config::Config;
use tokio::{
    runtime::Builder,
    sync::mpsc::{self, UnboundedReceiver, UnboundedSender},
};

use tracing_layer_win_eventlog::EventLogLayer;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use windows_service::{
    service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType, SessionChangeReason,
    },
    service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle},
};

use crate::{
    process::{Job, SessionCatalog},
    session::SessionWorker,
};

pub const SERVICE_NAME: &str = "NictusAgentService";

#[derive(Debug, Parser)]
#[command(name = "agent-service", version)]
struct ServiceArguments {
    /// Path to the agent.toml file owned by the service.
    #[arg(long, value_name = "PATH")]
    config: PathBuf,
}

enum ServiceCommand {
    StartSession(u32),
    StopSession(u32),
    Stop,
}

/// Runs the Windows service until the Service Control Manager stops it.
pub fn run() -> Result<()> {
    let (command_sender, command_receiver) = mpsc::unbounded_channel();

    let handler_commands = command_sender.clone();
    let status = ServiceStatusReporter::new(service_control_handler::register(
        SERVICE_NAME,
        move |control| handle_control(control, &handler_commands),
    )?);

    status.start_pending()?;
    initialize_logging();

    let result = (|| {
        let arguments = parse_arguments(std::env::args_os())?;
        let config = Config::load(arguments.config)?;
        let job = Arc::new(Job::create()?);
        let runtime = Builder::new_multi_thread()
            .enable_all()
            .build()
            .context("failed to create service runtime")?;

        runtime.block_on(ServiceHost::new(config, job).run(command_receiver, status))
    })();

    if let Err(error) = &result {
        tracing::error!(%error, "agent service failed");

        let _ = status.stopped(1);
    }

    result
}

fn initialize_logging() {
    if let Ok(layer) = EventLogLayer::new(SERVICE_NAME) {
        let _ = tracing_subscriber::registry().with(layer).try_init();
    }
}

fn parse_arguments(
    arguments: impl IntoIterator<Item = std::ffi::OsString>,
) -> Result<ServiceArguments> {
    Ok(ServiceArguments::try_parse_from(arguments)?)
}

fn handle_control(
    control: ServiceControl,
    commands: &UnboundedSender<ServiceCommand>,
) -> ServiceControlHandlerResult {
    match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = commands.send(ServiceCommand::Stop);

            ServiceControlHandlerResult::NoError
        }
        ServiceControl::SessionChange(change) => {
            match change.reason {
                SessionChangeReason::SessionLogon
                | SessionChangeReason::SessionUnlock
                | SessionChangeReason::ConsoleConnect
                | SessionChangeReason::RemoteConnect => {
                    let _ =
                        commands.send(ServiceCommand::StartSession(change.notification.session_id));
                }
                SessionChangeReason::SessionLogoff
                | SessionChangeReason::SessionLock
                | SessionChangeReason::ConsoleDisconnect
                | SessionChangeReason::RemoteDisconnect
                | SessionChangeReason::SessionTerminate => {
                    let _ =
                        commands.send(ServiceCommand::StopSession(change.notification.session_id));
                }
                _ => {}
            }

            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    }
}

struct ServiceHost {
    config: Arc<Config>,
    job: Arc<Job>,
    sessions: HashMap<u32, SessionWorker>,
}

impl ServiceHost {
    fn new(config: Arc<Config>, job: Arc<Job>) -> Self {
        Self {
            config,
            job,
            sessions: HashMap::new(),
        }
    }

    async fn run(
        &mut self,
        mut commands: UnboundedReceiver<ServiceCommand>,
        status: ServiceStatusReporter,
    ) -> Result<()> {
        status.running()?;

        match SessionCatalog::active_ids() {
            Ok(sessions) => {
                for session_id in sessions {
                    self.start_session(session_id);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "failed to enumerate active Sessions");
            }
        }

        let mut exit_code = 0;
        while let Some(command) = commands.recv().await {
            match command {
                ServiceCommand::StartSession(session_id) => self.start_session(session_id),
                ServiceCommand::StopSession(session_id) => self.stop_session(session_id).await,
                ServiceCommand::Stop => break,
            }
        }

        if let Err(error) = status.stop_pending() {
            tracing::warn!(%error, "failed to report service stop progress");

            exit_code = 1;
        }

        self.stop_all().await;
        status.stopped(exit_code)?;

        Ok(())
    }

    fn start_session(&mut self, session_id: u32) {
        if self.sessions.contains_key(&session_id) {
            return;
        }

        tracing::info!(session_id, "starting Session worker supervisor");

        self.sessions.insert(
            session_id,
            SessionWorker::spawn(session_id, self.config.clone(), self.job.clone()),
        );
    }

    async fn stop_session(&mut self, session_id: u32) {
        if let Some(worker) = self.sessions.remove(&session_id) {
            tracing::info!(session_id, "stopping Session worker supervisor");

            worker.stop().await;
        }
    }

    async fn stop_all(&mut self) {
        for worker in std::mem::take(&mut self.sessions).into_values() {
            worker.stop().await;
        }
    }
}

#[derive(Clone, Copy)]
struct ServiceStatusReporter(ServiceStatusHandle);

impl ServiceStatusReporter {
    fn new(handle: ServiceStatusHandle) -> Self {
        Self(handle)
    }

    fn start_pending(&self) -> windows_service::Result<()> {
        self.report(
            ServiceState::StartPending,
            ServiceControlAccept::empty(),
            0,
            Duration::from_secs(10),
        )
    }

    fn running(&self) -> windows_service::Result<()> {
        self.report(
            ServiceState::Running,
            ServiceControlAccept::STOP
                | ServiceControlAccept::SHUTDOWN
                | ServiceControlAccept::SESSION_CHANGE,
            0,
            Duration::default(),
        )
    }

    fn stop_pending(&self) -> windows_service::Result<()> {
        self.report(
            ServiceState::StopPending,
            ServiceControlAccept::empty(),
            1,
            Duration::from_secs(30),
        )
    }

    fn stopped(&self, exit_code: u32) -> windows_service::Result<()> {
        self.report(
            ServiceState::Stopped,
            ServiceControlAccept::empty(),
            exit_code,
            Duration::default(),
        )
    }

    fn report(
        &self,
        state: ServiceState,
        controls_accepted: ServiceControlAccept,
        exit_code: u32,
        wait_hint: Duration,
    ) -> windows_service::Result<()> {
        self.0.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted,
            exit_code: ServiceExitCode::Win32(exit_code),
            checkpoint: 0,
            wait_hint,
            process_id: None,
        })
    }
}
