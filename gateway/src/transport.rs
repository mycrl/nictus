//! Gateway-owned physical transport, yamux, and protorpc adaptation.

use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use futures_util::{
    StreamExt,
    future::{AbortHandle, Abortable},
};

use protorpc::{
    result::IoResult,
    routers::Routes,
    transport::{IOStream, Transport as RpcTransport},
};

use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::{
        mpsc::{Receiver, Sender, UnboundedSender, channel, unbounded_channel},
        watch,
    },
};

use tokio_yamux::{Config as YamuxConfig, Control, Session as YamuxSession};

/// Physical binary transport supplied by the application.
///
/// Each received item becomes a contiguous byte range in the gateway input
/// stream. Each item passed to [`Transport::send`] must be transmitted in call
/// order without splitting, dropping, or reordering it.
#[cfg(not(target_arch = "wasm32"))]
#[protorpc::async_trait]
pub trait Transport: Send + Sync + 'static {
    /// Receives the next binary frame, or `None` after EOF.
    async fn receive(&self) -> io::Result<Option<Vec<u8>>>;

    /// Sends one binary frame.
    async fn send(&self, data: Vec<u8>) -> io::Result<()>;
}

/// Physical binary transport supplied by the application.
///
/// WebAssembly transports run on the JavaScript event loop and therefore do
/// not require `Send`.
#[cfg(target_arch = "wasm32")]
#[protorpc::async_trait(?Send)]
pub trait Transport: 'static {
    /// Receives the next binary frame, or `None` after EOF.
    async fn receive(&self) -> io::Result<Option<Vec<u8>>>;

    /// Sends one binary frame.
    async fn send(&self, data: Vec<u8>) -> io::Result<()>;
}

/// Opaque protorpc transport returned by a gateway connection.
#[derive(Clone)]
pub struct AgentTransport {
    inner: Arc<dyn RpcTransport>,
}

impl AgentTransport {
    fn new<T>(transport: T) -> Self
    where
        T: RpcTransport + 'static,
    {
        Self {
            inner: Arc::new(transport),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[protorpc::async_trait]
impl RpcTransport for AgentTransport {
    async fn create_stream(&self, id: u128) -> IoResult<IOStream> {
        self.inner.create_stream(id).await
    }
}

#[cfg(target_arch = "wasm32")]
#[protorpc::async_trait(?Send)]
impl RpcTransport for AgentTransport {
    async fn create_stream(&self, id: u128) -> IoResult<IOStream> {
        self.inner.create_stream(id).await
    }
}

/// One gateway-owned yamux connection.
pub struct GatewayConnection {
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    routes: Arc<Routes>,
    transport: AgentTransport,
    driver: AbortHandle,
    done: watch::Receiver<bool>,
}

impl GatewayConnection {
    /// Starts a client-side yamux connection over one physical transport.
    ///
    /// This constructor must be called from an active Tokio runtime.
    pub fn client<T>(transport: T) -> io::Result<Self>
    where
        T: Transport,
    {
        Self::new(transport, false)
    }

    /// Starts a server-side yamux connection over one physical transport.
    ///
    /// This constructor must be called from an active Tokio runtime.
    pub fn server<T>(transport: T) -> io::Result<Self>
    where
        T: Transport,
    {
        Self::new(transport, true)
    }

    fn new<T>(transport: T, server: bool) -> io::Result<Self>
    where
        T: Transport,
    {
        let io = TransportIo::new(Arc::new(transport))?;
        let mut session = if server {
            YamuxSession::new_server(io, YamuxConfig::default())
        } else {
            YamuxSession::new_client(io, YamuxConfig::default())
        };

        let rpc = YamuxTransport::new(session.control());
        let routes = Arc::new(Routes::new());
        let driver_routes = routes.clone();
        let (driver, registration) = AbortHandle::new_pair();
        let (done, done_receiver) = watch::channel(false);

        spawn_task(async move {
            let _ = Abortable::new(
                async move {
                    while let Some(stream) = session.next().await {
                        let stream = match stream {
                            Ok(stream) => stream,
                            Err(error) => {
                                return Err(io::Error::other(error.to_string()));
                            }
                        };

                        driver_routes.add_stream(stream.into()).await;
                    }

                    Ok(())
                },
                registration,
            )
            .await;
            done.send_replace(true);
        });

        Ok(Self {
            routes,
            transport: AgentTransport::new(rpc),
            driver,
            done: done_receiver,
        })
    }

    /// Returns the opaque multiplexed transport used by gateway services.
    pub fn transport(&self) -> AgentTransport {
        self.transport.clone()
    }

    /// Returns the internal route table used by gateway service modules.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn routes(&self) -> Arc<Routes> {
        self.routes.clone()
    }

    /// Stops the yamux driver and all transport pump tasks.
    pub fn close(&self) {
        self.driver.abort();
    }

    /// Waits until the yamux driver stops or the connection is closed.
    pub async fn closed(&self) {
        let mut done = self.done.clone();

        if *done.borrow() {
            return;
        }

        while done.changed().await.is_ok() {
            if *done.borrow() {
                return;
            }
        }
    }
}

impl Drop for GatewayConnection {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

#[derive(Clone)]
struct YamuxTransport {
    control: Control,
}

impl YamuxTransport {
    fn new(control: Control) -> Self {
        Self { control }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[protorpc::async_trait]
impl RpcTransport for YamuxTransport {
    async fn create_stream(&self, _id: u128) -> IoResult<IOStream> {
        let stream = self
            .control
            .clone()
            .open_stream()
            .await
            .map_err(|error| io::Error::other(error.to_string()))?;

        Ok(stream.into())
    }
}

#[cfg(target_arch = "wasm32")]
#[protorpc::async_trait(?Send)]
impl RpcTransport for YamuxTransport {
    async fn create_stream(&self, _id: u128) -> IoResult<IOStream> {
        let stream = self
            .control
            .clone()
            .open_stream()
            .await
            .map_err(|error| io::Error::other(error.to_string()))?;

        Ok(stream.into())
    }
}

struct TransportIo {
    input: Receiver<Vec<u8>>,
    output: UnboundedSender<Vec<u8>>,
    buffer: Vec<u8>,
    offset: usize,
    read_task: AbortHandle,
    write_task: AbortHandle,
}

impl TransportIo {
    fn new<T>(transport: Arc<T>) -> io::Result<Self>
    where
        T: Transport,
    {
        let (input, input_receiver) = channel(64);
        let (output, mut output_receiver) = unbounded_channel::<Vec<u8>>();
        let (read_task, read_registration) = AbortHandle::new_pair();
        let (write_task, write_registration) = AbortHandle::new_pair();
        let read_transport = transport.clone();
        let write_transport = transport;

        spawn_task(async move {
            let _ = Abortable::new(pump_input(read_transport, input), read_registration).await;
        });

        spawn_task(async move {
            let _ = Abortable::new(
                async move {
                    while let Some(data) = output_receiver.recv().await {
                        write_transport.send(data).await?;
                    }

                    Ok::<(), io::Error>(())
                },
                write_registration,
            )
            .await;
        });

        Ok(Self {
            input: input_receiver,
            output,
            buffer: Vec::new(),
            offset: 0,
            read_task,
            write_task,
        })
    }
}

impl Drop for TransportIo {
    fn drop(&mut self) {
        self.read_task.abort();
        self.write_task.abort();
    }
}

impl AsyncRead for TransportIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.offset < self.buffer.len() {
            let count = (self.buffer.len() - self.offset).min(buffer.remaining());
            buffer.put_slice(&self.buffer[self.offset..self.offset + count]);
            self.offset += count;

            return Poll::Ready(Ok(()));
        }

        match self.input.poll_recv(context) {
            Poll::Ready(Some(data)) => {
                self.buffer = data;
                self.offset = 0;

                self.poll_read(context, buffer)
            }
            Poll::Ready(None) => Poll::Ready(Ok(())),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl AsyncWrite for TransportIo {
    fn poll_write(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.output
            .send(data.to_vec())
            .map_err(|_| io::Error::other("gateway transport writer closed"))?;

        Poll::Ready(Ok(data.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

async fn pump_input<T>(transport: Arc<T>, output: Sender<Vec<u8>>) -> io::Result<()>
where
    T: Transport,
{
    while let Some(data) = transport.receive().await? {
        if data.is_empty() {
            continue;
        }

        if output.send(data).await.is_err() {
            return Ok(());
        }
    }

    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_task<F>(future: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    tokio::spawn(future);
}

#[cfg(target_arch = "wasm32")]
fn spawn_task<F>(future: F)
where
    F: std::future::Future<Output = ()> + 'static,
{
    wasm_bindgen_futures::spawn_local(future);
}
