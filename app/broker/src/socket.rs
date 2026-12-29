//! Axum WebSocket to Gateway transport adapter.
//!
//! One Axum socket is split into a reader and a writer task. Binary messages
//! preserve their WebSocket frame boundaries and enter or leave Gateway only as
//! opaque bytes. Ping and Pong frames stay inside the WebSocket layer.

use std::{io, time::Duration};

use axum::extract::ws::{Message, WebSocket};
use futures_util::{
    SinkExt, StreamExt,
    future::{AbortHandle, Abortable},
};

use nictus_gateway::{Transport, async_trait};
use tokio::sync::{
    Mutex,
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};

/// Converts an upgraded Axum WebSocket into a framed Gateway transport.
///
/// The returned value owns both I/O tasks. Dropping it cancels those tasks,
/// while receiving a Close frame or an I/O error makes the Gateway input end.
pub(crate) fn accept(socket: WebSocket) -> WebSocketTransport {
    let (mut sender, mut receiver) = socket.split();
    let (input, input_receiver) = unbounded_channel();
    let (output, mut output_receiver) = unbounded_channel::<Vec<u8>>();
    let (read_task, read_registration) = AbortHandle::new_pair();
    let (write_task, write_registration) = AbortHandle::new_pair();

    tokio::spawn(async move {
        let _ = Abortable::new(
            async move {
                while let Some(message) = receiver.next().await {
                    match message {
                        Ok(Message::Binary(bytes)) => {
                            if !bytes.is_empty()
                                && input.send(TransportInput::Data(bytes.to_vec())).is_err()
                            {
                                break;
                            }
                        }
                        // Axum answers Ping frames automatically.
                        Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {}
                        Ok(Message::Close(_)) | Err(_) => break,
                        Ok(Message::Text(_)) => {}
                    }
                }

                let _ = input.send(TransportInput::Close);
            },
            read_registration,
        )
        .await;
    });

    tokio::spawn(async move {
        let _ = Abortable::new(
            async move {
                let mut ping = tokio::time::interval(Duration::from_secs(20));
                ping.tick().await;

                loop {
                    tokio::select! {
                        biased;
                        output = output_receiver.recv() => {
                            let Some(output) = output else {
                                break;
                            };

                            if sender.send(Message::Binary(output.into())).await.is_err() {
                                break;
                            }
                        }
                        _ = ping.tick() => {
                            if sender
                                .send(Message::Ping(b"nictus".as_slice().into()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            },
            write_registration,
        )
        .await;
    });

    WebSocketTransport {
        input: Mutex::new(input_receiver),
        output,
        read_task,
        write_task,
    }
}

/// Gateway-owned halves of one Axum WebSocket.
pub(crate) struct WebSocketTransport {
    /// Serializes Gateway reads and carries decoded binary messages.
    input: Mutex<UnboundedReceiver<TransportInput>>,
    /// Queues ordered binary messages for the WebSocket writer task.
    output: UnboundedSender<Vec<u8>>,
    /// Reader task cancelled when the Gateway drops this transport.
    read_task: AbortHandle,
    /// Writer task cancelled when the Gateway drops this transport.
    write_task: AbortHandle,
}

enum TransportInput {
    Data(Vec<u8>),
    Close,
}

impl Drop for WebSocketTransport {
    fn drop(&mut self) {
        self.read_task.abort();
        self.write_task.abort();
    }
}

#[async_trait]
impl Transport for WebSocketTransport {
    async fn receive(&self) -> io::Result<Option<Vec<u8>>> {
        let mut input = self.input.lock().await;

        match input.recv().await {
            Some(TransportInput::Data(data)) => Ok(Some(data)),
            Some(TransportInput::Close) | None => Ok(None),
        }
    }

    async fn send(&self, data: Vec<u8>) -> io::Result<()> {
        self.output
            .send(data)
            .map_err(|_| io::Error::other("WebSocket writer closed"))
    }
}
