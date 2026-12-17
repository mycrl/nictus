//! WebAssembly console gateway over a JavaScript-owned transport bridge.

use std::io;

use futures_util::StreamExt;
use js_sys::{Object, Reflect, Uint8Array};
use protorpc::{request::Request, result::RpcError};
use tokio::sync::{
    Mutex,
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};
use tokio_stream::wrappers::UnboundedReceiverStream;
use wasm_bindgen::{JsCast, JsValue, closure::Closure, prelude::*};
use wasm_bindgen_futures::spawn_local;
use web_sys::{CustomEvent, CustomEventInit, Event, EventTarget};

use crate::{
    AgentTransport,
    ConsoleSessionMessage,
    GatewayConnection,
    SessionBrokerMessage,
    SessionParams,
    Signal,
    proto,
    transport::Transport,
};

/// Console gateway client backed by yamux over a WebSocket byte bridge.
#[wasm_bindgen]
pub struct Gateway {
    client: proto::client::ConsoleControlClient<AgentTransport>,
    target: EventTarget,
    _connection: GatewayConnection,
    _listener: Closure<dyn FnMut(Event)>,
}

#[wasm_bindgen]
impl Gateway {
    /// Connects the gateway transport and starts console event discovery.
    ///
    /// `target` must dispatch binary `message` events, listen for binary
    /// `send` events, and dispatch `close` when the external transport ends.
    pub async fn new(target: EventTarget) -> Result<Self, JsValue> {
        let (input, input_receiver) = unbounded_channel();

        let listener = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if event.type_() == "close" {
                let _ = input.send(TransportInput::Close);

                return;
            }

            let Some(event) = event.dyn_ref::<CustomEvent>() else {
                return;
            };

            let Ok(bytes) = event.detail().dyn_into::<Uint8Array>() else {
                return;
            };

            let _ = input.send(TransportInput::Data(bytes.to_vec()));
        });

        target.add_event_listener_with_callback("message", listener.as_ref().unchecked_ref())?;
        target.add_event_listener_with_callback("close", listener.as_ref().unchecked_ref())?;

        let connection = GatewayConnection::client(ConsoleTransport {
            target: target.clone(),
            input: Mutex::new(input_receiver),
        })
        .map_err(js_error)?;
        let client = proto::client::ConsoleControlClient::with_transport(connection.transport());

        spawn_local(read_events(
            client
                .watch_events(Request::new(proto::Empty {}))
                .await
                .map_err(js_error)?
                .payload,
            target.clone(),
        ));

        Ok(Self {
            client,
            target,
            _connection: connection,
            _listener: listener,
        })
    }

    /// Opens one bidirectional session.
    ///
    /// `input` emits `signal` events containing JavaScript [`Signal`] values.
    /// An `close` event closes the console side of the session. The returned
    /// object contains `{ session, output }`; `output` emits `signal` and
    /// `close` events.
    pub async fn open_session(
        &self,
        params: JsValue,
        input: EventTarget,
    ) -> Result<JsValue, JsValue> {
        let params: SessionParams = serde_wasm_bindgen::from_value(params).map_err(js_error)?;

        let (outgoing, outgoing_receiver) = unbounded_channel();
        outgoing
            .send(Ok(proto::ConsoleSessionMessage::from(
                ConsoleSessionMessage::Open(params),
            )))
            .map_err(|_| JsValue::from_str("session request channel closed"))?;

        let (input_sender, mut input_receiver) = unbounded_channel();
        spawn_local(async move {
            while let Some(message) = input_receiver.recv().await {
                let message = match message {
                    SessionInput::Signal(signal) => {
                        proto::ConsoleSessionMessage::from(ConsoleSessionMessage::Signal(signal))
                    }
                    SessionInput::Close => break,
                };

                if outgoing.send(Ok(message)).is_err() {
                    break;
                }
            }
        });

        let mut source = self
            .client
            .open_session(Request::new(protorpc::Stream::from(
                UnboundedReceiverStream::new(outgoing_receiver),
            )))
            .await
            .map_err(js_error)?
            .payload;

        let first = source
            .next()
            .await
            .ok_or_else(|| JsValue::from_str("session stream closed before opening"))?
            .map_err(js_error)?;

        let SessionBrokerMessage::Opened(session) =
            SessionBrokerMessage::try_from(first).map_err(js_error)?
        else {
            return Err(JsValue::from_str("session did not begin with Opened"));
        };

        let input_close = input_sender.clone();
        let input_listener = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            if event.type_() == "close" {
                let _ = input_sender.send(SessionInput::Close);

                return;
            }

            let Some(event) = event.dyn_ref::<CustomEvent>() else {
                return;
            };

            if let Ok(signal) = serde_wasm_bindgen::from_value::<Signal>(event.detail()) {
                let _ = input_sender.send(SessionInput::Signal(signal));
            }
        });

        input
            .add_event_listener_with_callback("signal", input_listener.as_ref().unchecked_ref())?;
        input.add_event_listener_with_callback("close", input_listener.as_ref().unchecked_ref())?;

        let output = EventTarget::new()?;
        spawn_local(run_session(
            source,
            output.clone(),
            input.clone(),
            input_listener,
            input_close,
        ));

        let session = serde_wasm_bindgen::to_value(&session).map_err(js_error)?;
        let result = Object::new();

        Reflect::set(&result, &"session".into(), &session)?;
        Reflect::set(&result, &"output".into(), &output)?;

        Ok(result.into())
    }

    /// Returns the latest cached JPEG preview for one agent.
    pub async fn get_snapshot(&self, agent: String) -> Result<Option<Uint8Array>, JsValue> {
        let Some(snapshot) = self
            .client
            .get_snapshot(Request::new(proto::AgentRequest { agent }))
            .await
            .map_err(js_error)?
            .into_inner()
            .snapshot
        else {
            return Ok(None);
        };

        let snapshot = crate::Snapshot::try_from(snapshot).map_err(js_error)?;

        Ok(Some(Uint8Array::from(snapshot.jpeg.as_slice())))
    }

    /// Returns all currently connected agents.
    pub async fn list_agents(&self) -> Result<JsValue, JsValue> {
        let agents = self
            .client
            .list_agents(Request::new(proto::Empty {}))
            .await
            .map_err(js_error)?
            .into_inner()
            .agents
            .into_iter()
            .map(crate::Agent::try_from)
            .collect::<Result<Vec<_>, _>>()
            .map_err(js_error)?;

        serde_wasm_bindgen::to_value(&agents).map_err(js_error)
    }

    /// Returns all active sessions without subscribing to session events.
    pub async fn list_sessions(&self) -> Result<JsValue, JsValue> {
        let sessions = self
            .client
            .list_sessions(Request::new(proto::Empty {}))
            .await
            .map_err(js_error)?
            .into_inner()
            .sessions
            .into_iter()
            .map(crate::SessionInfo::try_from)
            .collect::<Result<Vec<_>, _>>()
            .map_err(js_error)?;

        serde_wasm_bindgen::to_value(&sessions).map_err(js_error)
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.target.remove_event_listener_with_callback(
            "message",
            self._listener.as_ref().unchecked_ref(),
        );
        let _ = self
            .target
            .remove_event_listener_with_callback("close", self._listener.as_ref().unchecked_ref());
    }
}

enum SessionInput {
    Signal(Signal),
    Close,
}

async fn read_events(
    mut events: protorpc::Stream<Result<proto::AgentEvent, RpcError>>,
    target: EventTarget,
) {
    while let Some(event) = events.next().await {
        let Ok(event) = event else {
            return;
        };

        let Ok(event) = crate::AgentEvent::try_from(event) else {
            continue;
        };

        let Ok(detail) = serde_wasm_bindgen::to_value(&event) else {
            continue;
        };

        let init = CustomEventInit::new();
        init.set_detail(&detail);
        if let Ok(event) = CustomEvent::new_with_event_init_dict("event", &init) {
            let _ = target.dispatch_event(&event);
        }
    }
}

async fn run_session(
    mut source: protorpc::Stream<Result<proto::SessionBrokerMessage, RpcError>>,
    output: EventTarget,
    input_target: EventTarget,
    listener: Closure<dyn FnMut(Event)>,
    input_close: UnboundedSender<SessionInput>,
) {
    while let Some(message) = source.next().await {
        let Ok(message) = message else {
            break;
        };

        let Ok(SessionBrokerMessage::Signal(signal)) = SessionBrokerMessage::try_from(message)
        else {
            continue;
        };

        let Ok(detail) = serde_wasm_bindgen::to_value(&signal) else {
            continue;
        };

        let init = CustomEventInit::new();
        init.set_detail(&detail);
        if let Ok(event) = CustomEvent::new_with_event_init_dict("signal", &init) {
            let _ = output.dispatch_event(&event);
        }
    }

    let _ = input_close.send(SessionInput::Close);

    let _ = input_target
        .remove_event_listener_with_callback("signal", listener.as_ref().unchecked_ref());

    let _ = input_target
        .remove_event_listener_with_callback("close", listener.as_ref().unchecked_ref());

    if let Ok(event) = Event::new("close") {
        let _ = output.dispatch_event(&event);
    }
}

fn js_error(error: impl std::fmt::Debug) -> JsValue {
    JsValue::from_str(&format!("{error:?}"))
}

struct ConsoleTransport {
    target: EventTarget,
    input: Mutex<UnboundedReceiver<TransportInput>>,
}

enum TransportInput {
    Data(Vec<u8>),
    Close,
}

#[protorpc::async_trait(?Send)]
impl Transport for ConsoleTransport {
    async fn receive(&self) -> io::Result<Option<Vec<u8>>> {
        let mut input = self.input.lock().await;

        loop {
            match input.recv().await {
                Some(TransportInput::Data(bytes)) if bytes.is_empty() => continue,
                Some(TransportInput::Data(bytes)) => return Ok(Some(bytes)),
                Some(TransportInput::Close) | None => return Ok(None),
            }
        }
    }

    async fn send(&self, data: Vec<u8>) -> io::Result<()> {
        let bytes = Uint8Array::from(data.as_slice());
        let init = CustomEventInit::new();

        init.set_detail(&bytes);

        let event = CustomEvent::new_with_event_init_dict("send", &init)
            .map_err(|error| std::io::Error::other(format!("{error:?}")))?;

        self.target
            .dispatch_event(&event)
            .map_err(|error| std::io::Error::other(format!("{error:?}")))?;

        Ok(())
    }
}
