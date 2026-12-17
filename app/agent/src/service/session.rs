use std::{sync::Arc, time::Duration};

use nictus_agent::config::Config;
use tokio::{sync::oneshot, task::JoinHandle, time::sleep};

use crate::process::{Job, UserToken, WorkerProcess};

const WORKER_RESTART_INTERVAL: Duration = Duration::from_secs(3);

/// Supervises the long-running worker owned by one interactive Windows Session.
pub struct SessionWorker {
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl SessionWorker {
    pub fn spawn(session_id: u32, config: Arc<Config>, job: Arc<Job>) -> Self {
        let (stop, stop_signal) = oneshot::channel();
        let task = tokio::spawn(Self::run(session_id, config, job, stop_signal));

        Self {
            stop: Some(stop),
            task,
        }
    }

    async fn run(
        session_id: u32,
        config: Arc<Config>,
        job: Arc<Job>,
        mut stop: oneshot::Receiver<()>,
    ) {
        loop {
            let worker = UserToken::for_session(session_id)
                .and_then(|user| WorkerProcess::create(&config, &user, &job));

            match worker {
                Ok(worker) => {
                    tracing::info!(session_id, process_id = worker.id(), "agent worker started");

                    let result = tokio::select! {
                        _ = &mut stop => return,
                        result = worker.wait_exit() => result,
                    };

                    match result {
                        Ok(exit_code) => {
                            tracing::warn!(
                                session_id,
                                exit_code,
                                "agent worker exited; restarting"
                            );
                        }
                        Err(error) => {
                            tracing::warn!(
                                session_id,
                                %error,
                                "failed to observe agent worker exit; restarting"
                            );
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        session_id,
                        %error,
                        "failed to start agent worker; retrying"
                    );
                }
            }

            tokio::select! {
                _ = &mut stop => return,
                _ = sleep(WORKER_RESTART_INTERVAL) => {}
            }
        }
    }

    pub async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }

        let _ = self.task.await;
    }
}
