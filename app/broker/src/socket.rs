//! Axum WebSocket to gateway transport adapter.

use std::io;

use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use nictus_gateway::{Transport, async_trait};
use tokio::sync::{
    Mutex,
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};

pub(crate) async fn accept(socket: WebSocket) -> WebSocketTransport {
    let (mut sender, mut receiver) = socket.split();
    let (input, input_receiver) = unbounded_channel();
    let (output, mut output_receiver) = unbounded_channel::<Vec<u8>>();

    tokio::spawn(async move {
        while let Some(message) = receiver.next().await {
            let Ok(Message::Binary(bytes)) = message else {
                continue;
            };

            if bytes.is_empty() {
                continue;
            }

            if input.send(TransportInput::Data(bytes.to_vec())).is_err() {
                return;
            }
        }

        let _ = input.send(TransportInput::Close);
    });

    tokio::spawn(async move {
        while let Some(bytes) = output_receiver.recv().await {
            if sender.send(Message::Binary(bytes.into())).await.is_err() {
                return;
            }
        }
    });

    WebSocketTransport {
        input: Mutex::new(input_receiver),
        output,
    }
}

pub(crate) struct WebSocketTransport {
    input: Mutex<UnboundedReceiver<TransportInput>>,
    output: UnboundedSender<Vec<u8>>,
}

enum TransportInput {
    Data(Vec<u8>),
    Close,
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
