//! Broker-owned WebSocket transport for gateway connections.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::Result;
use axum::{
    extract::WebSocketUpgrade,
    routing::{MethodRouter, get},
};

use futures_util::{StreamExt, stream::FuturesUnordered};
use nictus_gateway::{
    GatewayConnection,
    broker::{Service, serve_agent_control, serve_console_control},
};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::socket::{self, WebSocketTransport};

static NEXT_CONSOLE_ID: AtomicU64 = AtomicU64::new(1);

struct WebSocketConnections {
    output: UnboundedSender<WebSocketTransport>,
    input: Option<UnboundedReceiver<WebSocketTransport>>,
}

impl WebSocketConnections {
    fn new() -> Self {
        let (output, input) = unbounded_channel();

        Self {
            output,
            input: Some(input),
        }
    }

    fn handler(&self) -> MethodRouter {
        let output = self.output.clone();

        get(move |upgrade: WebSocketUpgrade| {
            let output = output.clone();

            async move {
                upgrade.on_upgrade(move |socket| async move {
                    let io = socket::accept(socket).await;
                    let _ = output.send(io);
                })
            }
        })
    }

    fn take(&mut self) -> UnboundedReceiver<WebSocketTransport> {
        self.input
            .take()
            .expect("router transport may only be run once")
    }
}

/// Broker-owned HTTP and WebSocket server.
pub struct GatewayBroker<S> {
    router: axum::Router,
    service: Arc<S>,
    console: WebSocketConnections,
    agents: WebSocketConnections,
}

impl<S> GatewayBroker<S>
where
    S: Service,
{
    /// Creates the HTTP router around one gateway service.
    pub fn new(service: S) -> Self {
        let service = Arc::new(service);
        let console = WebSocketConnections::new();
        let agents = WebSocketConnections::new();
        let router = axum::Router::new()
            .route("/console/stream", console.handler())
            .route("/agent/stream", agents.handler());

        Self {
            router,
            service,
            console,
            agents,
        }
    }

    /// Returns the HTTP and WebSocket router.
    pub fn create_router(&self) -> axum::Router {
        self.router.clone()
    }

    /// Runs connection management and gateway maintenance.
    pub async fn run(mut self) -> Result<()> {
        let maintenance = {
            let service = self.service.clone();

            tokio::spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));

                loop {
                    interval.tick().await;
                    service.maintain();
                }
            })
        };

        let connections = ConnectionManager {
            service: self.service,
            agent_connections: self.agents.take(),
            console_connections: self.console.take(),
            tasks: FuturesUnordered::new(),
        };

        connections.run().await;
        maintenance.abort();

        Ok(())
    }
}

struct ConnectionManager<S> {
    service: Arc<S>,
    agent_connections: UnboundedReceiver<WebSocketTransport>,
    console_connections: UnboundedReceiver<WebSocketTransport>,
    tasks: FuturesUnordered<Pin<Box<dyn Future<Output = ()>>>>,
}

impl<S> ConnectionManager<S>
where
    S: Service,
{
    async fn run(self) {
        let Self {
            service,
            mut agent_connections,
            mut console_connections,
            mut tasks,
        } = self;

        loop {
            tokio::select! {
                io = agent_connections.recv() => {
                    let Some(io) = io else {
                        return;
                    };

                    let service = service.clone();
                    tasks.push(Box::pin(async move {
                        if let Err(error) = serve_agent(io, service).await {
                            tracing::debug!(%error, "agent WebSocket connection stopped");
                        }
                    }));
                }
                io = console_connections.recv() => {
                    let Some(io) = io else {
                        return;
                    };

                    let service = service.clone();
                    tasks.push(Box::pin(async move {
                        if let Err(error) = serve_console(io, service).await {
                            tracing::debug!(%error, "console WebSocket connection stopped");
                        }
                    }));
                }
                _ = tasks.next(), if !tasks.is_empty() => {}
            }
        }
    }
}

async fn serve_agent<S>(io: WebSocketTransport, service: Arc<S>) -> Result<()>
where
    S: Service,
{
    let connection = Arc::new(GatewayConnection::server(io)?);
    let registered = Arc::new(Mutex::new(None::<String>));
    let mut service_task = Box::pin(serve_agent_control(
        &connection,
        service.clone(),
        registered.clone(),
    ));

    tokio::select! {
        _ = &mut service_task => {}
        _ = connection.closed() => {}
    }

    connection.close();

    let agent = registered
        .lock()
        .expect("registered agent lock poisoned")
        .take();

    if let Some(agent) = agent {
        service.detach_agent(&agent).await;
    }

    Ok(())
}

async fn serve_console<S>(io: WebSocketTransport, service: Arc<S>) -> Result<()>
where
    S: Service,
{
    let connection = Arc::new(GatewayConnection::server(io)?);
    let console_id = NEXT_CONSOLE_ID.fetch_add(1, Ordering::Relaxed);
    let mut service_task = Box::pin(serve_console_control(
        &connection,
        service.clone(),
        console_id,
    ));

    tokio::select! {
        _ = &mut service_task => {}
        _ = connection.closed() => {}
    }

    connection.close();
    service.detach_console(console_id).await;

    Ok(())
}
