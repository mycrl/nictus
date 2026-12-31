# Gateway

> `gateway` is a transport-neutral control-plane package that multiplexes protorpc services over an application-supplied byte transport and exposes public Rust serde types while keeping protobuf types private.

## Read This When

Read this page before changing Agent registration, source discovery, session
header negotiation, session signaling semantics, protorpc services, or the
public Rust/WASM gateway boundary.

## Responsibilities

- Define public agent, source, capability, session, and signaling types.
- Define Agent, Console, and session services over protorpc.
- Multiplex streams over yamux.
- Bridge session setup and signaling between Console and Agent.
- Provide native Rust APIs and the browser/WASM Gateway.
- Keep generated protobuf types private.

## Source Map

| Item                         | Path                          |
| ---------------------------- | ----------------------------- |
| Public types and conversion  | `gateway/src/lib.rs`          |
| Physical transport and yamux | `gateway/src/transport.rs`    |
| Agent client and service     | `gateway/src/agent.rs`        |
| Broker-facing services       | `gateway/src/broker.rs`       |
| FFI/WASM boundaries          | `gateway/src/ffi/`            |
| Protocol schema              | `gateway/proto/gateway.proto` |

## Design

### Application-Owned Physical Transport

The application implements `Transport`:

```rust
async fn receive(&self) -> io::Result<Option<Vec<u8>>>;
async fn send(&self, data: Vec<u8>) -> io::Result<()>;
```

`Endpoint` treats this as a reliable ordered byte transport, creates a
yamux server/client session, and adapts yamux streams to protorpc.

The reference applications use WebSocket binary messages for Gateway data.
WebSocket Ping and Pong frames are handled by the WebSocket layer and never
enter the Gateway byte stream or protorpc envelope.

### Public Data Types

Public Gateway values include:

- `VideoCodec`, `VideoResolution`, `Capabilities`, `SourceType`, `Source`, and
  `Agent`.
- `SystemStatus`, `AgentState`, and `AgentEvent`.
- `RTCIceServer`, `RTCSessionDescription`, `RTCIceCandidate`, `SessionEvent`,
  and the `Signal` compatibility alias.
- `SessionParams`, `Session`, `SessionResponse`, and `OpenedSession`.
- `GatewayFault` and session callback types.

Rust serde types are the public contract. Proto values are converted and
validated internally.

Each Agent is identified by the `id` configured for that Agent process. An
Agent advertises one or more `Source` values. A Source has an identifier,
display name, monitor/game category, and a `Capabilities` record containing its
supported codecs, resolutions, frame rates, and target bitrates.

The reference Agent builds Sources from its JSON configuration. Each `monitor`
entry contributes a monitor Source and each `game` entry contributes a game
Source. Source identifiers are generated when the configuration is loaded, while
codec and encoder selection comes from the Agent's global `codecs` list.

`AgentState` combines two independent facts: the Agent-reported host
`systemStatus` and the Broker-owned `statusCode` enum. `statusCode` is
`unspecified` when unknown, `available` when the connected Agent has no
assigned session, and `occupied` while a session owns it. Session status is not
reported by the Agent because the Broker is the authority that allocates
sessions.

### Service Split

| Service         | Implementer | Responsibility                                                            |
| --------------- | ----------- | ------------------------------------------------------------------------- |
| Agent control   | Broker      | Register the configured Agent ID; receive state heartbeats                 |
| Console control | Broker      | List Agents and subscribe to Agent state events                           |
| Agent session   | Agent       | Accept a Broker-opened session stream and return Agent signaling events   |
| Console session | Broker      | Accept a Console-opened session stream and relay it to the selected Agent |

There is no `ListSessions` RPC. The Broker still tracks active sessions
internally to enforce one active session per Agent and to clean up after a
stream closes. Consoles observe session status through `AgentState.statusCode`;
session details remain Broker-internal.

### Session Headers

`AgentSession.OpenSession` is bidirectional and its payload stream contains only
`SessionEvent` values: SDP offers, SDP answers, and ICE candidates.

Session setup data travels in protorpc request and response headers:

- `x-nictus-session-request` contains the JSON form of
  `proto.OpenSessionRequest`.
- `x-nictus-session-response` contains the JSON form of
  `proto.OpenSessionResponse`.

The Console sends `agentId`, `sourceId`, `codec`, `resolution`, `frameRate`,
`minBitrateKbps`, `bitrateKbps`, and `maxBitrateKbps` in the request header.
The target `bitrateKbps` must be advertised by the selected Source, and the
three bitrate values must satisfy `min <= target <= max`. The Console owns the
range calculation; the Broker validates it and the Agent passes the values to
Core without deriving them again.

The Broker also adds its configured ICE server and sends the complete request
to the selected Agent. The Broker then returns its ICE server to the Console in
the response header. The stream carries no `Open` or `Opened` messages.

## Implementation

### Connection

`Endpoint::client` and `server` create a yamux session and a protorpc
route table. The yamux driver dispatches incoming logical streams to routes.
Drop or `close()` aborts the driver.

### Agent Registration and State

`AgentClient::register` sends one complete `Agent` object. The Broker validates
the Agent ID, name, source IDs, and capability lists, stores the metadata,
attaches the Agent transport, and returns an empty response.

`Heartbeat` carries only the host `SystemStatus`. The Broker associates the
heartbeat with the registered Agent through the per-connection control context;
the heartbeat payload does not contain an Agent ID. When the reported system
state changes, the Broker updates `AgentState.system_status` while preserving
`status_code` and broadcasts an `AgentEvent`.

The Broker sets `status_code = occupied` atomically when it reserves an Agent
for a session and restores `status_code = available` when that session finishes,
fails to open, or is cleaned up after an Agent disconnect. Both transitions
broadcast a complete `AgentState` snapshot.

### Console Events

`ConsoleControl.SubscribeAgentEvent`:

1. Registers one console event sender.
2. Emits current Agent state snapshots for connected Agents.
3. Streams later state changes.
4. Emits an `unspecified` state for an Agent when it disconnects or times out.
5. Detaches the console when the stream is dropped or cancelled.

The Console uses `ListAgents` for the current Agent metadata and periodically
refreshes that list. Agent state events update status without resending the
entire Agent record. Initial and incremental states include Broker-assigned
status codes, so Consoles can disable occupied Agents before opening a session.

### Session Bridge

For a Console session request:

1. Decode `OpenSessionRequest` from the RPC request header.
2. Validate the selected Agent, Source, Capability, non-zero selected bitrate,
   and the single-active-session rule.
3. Allocate the Broker ICE configuration and return an `OpenedSession` record.
4. Open `AgentSession.OpenSession` to the selected Agent with a request header
   containing the allocated ICE server.
5. Return `OpenSessionResponse` to the Console in the RPC response header.
6. Forward Console `SessionEvent` values to the Agent and Agent events back to
   the Console.
7. Close the Agent-side input when the Console stream ends, wait for the Agent
   response stream to finish, then remove Broker session state.

The Broker does not inspect or relay media packets; it bridges control-plane
signaling only.

### WASM Boundary

The browser build exposes a `Gateway` object backed by a JavaScript
`ConsoleObserver`. The WASM bridge reads the Broker response header, returns
its ICE configuration to JavaScript, and exposes the response stream as
signaling events. The browser assigns a local session ID used only by the
receiver SDK.

## Collaborators

| Collaborator | Interaction                                                                |
| ------------ | -------------------------------------------------------------------------- |
| Agent        | Registers its Agent/Source model, sends heartbeats, serves session streams |
| Broker       | Implements control services, validates sessions, relays signaling          |
| Console      | Uses WASM Gateway for discovery and session signaling                      |
| Core SDK     | Session events and ICE configuration are adapted at application boundaries |

## Invariants and Failure Handling

- Session parameters are carried by headers; session streams carry only SDP and
  ICE events.
- Agent IDs are generated by Agents and must be unique among connected Agents.
- Source IDs are unique within an Agent.
- Every Source has non-empty positive codec, resolution, frame-rate, and target
  bitrate lists. Session requests must select a listed target bitrate and
  provide an ordered minimum/initial/maximum bitrate range.
- Generated protobuf types do not leak into public APIs.
- The Broker permits one active session per Agent.
- `AgentState.status_code` is Broker-assigned and prevents conflicting Console
  launches; the reservation check and update happen under the same registry
  lock.
- Closing either Console stream half closes the Agent session first. The Broker
  keeps the Agent occupied until the Agent response stream finishes, so an
  immediate reconnect cannot overlap the previous media session's teardown.
- Physical transport send must preserve call order and frame boundaries.
- WebSocket Ping/Pong control frames are transport keepalive and never enter
  Gateway framing.
- Gateway does not own discovery persistence or authentication policy.

## Change Checklist

```powershell
cargo clippy -p nictus-gateway --all-targets -- -D warnings
yarn build:console
```

When the public native bridge or `rtc.h` boundary changes, rebuild the relevant
native librtc bridge and `gateway/dist`.

## Related Documents

- [Reference application index](IntegrationAppsIndex.md)
- [System overview](ArchitectureSystem.md)
- [End-to-end flows](ArchitectureFlows.md)
