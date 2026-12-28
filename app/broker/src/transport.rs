//! Broker-owned WebSocket routing for Gateway connections.
//!
//! Axum owns the HTTP upgrade boundary. Each accepted socket is converted to
//! an opaque Gateway transport and handed to the long-lived connection manager,
//! which owns that connection until its Endpoint closes.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::Result;
use axum::{
    extract::WebSocketUpgrade,
    routing::{MethodRouter, get},
};

use futures_util::{StreamExt, stream::FuturesUnordered};
use nictus_gateway::{Endpoint, broker};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::socket::{self, WebSocketTransport};

static NEXT_CONSOLE_ID: AtomicU64 = AtomicU64::new(1);

/// One collection of accepted WebSocket transports for a single endpoint role.
struct WebSocketConnections {
    output: UnboundedSender<WebSocketTransport>,
    input: Option<UnboundedReceiver<WebSocketTransport>>,
}

impl WebSocketConnections {
    /// Creates the handoff channel between Axum handlers and the connection loop.
    fn new() -> Self {
        let (output, input) = unbounded_channel();

        Self {
            output,
            input: Some(input),
        }
    }

    /// Builds the GET route that upgrades and enqueues one WebSocket.
    fn handler(&self) -> MethodRouter {
        let output = self.output.clone();

        get(move |upgrade: WebSocketUpgrade| {
            let output = output.clone();

            async move {
                upgrade.on_upgrade(move |socket| async move {
                    let io = socket::accept(socket);
                    let _ = output.send(io);
                })
            }
        })
    }

    /// Takes ownership of the receive side when [`GatewayBroker::run`] starts.
    fn take(&mut self) -> UnboundedReceiver<WebSocketTransport> {
        self.input
            .take()
            .expect("router transport may only be run once")
    }
}

/// Broker-owned Gateway router and connection manager.
///
/// [`create_router`](Self::create_router) exposes the WebSocket routes, while
/// [`run`](Self::run) must own the returned server and drive accepted
/// transports. The router can be cloned into Axum, but the manager runs once.
pub struct GatewayBroker<S> {
    router: axum::Router,
    service: Arc<S>,
    console: WebSocketConnections,
    agents: WebSocketConnections,
}

impl<S> GatewayBroker<S>
where
    S: broker::Service,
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
        let _ = maintenance.await;

        Ok(())
    }
}

/// Multiplexes all accepted sockets into independent Gateway Endpoint tasks.
struct ConnectionManager<S> {
    service: Arc<S>,
    agent_connections: UnboundedReceiver<WebSocketTransport>,
    console_connections: UnboundedReceiver<WebSocketTransport>,
    tasks: FuturesUnordered<Pin<Box<dyn Future<Output = ()>>>>,
}

impl<S> ConnectionManager<S>
where
    S: broker::Service,
{
    /// Accepts new transports and polls every active connection concurrently.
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
                    tasks.push(Box::pin(serve_agent_connection(io, service)));
                }
                io = console_connections.recv() => {
                    let Some(io) = io else {
                        return;
                    };

                    let service = service.clone();
                    tasks.push(Box::pin(serve_console_connection(io, service)));
                }
                _ = tasks.next(), if !tasks.is_empty() => {}
            }
        }
    }
}

async fn serve_agent_connection<S>(io: WebSocketTransport, service: Arc<S>)
where
    S: broker::Service,
{
    let connection = Endpoint::server(io);

    // Gateway removes the registered Agent when this Endpoint closes.
    broker::serve_agent_control(&connection, service).await;
}

async fn serve_console_connection<S>(io: WebSocketTransport, service: Arc<S>)
where
    S: broker::Service,
{
    let console_id = NEXT_CONSOLE_ID.fetch_add(1, Ordering::Relaxed);
    let connection = Endpoint::server(io);

    // Gateway runs control and session services and detaches the Console on exit.
    broker::serve_console(&connection, service, console_id).await;
}
