use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::windows::named_pipe::NamedPipeServer,
    sync::{mpsc, oneshot, watch},
    time::timeout,
};

const PROTOCOL_VERSION: u32 = 1;
const MAX_FRAME_SIZE: u32 = 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const OUTGOING_QUEUE_CAPACITY: usize = 128;
const SESSION_QUEUE_CAPACITY: usize = 64;

/// Static capabilities reported by the game bridge.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeCapabilities {
    pub sender: bool,
    pub audio: bool,
    pub shared_texture: bool,
    pub shared_texture_api: String,
    pub video_codecs: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DescribeResult {
    role: String,
    plugin_version: String,
    protocol_version: u32,
    capabilities: BridgeCapabilities,
}

/// Cloneable owner of one connected game bridge.
#[derive(Clone)]
pub struct BridgeClient {
    inner: Arc<BridgeInner>,
}

struct BridgeInner {
    write: mpsc::Sender<Value>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<std::result::Result<Value, String>>>>,
    sessions: Mutex<HashMap<String, mpsc::Sender<Value>>>,
    closed: AtomicBool,
    closed_tx: watch::Sender<bool>,
    capabilities: BridgeCapabilities,
}

impl BridgeClient {
    /// Accepts the game connection, validates its handshake, and describes it.
    pub async fn accept(mut server: NamedPipeServer, token: &str) -> Result<Self> {
        server
            .connect()
            .await
            .context("failed while waiting for the game connection")?;

        let hello = timeout(REQUEST_TIMEOUT, read_message(&mut server))
            .await
            .context("timed out waiting for the game bridge handshake")??
            .context("the game bridge closed before completing its handshake")?;

        let hello_id = hello.get("id").cloned().unwrap_or(Value::Null);
        let method = hello.get("method").and_then(Value::as_str);
        let params = hello.get("params").and_then(Value::as_object);
        let valid_hello = method == Some("bridge.hello")
            && params.is_some_and(|params| {
                params.get("role").and_then(Value::as_str) == Some("unrealGame")
                    && params
                        .get("protocolVersion")
                        .and_then(Value::as_u64)
                        .is_some_and(|version| version == u64::from(PROTOCOL_VERSION))
                    && params
                        .get("token")
                        .and_then(Value::as_str)
                        .is_some_and(|candidate| secure_equals(candidate, token))
            });

        if !valid_hello {
            write_jsonrpc_error(
                &mut server,
                hello_id,
                -32001,
                "bridge authentication or protocol negotiation failed",
            )
            .await?;

            bail!("the game bridge failed authentication or protocol negotiation");
        }

        write_jsonrpc_result(&mut server, hello.clone(), json!({ "accepted": true })).await?;

        let describe_id = 1u64;
        write_message(
            &mut server,
            &json!({
                "jsonrpc": "2.0",
                "id": describe_id,
                "method": "bridge.describe",
                "params": {}
            }),
        )
        .await?;

        let describe = loop {
            let message = timeout(REQUEST_TIMEOUT, read_message(&mut server))
                .await
                .context("timed out waiting for bridge.describe")??
                .context("the game bridge closed before describing itself")?;

            if message.get("method").is_none()
                && message.get("id").and_then(Value::as_u64) == Some(describe_id)
            {
                break response_result(message).map_err(anyhow::Error::msg)?;
            }

            if let Some(method) = message.get("method").and_then(Value::as_str) {
                tracing::debug!(%method, "ignoring game bridge message during description");
            }
        };

        let describe: DescribeResult = serde_json::from_value(describe)
            .context("the bridge returned an invalid description")?;
        if describe.role != "unrealGame" || describe.protocol_version != PROTOCOL_VERSION {
            bail!(
                "unsupported game bridge role or protocol: role={}, protocol={}",
                describe.role,
                describe.protocol_version
            );
        }
        if !describe.capabilities.sender {
            bail!("the game bridge does not provide a sender");
        }

        tracing::info!(
            plugin_version = %describe.plugin_version,
            protocol_version = describe.protocol_version,
            shared_texture_api = %describe.capabilities.shared_texture_api,
            "connected to the game bridge"
        );

        Ok(Self::start(server, describe.capabilities))
    }

    /// Returns the capabilities advertised by the game bridge.
    pub fn capabilities(&self) -> &BridgeCapabilities {
        &self.inner.capabilities
    }

    /// Sends one JSON-RPC request and waits for its response.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value> {
        if self.inner.closed.load(Ordering::Acquire) {
            bail!("the game bridge connection is closed");
        }

        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (response, receiver) = oneshot::channel();
        self.inner.pending.lock().insert(id, response);
        let _pending = PendingRequest {
            inner: self.inner.clone(),
            id,
        };

        if self
            .inner
            .write
            .send(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params
            }))
            .await
            .is_err()
        {
            self.inner.pending.lock().remove(&id);
            bail!("failed to write to the game bridge");
        }

        let response = timeout(REQUEST_TIMEOUT, receiver)
            .await
            .with_context(|| format!("timed out waiting for the game bridge response to {method}"))?
            .map_err(|_| anyhow!("the game bridge disconnected before responding to {method}"))?;

        response.map_err(|message| anyhow!("{message}"))
    }

    /// Registers a notification queue for one session before `session.open`.
    pub fn register_session(&self, session_id: &str) -> mpsc::Receiver<Value> {
        let (sender, receiver) = mpsc::channel(SESSION_QUEUE_CAPACITY);
        self.inner
            .sessions
            .lock()
            .insert(session_id.to_owned(), sender);
        receiver
    }

    /// Stops routing notifications for one closed session.
    pub fn unregister_session(&self, session_id: &str) {
        self.inner.sessions.lock().remove(session_id);
    }

    fn start(server: NamedPipeServer, capabilities: BridgeCapabilities) -> Self {
        let (mut reader, mut writer) = tokio::io::split(server);
        let (write_tx, mut write_rx) = mpsc::channel::<Value>(OUTGOING_QUEUE_CAPACITY);
        let (closed_tx, _) = watch::channel(false);

        let inner = Arc::new(BridgeInner {
            write: write_tx,
            next_id: AtomicU64::new(2),
            pending: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            closed_tx,
            capabilities,
        });

        let writer_inner = Arc::downgrade(&inner);
        let mut writer_closed = inner.closed_tx.subscribe();
        tokio::spawn(async move {
            loop {
                let message = tokio::select! {
                    biased;
                    _ = writer_closed.changed() => break,
                    message = write_rx.recv() => {
                        let Some(message) = message else {
                            break;
                        };

                        message
                    }
                };

                if let Err(error) = write_message(&mut writer, &message).await {
                    tracing::warn!(%error, "failed to write to the game bridge");
                    if let Some(inner) = writer_inner.upgrade() {
                        mark_closed(&inner);
                    }

                    return;
                }
            }
        });

        let reader_inner = Arc::downgrade(&inner);
        let mut reader_closed = inner.closed_tx.subscribe();
        tokio::spawn(async move {
            loop {
                let message = tokio::select! {
                    biased;
                    _ = reader_closed.changed() => break,
                    message = read_message(&mut reader) => message,
                };

                match message {
                    Ok(Some(message)) => {
                        let Some(inner) = reader_inner.upgrade() else {
                            break;
                        };

                        dispatch_message(&inner, message).await;
                    }
                    Ok(None) => {
                        tracing::info!("game bridge pipe closed");
                        break;
                    }
                    Err(error) => {
                        tracing::warn!(%error, "game bridge pipe read failed");
                        break;
                    }
                }
            }

            if let Some(inner) = reader_inner.upgrade() {
                mark_closed(&inner);
            }
        });

        Self { inner }
    }
}

struct PendingRequest {
    inner: Arc<BridgeInner>,
    id: u64,
}

impl Drop for PendingRequest {
    fn drop(&mut self) {
        self.inner.pending.lock().remove(&self.id);
    }
}

async fn dispatch_message(inner: &Arc<BridgeInner>, message: Value) {
    let id = message.get("id").cloned();
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned);

    if let Some(method) = method.as_deref() {
        if id.is_some() {
            let response = json!({
                "jsonrpc": "2.0",
                "id": id.unwrap_or(Value::Null),
                "error": {
                    "code": -32601,
                    "message": format!("unsupported bridge method '{method}'")
                }
            });
            if inner.write.send(response).await.is_err() {
                mark_closed(inner);
            }

            return;
        }

        let Some(session_id) = message
            .get("params")
            .and_then(|params| params.get("sessionId"))
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            tracing::warn!(%method, "game bridge notification is missing sessionId");
            return;
        };

        let sender = inner.sessions.lock().get(&session_id).cloned();
        let Some(sender) = sender else {
            tracing::debug!(%method, session_id, "dropping notification for an unknown session");
            return;
        };

        if sender.try_send(message).is_err() {
            inner.sessions.lock().remove(&session_id);
            tracing::warn!(
                %method,
                session_id,
                "game bridge session notification queue is full or closed"
            );
        }

        return;
    }

    let Some(id) = id.and_then(|id| id.as_u64()) else {
        tracing::warn!("game bridge sent a response without a numeric id");
        return;
    };
    let Some(sender) = inner.pending.lock().remove(&id) else {
        tracing::debug!(request_id = id, "ignoring late game bridge response");
        return;
    };

    let _ = sender.send(response_result(message));
}

fn mark_closed(inner: &BridgeInner) {
    if inner.closed.swap(true, Ordering::AcqRel) {
        return;
    }

    inner.closed_tx.send_replace(true);
    inner.pending.lock().clear();
    inner.sessions.lock().clear();
}

fn response_result(message: Value) -> std::result::Result<Value, String> {
    if let Some(error) = message.get("error") {
        let code = error.get("code").and_then(Value::as_i64).unwrap_or(-1);
        let text = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown bridge error");

        return Err(format!("game bridge RPC {code}: {text}"));
    }

    message
        .get("result")
        .cloned()
        .ok_or_else(|| "game bridge response is missing result".to_owned())
}

fn secure_equals(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }

    left.as_bytes()
        .iter()
        .zip(right.as_bytes())
        .fold(0u8, |difference, (left, right)| difference | (left ^ right))
        == 0
}

async fn read_message<R>(reader: &mut R) -> Result<Option<Value>>
where
    R: AsyncRead + Unpin,
{
    let mut header = [0u8; 4];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error).context("failed to read the bridge frame header"),
    }

    let size = u32::from_le_bytes(header);
    if size == 0 || size > MAX_FRAME_SIZE {
        bail!("invalid bridge frame size {size}");
    }

    let mut payload = vec![0u8; size as usize];
    reader
        .read_exact(&mut payload)
        .await
        .context("failed to read the bridge frame payload")?;

    serde_json::from_slice(&payload)
        .context("failed to decode a bridge JSON message")
        .map(Some)
}

async fn write_message<W>(writer: &mut W, message: &Value) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    let payload = serde_json::to_vec(message).context("failed to serialize a bridge message")?;
    if payload.is_empty() || payload.len() > MAX_FRAME_SIZE as usize {
        bail!("bridge message exceeds the frame size limit");
    }

    writer
        .write_all(&(payload.len() as u32).to_le_bytes())
        .await?;
    writer.write_all(&payload).await?;
    writer.flush().await?;

    Ok(())
}

async fn write_jsonrpc_result<W>(writer: &mut W, request: Value, result: Value) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    write_message(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "id": request.get("id").cloned().unwrap_or(Value::Null),
            "result": result
        }),
    )
    .await
}

async fn write_jsonrpc_error<W>(writer: &mut W, id: Value, code: i32, message: &str) -> Result<()>
where
    W: AsyncWrite + Unpin,
{
    write_message(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message
            }
        }),
    )
    .await
}
