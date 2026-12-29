//! WebAssembly console gateway over a JavaScript-owned transport bridge.

use std::{io, time::Duration};

use futures_util::StreamExt;
use js_sys::{Object, Reflect, Uint8Array};
use protorpc::request::Request;
use tokio::sync::{
    Mutex,
    mpsc::{UnboundedReceiver, unbounded_channel},
};

use tokio_stream::wrappers::UnboundedReceiverStream;
use wasm_bindgen::{JsCast, JsValue, closure::Closure, prelude::*};
use wasm_bindgen_futures::spawn_local;
use web_sys::{CustomEvent, CustomEventInit, Event, EventTarget};

use crate::{
    AgentEvent, Endpoint, SESSION_REQUEST_HEADER, SESSION_RESPONSE_HEADER, SessionEvent,
    SessionParams, SessionResponse, YamuxTransport, decode_header, encode_header, proto,
    transport::Transport,
};

/// Console gateway client backed by yamux over a WebSocket byte bridge.
#[wasm_bindgen]
pub struct Gateway {
    client: proto::client::ConsoleControlClient<YamuxTransport>,
    connection: Endpoint,
    _listener: EventListener,
}

#[wasm_bindgen]
impl Gateway {
    /// Connects the gateway transport and starts console event discovery.
    ///
    /// `target` must dispatch binary `message` events, listen for binary
    /// `send` events, and dispatch `close` when the external transport ends.
    pub async fn new(target: EventTarget) -> Result<Self, JsValue> {
        let (input, input_receiver) = unbounded_channel();
        let listener = EventListener::new(
            &target,
            Closure::<dyn FnMut(Event)>::new(move |event: Event| {
                if event.type_() == "close" {
                    let _ = input.send(TransportInput::Close);

                    return;
                }

                let Some(event) = event.dyn_ref::<CustomEvent>() else {
                    return;
                };

                if let Ok(bytes) = event.detail().dyn_into::<Uint8Array>() {
                    let _ = input.send(TransportInput::Data(bytes.to_vec()));
                }
            }),
            &["message", "close"],
        )?;

        let connection = Endpoint::client(ConsoleTransport {
            target: target.clone(),
            input: Mutex::new(input_receiver),
        });

        let client = proto::client::ConsoleControlClient::with_transport(connection.transport());
        let events = match client.subscribe_agent_event(Request::new(())).await {
            Ok(response) => response.payload,
            Err(error) => {
                connection.close();

                return Err(js_error(error));
            }
        };

        spawn_local(async move {
            let mut events = events;

            while let Some(event) = events.next().await {
                let Ok(event) = event else {
                    return;
                };

                let Ok(event) = AgentEvent::try_from(event) else {
                    continue;
                };

                let Ok(detail) = serde_wasm_bindgen::to_value(&event) else {
                    continue;
                };

                if dispatch_custom(&target, "event", &detail).is_err() {
                    return;
                }
            }
        });

        Ok(Self {
            client,
            connection,
            _listener: listener,
        })
    }

    /// Opens one bidirectional session.
    ///
    /// Session parameters travel in the request header and the broker returns
    /// ICE configuration in the response header. The stream carries only
    /// WebRTC session events.
    pub async fn open_session(
        &self,
        params: JsValue,
        input: EventTarget,
    ) -> Result<JsValue, JsValue> {
        let params: SessionParams = serde_wasm_bindgen::from_value(params).map_err(js_error)?;
        let (outgoing, outgoing_receiver) = unbounded_channel();
        let (input_sender, mut input_receiver) = unbounded_channel();

        spawn_local(async move {
            while let Some(input) = input_receiver.recv().await {
                let event = match input {
                    SessionInput::Signal(signal) => proto::SessionEvent::from(signal),
                    SessionInput::Close => break,
                };

                if outgoing.send(Ok(event)).is_err() {
                    break;
                }
            }
        });

        let mut request = Request::new(protorpc::Stream::from(Box::pin(
            UnboundedReceiverStream::new(outgoing_receiver),
        )));

        request.set_timeout(Duration::from_secs(60));
        request.metadata.insert(
            SESSION_REQUEST_HEADER.to_owned(),
            encode_header(&proto::OpenSessionRequest::from(params)).map_err(js_error)?,
        );

        let client = proto::client::AgentSessionClient::with_transport(self.connection.transport());
        let response = client.open_session(request).await.map_err(js_error)?;
        let session = SessionResponse::try_from(
            decode_header::<proto::OpenSessionResponse>(
                &response.metadata,
                SESSION_RESPONSE_HEADER,
            )
            .map_err(js_error)?,
        )
        .map_err(js_error)?;

        let input_close = input_sender.clone();
        let listener = EventListener::new(
            &input,
            Closure::<dyn FnMut(Event)>::new(move |event: Event| {
                if event.type_() == "close" {
                    let _ = input_sender.send(SessionInput::Close);

                    return;
                }

                let Some(event) = event.dyn_ref::<CustomEvent>() else {
                    return;
                };

                if let Ok(signal) = serde_wasm_bindgen::from_value::<SessionEvent>(event.detail()) {
                    let _ = input_sender.send(SessionInput::Signal(signal));
                }
            }),
            &["signal", "close"],
        )?;

        let output = EventTarget::new()?;
        let result = Object::new();
        Reflect::set(&result, &"output".into(), &output)?;
        Reflect::set(
            &result,
            &"iceServers".into(),
            &serde_wasm_bindgen::to_value(
                &session
                    .ice_server
                    .map(|server| vec![server])
                    .unwrap_or_default(),
            )
            .map_err(js_error)?,
        )?;

        let event_output = output.clone();
        spawn_local(async move {
            let _listener = listener;
            let mut events = response.payload;

            while let Some(event) = events.next().await {
                let Ok(event) = event else {
                    break;
                };

                let Ok(signal) = SessionEvent::try_from(event) else {
                    continue;
                };

                let Ok(detail) = serde_wasm_bindgen::to_value(&signal) else {
                    continue;
                };

                if dispatch_custom(&event_output, "signal", &detail).is_err() {
                    break;
                }
            }

            let _ = input_close.send(SessionInput::Close);
            if let Ok(event) = Event::new("close") {
                let _ = event_output.dispatch_event(&event);
            }
        });

        Ok(result.into())
    }

    /// Returns all currently connected agents.
    pub async fn list_agents(&self) -> Result<JsValue, JsValue> {
        let agents = self
            .client
            .list_agents(Request::new(()))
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
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.connection.close();
    }
}

enum SessionInput {
    Signal(SessionEvent),
    Close,
}

fn dispatch_custom(target: &EventTarget, name: &str, detail: &JsValue) -> Result<(), JsValue> {
    let init = CustomEventInit::new();
    init.set_detail(detail);
    let event: Event = CustomEvent::new_with_event_init_dict(name, &init)?.into();
    target.dispatch_event(&event)?;

    Ok(())
}

fn js_error(error: impl std::fmt::Debug) -> JsValue {
    JsValue::from_str(&format!("{error:?}"))
}

struct EventListener {
    target: EventTarget,
    callback: Closure<dyn FnMut(Event)>,
    names: &'static [&'static str],
}

impl EventListener {
    fn new(
        target: &EventTarget,
        callback: Closure<dyn FnMut(Event)>,
        names: &'static [&'static str],
    ) -> Result<Self, JsValue> {
        let mut listener = Self {
            target: target.clone(),
            callback,
            names: &[],
        };

        for (index, name) in names.iter().enumerate() {
            if let Err(error) = listener
                .target
                .add_event_listener_with_callback(name, listener.callback.as_ref().unchecked_ref())
            {
                listener.names = &names[..index];

                return Err(error);
            }
        }

        listener.names = names;

        Ok(listener)
    }
}

impl Drop for EventListener {
    fn drop(&mut self) {
        for name in self.names {
            let _ = self
                .target
                .remove_event_listener_with_callback(name, self.callback.as_ref().unchecked_ref());
        }
    }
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

        dispatch_custom(&self.target, "send", bytes.as_ref())
            .map_err(|error| io::Error::other(format!("{error:?}")))
    }
}
