//! Agent-owned WebSocket transport.

use std::io;

use anyhow::{Context as AnyhowContext, Result};
use futures_util::{SinkExt, StreamExt};
use gateway::Transport;
use tokio::sync::{
    Mutex,
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

pub(crate) async fn connect(url: &str) -> Result<WebSocketTransport> {
    let (socket, _) = connect_async(url)
        .await
        .with_context(|| format!("failed to connect to {url}"))?;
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

    Ok(WebSocketTransport {
        input: Mutex::new(input_receiver),
        output,
    })
}

pub(crate) struct WebSocketTransport {
    input: Mutex<UnboundedReceiver<TransportInput>>,
    output: UnboundedSender<Vec<u8>>,
}

enum TransportInput {
    Data(Vec<u8>),
    Close,
}

#[gateway::async_trait]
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
