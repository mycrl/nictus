mod broker;
mod command;
mod controller;
mod model;
mod session;
mod tui;
mod window;

use std::{fs::OpenOptions, path::PathBuf, str::FromStr, sync::Arc, time::Duration};

use anyhow::{Result, bail};
use clap::Parser;
use nictus_core::{Runtime, graphics::adapter::AdapterSelection};
use tokio::sync::mpsc::unbounded_channel;
use tracing_subscriber::EnvFilter;
use url::Url;
use winit::event_loop::EventLoop;

use crate::{
    controller::Controller,
    model::Model,
    window::{UserEvent, WindowApplication},
};

#[derive(Debug, Parser)]
#[command(
    name = "console",
    version,
    about = "Nictus native command-line console"
)]
struct Args {
    /// Broker base URL, for example `http://127.0.0.1:8080`.
    #[arg(
        long,
        value_parser = |value: &str| Url::parse(value),
        default_value = "http://localhost:8080"
    )]
    broker_url: Url,
    /// Optional PEM-encoded CA certificate used to verify a private broker.
    #[arg(long)]
    broker_ca_certificate: Option<PathBuf>,
    /// `auto`, `default`, or a case-insensitive adapter name substring.
    #[arg(
        long,
        value_parser = |value: &str| AdapterSelection::from_str(value),
        default_value = "auto"
    )]
    graphics_adapter: AdapterSelection,
    /// File receiving tracing logs while the TUI owns the terminal.
    #[arg(long, default_value = "nictus-console.log")]
    log_file: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&args.log_file)?;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(std::sync::Mutex::new(log_file))
        .init();

    let core_runtime = Runtime::new()?;
    let nictus =
        Arc::new(core_runtime.create_nictus_with_adapter_selection(args.graphics_adapter)?);
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let model = Arc::new(Model::new(args.broker_url.to_string()));
    let (actions_tx, actions_rx) = unbounded_channel();
    let tokio_runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .thread_name("nictus-console")
        .build()?;

    tokio_runtime.spawn(
        Controller::new(
            Arc::clone(&model),
            actions_rx,
            proxy,
            nictus,
            args.broker_url,
            args.broker_ca_certificate,
        )
        .run(),
    );

    let tui_model = Arc::clone(&model);
    let tui_handle = std::thread::Builder::new()
        .name("nictus-console-tui".to_owned())
        .spawn(move || tui::run(tui_model, actions_tx))?;
    let mut application = WindowApplication::new();
    let event_result = event_loop.run_app(&mut application);
    let tui_result = tui_handle.join();

    tokio_runtime.shutdown_timeout(Duration::from_secs(2));
    drop(core_runtime);
    event_result?;

    match tui_result {
        Ok(result) => result,
        Err(_) => bail!("console TUI thread panicked"),
    }
}
