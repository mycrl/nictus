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
    async_trait,
    result::IoResult,
    routers::Routes,
    transport::{IOStream, Transport as RpcTransport},
};

use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::{
        mpsc::{Receiver, UnboundedSender, channel, unbounded_channel},
        watch,
    },
};

use tokio_yamux::{Config as YamuxConfig, Control, Session as YamuxSession};

/// Physical binary transport supplied by the application.
///
/// Each received item becomes a contiguous byte range in the gateway input
/// stream. Each item passed to [`Transport::send`] must be transmitted in call
/// order without splitting, dropping, or reordering it.
#[cfg_attr(target_family = "wasm", async_trait(?Send))]
#[cfg_attr(not(target_family = "wasm"), async_trait)]
pub trait Transport: Send + Sync + 'static {
    /// Receives the next binary frame, or `None` after EOF.
    async fn receive(&self) -> io::Result<Option<Vec<u8>>>;

    /// Sends one binary frame.
    async fn send(&self, data: Vec<u8>) -> io::Result<()>;
}

/// One gateway-owned yamux connection.
pub struct Endpoint {
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    routes: Arc<Routes>,
    transport: YamuxTransport,
    driver: AbortHandle,
    done: watch::Receiver<bool>,
}

impl Endpoint {
    /// Starts a client-side yamux connection over one physical transport.
    ///
    /// This constructor must be called from an active Tokio runtime.
    pub fn client<T>(transport: T) -> Self
    where
        T: Transport,
    {
        Self::new(transport, false)
    }

    /// Starts a server-side yamux connection over one physical transport.
    ///
    /// This constructor must be called from an active Tokio runtime.
    pub fn server<T>(transport: T) -> Self
    where
        T: Transport,
    {
        Self::new(transport, true)
    }

    fn new<T>(transport: T, server: bool) -> Self
    where
        T: Transport,
    {
        let stream = TransportStream::new(Arc::new(transport));
        let mut session = if server {
            YamuxSession::new_server(stream, YamuxConfig::default())
        } else {
            YamuxSession::new_client(stream, YamuxConfig::default())
        };

        let transport = YamuxTransport::new(session.control());
        let routes = Arc::new(Routes::new());
        let driver_routes = routes.clone();
        let (driver, registration) = AbortHandle::new_pair();
        let (done, done_receiver) = watch::channel(false);

        crate::spawn(async move {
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

        Self {
            routes,
            transport,
            driver,
            done: done_receiver,
        }
    }

    /// Returns the opaque multiplexed transport used by gateway services.
    pub fn transport(&self) -> YamuxTransport {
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

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

/// Yamux-backed protorpc transport.
#[derive(Clone)]
pub struct YamuxTransport {
    control: Control,
}

impl YamuxTransport {
    fn new(control: Control) -> Self {
        Self { control }
    }
}

#[cfg_attr(target_family = "wasm", async_trait(?Send))]
#[cfg_attr(not(target_family = "wasm"), async_trait)]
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

struct TransportStream {
    input: Receiver<Vec<u8>>,
    output: UnboundedSender<Vec<u8>>,
    buffer: Vec<u8>,
    offset: usize,
    read_task: AbortHandle,
    write_task: AbortHandle,
}

impl TransportStream {
    fn new<T>(transport: Arc<T>) -> Self
    where
        T: Transport,
    {
        let (input, input_receiver) = channel(64);
        let (output, mut output_receiver) = unbounded_channel::<Vec<u8>>();
        let (read_task, read_registration) = AbortHandle::new_pair();
        let (write_task, write_registration) = AbortHandle::new_pair();
        let read_transport = transport.clone();
        let write_transport = transport;

        crate::spawn(async move {
            let _ = Abortable::new(
                async move {
                    while let Some(data) = read_transport.receive().await? {
                        if !data.is_empty() && input.send(data).await.is_err() {
                            return Ok(());
                        }
                    }

                    Ok::<(), io::Error>(())
                },
                read_registration,
            )
            .await;
        });

        crate::spawn(async move {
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

        Self {
            input: input_receiver,
            output,
            buffer: Vec::new(),
            offset: 0,
            read_task,
            write_task,
        }
    }
}

impl Drop for TransportStream {
    fn drop(&mut self) {
        self.read_task.abort();
        self.write_task.abort();
    }
}

impl AsyncRead for TransportStream {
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

impl AsyncWrite for TransportStream {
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
