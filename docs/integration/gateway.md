# Gateway

> `gateway` is a transport-neutral control-plane package that multiplexes protorpc services over an application-supplied byte transport and exposes public Rust serde types while keeping protobuf types private.

## Read This When

Read this page before changing Agent registration, game discovery, session
signaling semantics, protorpc services, or the public Rust/WASM gateway
boundary.

## Responsibilities

- Define public game and session control-plane data types.
- Define Agent and Console services over protorpc.
- Multiplex streams over yamux.
- Bridge session signaling between Console and Agent.
- Provide native Rust APIs and the browser/WASM Gateway.
- Keep generated protobuf types private.

## Source Map

| Item                         | Path                         |
| ---------------------------- | ---------------------------- |
| Public types and conversion  | `gateway/src/lib.rs`         |
| Physical transport and yamux | `gateway/src/transport.rs`   |
| Agent services               | `gateway/src/agent.rs`       |
| Broker-facing services       | `gateway/src/broker.rs`      |
| FFI/WASM boundaries          | `gateway/src/ffi/`           |
| Protocol schema              | `gateway/proto/nictus.proto` |

## Design

### Application-Owned Physical Transport

The application implements `Transport`:

```rust
async fn receive(&self) -> io::Result<Option<Vec<u8>>>;
async fn send(&self, data: Vec<u8>) -> io::Result<()>;
```

`GatewayConnection` treats this as a reliable ordered byte transport, creates a yamux server/client session, and adapts yamux streams to protorpc.

The reference applications use WebSocket binary messages, but Gateway itself does not require WebSocket.

### Public Data Types

Public Gateway values include:

- `VideoCodec`, `VideoSettings`, `VideoCapabilities`.
- ICE servers, SDP descriptions, ICE candidates, and `Signal`.
- `AgentGame`, `GameIntegration`, `SessionTarget`, `AgentRegistration`, `Agent`,
  `SessionInfo`, and `SessionParams`.
- `AgentEvent` and fault types.

Rust serde types are the public contract. Proto values are converted and validated internally.

Each agent advertises optional desktop capabilities and a list of launchable
games. Every game has a stable ID, display name, integration mode, and its own
`VideoCapabilities`. Integration is either `wgc` (Agent-owned WGC window
capture) or `unrealBridge` (plugin-owned media). A session carries an explicit
`SessionTarget`: `Desktop` captures the primary display without launching a
process, while `Game(id)` launches or attaches to one advertised game.

`Agent.activeSession` exposes the one session currently occupying that Agent.
The Broker includes it in public Agent records and emits `agentUpdated` when a
session is reserved or released. Desktop and game targets share that one slot.

### Service Split

| Service                | Responsibility                                                         |
| ---------------------- | ---------------------------------------------------------------------- |
| Agent control          | Register desktop/game targets, heartbeat                               |
| Console control        | List Agents, list sessions, watch events, open session                 |
| Agent session stream   | Receive `Open` then signals; return signals                            |
| Console session stream | Send `Open` then signals; receive `Opened` and signals                 |

## Implementation

### Connection

`GatewayConnection::client` and `server` create a yamux session and a protorpc route table. The yamux driver dispatches incoming logical streams to routes. Drop or `close()` aborts the driver.

### Agent Registration

`AgentClient::register` sends an `AgentRegistration` containing optional
desktop capabilities and the complete game inventory. The Broker validates
desktop capabilities, game IDs, display names, integration modes, and
per-game capabilities, assigns an Agent ID, attaches the Agent transport, and
returns the ID. At least desktop or one game must be present.

Heartbeats update liveness. There is no Agent-level desktop preview upload.

### Console Events

`ConsoleControlContext::watch_events`:

1. Registers a console event sender.
2. Emits an initial Agent list.
3. Streams later Agent online, offline, and occupancy updates.
4. Detaches the console when the stream is dropped or cancelled.

### Session Bridge

For a Console session request:

1. Read the first message and require `Open`.
2. Ask the Broker service to validate the session and return the Agent transport.
3. Open an Agent session and send the immutable session record, including the
   selected desktop or game target.
4. Forward Console signals to Agent and Agent signals to Console.
5. Remove the session when either side closes.

The Broker does not inspect or relay media packets; it bridges control-plane signaling only.

### WASM Boundary

The browser build exposes a `Gateway` object backed by a JavaScript `ConsoleObserver`. The WebSocket implementation remains application-owned in the Console service layer.

## Collaborators

| Collaborator | Interaction                                                                  |
| ------------ | ---------------------------------------------------------------------------- |
| Agent        | Registers games, heartbeats, serves session signals                          |
| Broker       | Implements control-plane services and routes session streams                 |
| Console      | Uses WASM Gateway for discovery and session signaling                        |
| Core SDK     | Types are adapted at application boundaries; Gateway does not depend on core |

## Invariants and Failure Handling

- The same session stream carries `Open` first, followed by signaling.
- Generated protobuf types do not leak into public APIs.
- Agent capability values are validated during proto conversion.
- Game identifiers are unique within an agent.
- Desktop targets require advertised desktop capabilities; game targets must
  reference a game advertised by the selected agent.
- Desktop and game targets share one active-session slot per Agent.
- Session streams clean up Broker state when either side closes.
- Physical transport send must preserve call order and frame boundaries.
- Gateway does not own discovery persistence or authentication policy.

## Change Checklist

```powershell
cargo clippy -p nictus-gateway --all-targets -- -D warnings
yarn build:console
```

When the public native bridge or `rtc.h` boundary changes, rebuild the relevant native librtc bridge and `gateway/dist`.

## Related Documents

- [Reference application index](apps/README.md)
- [System overview](../architecture/system.md)
- [End-to-end flows](../architecture/flows.md)
