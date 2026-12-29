//! Local Named Pipe transport between the Agent and a bridge-aware game
//! process.
//!
//! The Agent creates a [`BridgeServer`] and accepts a connection from a child
//! process. The child side calls [`ChildBridgeServiceHandler::wait_from_master`],
//! which connects to the fixed named pipe and waits for the Agent to start a
//! media session. A successful startup sends the session's
//! [`MediaSessionConfig`] to the child and waits for an explicit result.
//!
//! After the handshake, both sides use the returned [`Channel`] to exchange
//! WebRTC: [`Message::Signal`] carries SDP and ICE data, while
//! [`Message::StateChange`] and [`Message::Error`] report the child session's
//! lifecycle and failures. Session startup itself is an internal control
//! exchange and is not exposed through [`Message`].
//!
//! Messages are serialized with JSON and carried over a single full-duplex byte
//! stream. Each message uses a four-byte big-endian payload length followed by
//! the JSON payload. Independent background tasks read and write the split
//! stream, while the private socket wrapper exposes channel-like `send` and
//! `recv` methods to the protocol state machine.

mod ffi;
pub mod protocol;

use std::{
    fmt::Display,
    io::{Error, ErrorKind, Result},
    os::windows::io::AsRawHandle,
    sync::Arc,
};

use async_trait::async_trait;
use bytes::{Buf, BufMut, BytesMut};
use parking_lot::Mutex as ParkingMutex;
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, split},
    net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions},
    sync::{
        Mutex as AsyncMutex,
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
        watch,
    },
};

pub use protocol::{
    IceCandidate, IceServer, MediaSessionConfig, MediaSessionState, RTCFieldTrial, RTCFieldTrials,
    RTCPlayoutDelayFieldTrial, SessionDescription, SessionDescriptionType, Signal, VideoCodec,
    VideoCodecId, VideoResolution, VideoStreamConfig,
};

use windows::Win32::{Foundation::HANDLE, System::Pipes::GetNamedPipeClientProcessId};

/// Fixed name shared by the pipe server and every bridge client.
///
/// The name is global within the named-pipe namespace. [`BridgeServer::new`]
/// creates the first instance with exclusive ownership, so two Agent processes
/// cannot listen on the same bridge at the same time.
const PIPE_NAME: &str = r"\\.\pipe\nictus-agent-bridge";

/// Queue of messages waiting for the transport task to serialize and write.
type MessageSender = UnboundedSender<InnerMessage>;

/// Queue of decoded messages waiting for the protocol caller to receive.
type MessageReceiver = UnboundedReceiver<InnerMessage>;

/// First transport failure observed by either background I/O task.
///
/// Keeping the concrete reason lets callers report why a pipe closed instead
/// of collapsing every read, write, framing, and peer-close failure into one
/// generic "socket is aborted" error.
type TransportFailure = Arc<ParkingMutex<Option<String>>>;

/// A protocol message exchanged between the supervisor and a child bridge.
///
/// Session startup uses private control messages before this type becomes
/// active. Once [`ChildBridgeService::start_to_channel`] or
/// [`ChildBridgeServiceHandler::wait_from_master`] succeeds, the connected
/// peers use this enum for signaling and session notifications over the same
/// socket.
#[derive(Debug, Deserialize, Serialize)]
pub enum Message {
    /// A WebRTC offer, answer, or ICE candidate produced by either peer.
    Signal(Signal),
    /// A media session lifecycle transition reported by either endpoint.
    StateChange(MediaSessionState),
    /// An asynchronous media or connection error reported by either endpoint.
    Error(String),
}

/// Control messages used internally by the bridge protocol.
#[derive(Debug, Deserialize, Serialize)]
enum InnerMessage {
    /// Requests that the child create a media session with the supplied
    /// configuration.
    Start(MediaSessionConfig),
    /// Reports whether the child created the requested media session. A failure
    /// is flattened to text because this message is sent over the JSON wire
    /// protocol rather than the handler's typed error.
    StartResult(std::result::Result<(), String>),
    /// A post-startup signaling or session-status message.
    Message(Message),
}

/// Bidirectional message endpoint backed by an asynchronous byte stream.
///
/// Constructing a socket transfers ownership of the byte stream to a background
/// task pair. One task reads frames for [`Socket::recv`] while the other writes
/// messages submitted through [`Socket::send`]. Both observe a shared close
/// signal, so an I/O failure in either direction stops the other task too. The
/// internal channels decouple protocol state from the I/O timing.
///
/// A successful [`Socket::send`] only means that a message was queued; it does
/// not mean that the peer received it or that the bytes reached the pipe. Once
/// the transport tasks stop, their channels close: later sends fail, and
/// pending or subsequent receives report [`ErrorKind::ConnectionAborted`] with
/// the first read, write, or framing error observed by either task.
struct Socket {
    /// Enqueues protocol messages for the transport task to write.
    sender: MessageSender,
    /// Serializes concurrent callers receiving decoded protocol messages.
    receiver: AsyncMutex<MessageReceiver>,
    /// First error that stopped either transport task.
    failure: TransportFailure,
}

impl<T> From<T> for Socket
where
    T: AsyncRead + AsyncWrite + Send + Unpin + Sized + 'static,
{
    /// Starts the transport task for an already connected asynchronous stream.
    ///
    /// The tasks own the read and write halves for the lifetime of the returned
    /// socket. The writer flushes and shuts its half down before exiting.
    fn from(socket: T) -> Self {
        let failure: TransportFailure = Default::default();
        let (mut reader, mut writer) = split(socket);

        let (input_sender, mut input_receiver) = unbounded_channel::<InnerMessage>();
        let (output_sender, output_receiver) = unbounded_channel::<InnerMessage>();
        let (closed_sender, mut read_closed) = watch::channel(false);

        let mut write_closed = closed_sender.subscribe();
        let reader_closed_sender = closed_sender.clone();

        let reader_failure = failure.clone();
        tokio::spawn(async move {
            let mut input_buffer = BytesMut::with_capacity(1024);

            loop {
                tokio::select! {
                    _ = read_closed.changed() => {
                        break;
                    }
                    result = Self::read_message(&mut input_buffer, &mut reader) => match result {
                        Ok(message) => {
                            if output_sender.send(message).is_err() {
                                break;
                            }
                        }
                        Err(error) => {
                            reader_failure
                                .lock()
                                .get_or_insert_with(|| error.to_string());

                            break;
                        }
                    },
                }
            }

            let _ = reader_closed_sender.send(true);
        });

        let writer_failure = failure.clone();
        tokio::spawn(async move {
            let mut output_buffer = BytesMut::with_capacity(1024);

            loop {
                tokio::select! {
                    _ = write_closed.changed() => {
                        break;
                    }
                    Some(message) = input_receiver.recv() => {
                        let payload = match serde_json::to_vec(&message) {
                            Ok(payload) => payload,
                            Err(error) => {
                                writer_failure
                                    .lock()
                                    .get_or_insert_with(|| error.to_string());

                                break;
                            }
                        };

                        let size = match u32::try_from(payload.len()) {
                            Ok(size) => size,
                            Err(error) => {
                                writer_failure
                                    .lock()
                                    .get_or_insert_with(|| error.to_string());

                                break;
                            }
                        };

                        output_buffer.put_u32(size);
                        output_buffer.put_slice(&payload);

                        if let Err(error) = writer.write_all(&output_buffer).await {
                            writer_failure
                                .lock()
                                .get_or_insert_with(|| error.to_string());

                            break;
                        }

                        output_buffer.clear();
                    }
                    else => {
                        break;
                    }
                }
            }

            let _ = closed_sender.send(true);
            let _ = writer.flush().await;
            let _ = writer.shutdown().await;
        });

        Self {
            sender: input_sender,
            receiver: AsyncMutex::new(output_receiver),
            failure,
        }
    }
}

impl Socket {
    /// Reads one length-prefixed JSON message from `socket`.
    ///
    /// `buffer` is retained between calls so a message split across several
    /// reads is reassembled before deserialization. The first four bytes are
    /// read as the big-endian payload length; a zero length or invalid JSON is
    /// reported as an error.
    async fn read_message<T>(buffer: &mut BytesMut, reader: &mut T) -> Result<InnerMessage>
    where
        T: AsyncRead + Unpin,
    {
        while buffer.len() < 4 {
            if reader.read_buf(buffer).await? == 0 {
                return Err(Error::new(
                    ErrorKind::UnexpectedEof,
                    "pipe closed before message length",
                ));
            }
        }

        let size = buffer.get_u32() as usize;
        if size == 0 {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "received a zero-sized message",
            ));
        }

        while buffer.len() < size {
            if reader.read_buf(buffer).await? == 0 {
                return Err(Error::new(
                    ErrorKind::UnexpectedEof,
                    "pipe closed inside message payload",
                ));
            }
        }

        serde_json::from_slice(&buffer.split_to(size)).map_err(Error::other)
    }

    /// Waits for the next message received from the peer.
    ///
    /// Calls are serialized by the receiver mutex so concurrent tasks cannot
    /// race for one message. An error indicates that the inbound channel was
    /// closed because a transport task stopped or the outbound receiver was
    /// dropped. The first concrete transport failure is included when one was
    /// recorded.
    async fn recv(&self) -> Result<InnerMessage> {
        let message = self.receiver.lock().await.recv().await;

        match message {
            Some(message) => Ok(message),
            None => Err(Error::new(
                ErrorKind::ConnectionAborted,
                self.failure
                    .lock()
                    .clone()
                    .unwrap_or_else(|| "socket is aborted".to_owned()),
            )),
        }
    }

    /// Queues a message for serialization and transmission to the peer.
    ///
    /// This method completes as soon as the message enters the outbound queue.
    /// It returns an error when the transport task has already exited, but does
    /// not wait for the peer to acknowledge the message.
    fn send(&self, message: InnerMessage) -> Result<()> {
        self.sender.send(message).map_err(Error::other)
    }
}

/// Protocol message channel shared after the session startup handshake.
///
/// The channel wraps the shared private socket in an [`Arc`], allowing the
/// child startup code and the local media session to retain the same
/// connection through separate ownership handles. Startup control messages are
/// rejected after the handshake; [`Message::Signal`], [`Message::StateChange`],
/// and [`Message::Error`] remain valid.
#[derive(Clone)]
pub struct Channel(Arc<Socket>);

impl Channel {
    /// Queues one post-startup protocol message for the peer.
    pub fn send(&self, message: Message) -> Result<()> {
        self.0.send(InnerMessage::Message(message))
    }

    /// Waits for the next post-startup protocol message.
    ///
    /// A startup control message is consumed and reported as
    /// [`ErrorKind::InvalidInput`], because it is only valid before the
    /// handshake completes. All [`Message`] variants are valid after startup,
    /// so callers must inspect the returned variant.
    pub async fn recv(&self) -> Result<Message> {
        let InnerMessage::Message(message) = self.0.recv().await? else {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "recv a invalid message",
            ));
        };

        Ok(message)
    }
}

/// Supervisor-side handle for one accepted child bridge connection.
///
/// The handle owns the startup socket and the identifier of the process on the
/// client end of the pipe. [`ChildBridgeService::start_to_channel`] consumes it
/// to perform the one-time session startup handshake.
pub struct ChildBridgeService {
    /// Windows process ID of the client end of the accepted pipe.
    pid: u32,
    /// Transport used first for the startup handshake and then for the channel.
    socket: Socket,
}

impl ChildBridgeService {
    /// Returns the Windows process identifier of the connected child process.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Starts a media session in the child and converts the connection into a
    /// post-startup [`Channel`].
    ///
    /// This sends a private start message containing `config`, waits for the
    /// child's private startup result, and propagates a reported setup failure
    /// as an I/O error. On success the returned [`Channel`] retains ownership
    /// of the connection for subsequent signals and session notifications.
    ///
    /// The call consumes `self`: the startup handshake is allowed only once,
    /// and failure leaves the connection unusable for another attempt.
    pub async fn start_to_channel(self, config: MediaSessionConfig) -> Result<Channel> {
        self.socket.send(InnerMessage::Start(config))?;

        let InnerMessage::StartResult(result) = self.socket.recv().await? else {
            return Err(Error::other("not recv result response"));
        };

        if let Err(error) = result {
            return Err(Error::other(error));
        }

        Ok(Channel(self.socket.into()))
    }
}

/// Named-pipe listener for bridge-aware game processes.
///
/// The server keeps one pipe instance available for the next child. Each call
/// to [`BridgeServer::accept`] creates the replacement instance before waiting
/// on the current one, allowing independent children to connect sequentially
/// without recreating the listener.
pub struct BridgeServer {
    /// Listener to accept on next. `None` is a temporary state while `accept`
    /// moves the current instance out and installs its replacement.
    server: Option<NamedPipeServer>,
}

impl BridgeServer {
    /// Creates the first named-pipe instance for the bridge.
    ///
    /// Because the instance is created with `first_pipe_instance`, this fails
    /// when another bridge server already owns the process-wide fixed pipe
    /// name.
    pub fn new() -> Result<Self> {
        Ok(Self {
            server: Some(
                ServerOptions::new()
                    .first_pipe_instance(true)
                    .create(PIPE_NAME)?,
            ),
        })
    }

    /// Waits for one child process to connect and returns its bridge handle.
    ///
    /// A replacement pipe instance is installed before waiting so the server is
    /// ready for the next child while this call is pending. The accepted
    /// client's process identifier is queried from Windows and stored on the
    /// returned [`ChildBridgeService`], allowing the Agent to correlate the
    /// pipe with the game process it launched.
    pub async fn accept(&mut self) -> Result<ChildBridgeService> {
        let client = self
            .server
            .replace(ServerOptions::new().create(PIPE_NAME)?)
            .expect("agent bridge listener inner server is none!");

        client.connect().await?;

        let mut pid: u32 = 0;
        unsafe {
            GetNamedPipeClientProcessId(HANDLE(client.as_raw_handle()), &mut pid)?;
        }

        Ok(ChildBridgeService {
            pid,
            socket: Socket::from(client),
        })
    }
}

/// Session entry point implemented by a bridge-aware child process.
///
/// The default [`ChildBridgeServiceHandler::wait_from_master`] implementation
/// handles the transport handshake. Implementors provide [`Self::start`] to
/// create the local media session and connect it to the supplied signaling
/// channel.
#[async_trait]
pub trait ChildBridgeServiceHandler {
    /// Error returned when the child cannot create or initialize its session.
    ///
    /// The bound lets the handshake serialize the failure for the supervisor
    /// without fixing a concrete error type in this protocol crate.
    type Error: Display;

    /// Creates the child's media session from `config`.
    ///
    /// `channel` remains connected to the supervisor. The implementation should
    /// retain or otherwise keep using it for as long as that session needs to
    /// exchange signals. Returning `Ok(())` tells the supervisor that startup
    /// succeeded; returning an error sends its displayed text back in the
    /// startup result.
    async fn start(
        &mut self,
        config: MediaSessionConfig,
        channel: Channel,
    ) -> std::result::Result<(), Self::Error>;

    /// Connects to the supervisor and performs the child side of startup.
    ///
    /// The first control message must be a private start request. This method
    /// invokes [`Self::start`] with its configuration, queues the success or
    /// failure startup result, and then returns. The [`Channel`] passed to
    /// [`Self::start`] remains the session's handle for later signaling and
    /// session notifications.
    async fn wait_from_master(&mut self) -> Result<()> {
        let socket: Arc<Socket> = Socket::from(ClientOptions::new().open(PIPE_NAME)?).into();

        let InnerMessage::Start(config) = socket.recv().await? else {
            return Err(Error::other("the first message not a start message"));
        };

        socket.send(InnerMessage::StartResult(
            self.start(config, Channel(socket.clone()))
                .await
                .map_err(|e| e.to_string()),
        ))?;

        Ok(())
    }
}
