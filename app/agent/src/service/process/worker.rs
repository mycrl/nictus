use std::path::Path;

use anyhow::Result;
use nictus_agent::config::Config;

use crate::process::{IncrementId, Job, Process, UserToken};

/// One worker process created inside an interactive Windows Session.
pub struct WorkerProcess(Process);

impl WorkerProcess {
    pub fn create(config: &Config, user: &UserToken, job: &Job) -> Result<Self> {
        let command = Self::command_line(config);

        Ok(Self(Process::create(
            job,
            user,
            &config.agent_worker_executable,
            &command,
            "winsta0\\default",
        )?))
    }

    pub async fn wait_exit(&self) -> Result<u32> {
        self.0.wait_exit().await
    }

    pub fn id(&self) -> u32 {
        self.0.id()
    }

    fn command_line(config: &Config) -> String {
        let mut command = CommandLine::new(&config.agent_worker_executable);

        command.option("id", IncrementId::get());
        command.option("name", &config.name);
        command.option("log-output", "eventlog");
        command.option("log-filter", "info");
        command.option("broker-url", config.broker.url.as_str());

        if let Some(certificate) = &config.broker.ca_certificate {
            command.option("broker-ca-certificate", certificate.display());
        }

        command.option(
            "broker-heartbeat-interval",
            config.broker.heartbeat_interval,
        );

        command.option(
            "broker-reconnect-interval",
            config.broker.reconnect_interval,
        );

        command.option("graphics-adapter", &config.graphics.adapter);

        if let Some(monitor) = &config.capture.monitor {
            command.option("capture-monitor", monitor);
        }

        command.option("capture-cursor", config.capture.cursor);
        command.option("capture-draw-border", config.capture.draw_border);
        command.option(
            "capture-resolutions",
            config
                .capture
                .resolutions
                .iter()
                .map(|resolution| format!("{}x{}", resolution.width, resolution.height))
                .collect::<Vec<_>>()
                .join(","),
        );

        command.option(
            "capture-frame-rates",
            config
                .capture
                .frame_rates
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(","),
        );

        command.option("audio", config.audio.enabled);

        if let Some(device) = &config.audio.device {
            command.option("audio-device", device);
        }

        command.option("input", config.input.enabled);
        command.option(
            "stream-ice-candidate-pool-size",
            config.streaming.ice_candidate_pool_size,
        );

        command.option(
            "stream-codecs",
            config
                .streaming
                .codecs
                .iter()
                .map(|codec| {
                    let id = format!("{:?}", codec.id).to_ascii_lowercase();

                    match &codec.encoder {
                        Some(encoder) => format!("{id}={encoder}"),
                        None => id,
                    }
                })
                .collect::<Vec<_>>()
                .join(","),
        );

        command.finish()
    }
}

struct CommandLine {
    parts: Vec<String>,
}

impl CommandLine {
    fn new(executable: &Path) -> Self {
        Self {
            parts: vec![Self::quote(&executable.to_string_lossy())],
        }
    }

    fn option(&mut self, name: &str, value: impl ToString) {
        self.parts.push(format!("--{name}"));
        self.parts.push(Self::quote(&value.to_string()));
    }

    fn finish(self) -> String {
        self.parts.join(" ")
    }

    fn quote(value: &str) -> String {
        if !value.is_empty()
            && !value
                .chars()
                .any(|character| matches!(character, ' ' | '\t' | '"'))
        {
            return value.to_owned();
        }

        let mut quoted = String::from("\"");
        let mut backslashes = 0;

        for character in value.chars() {
            match character {
                '\\' => backslashes += 1,
                '"' => {
                    quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                    quoted.push('"');

                    backslashes = 0;
                }
                _ => {
                    quoted.extend(std::iter::repeat_n('\\', backslashes));
                    quoted.push(character);

                    backslashes = 0;
                }
            }
        }

        quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
        quoted.push('"');

        quoted
    }
}
