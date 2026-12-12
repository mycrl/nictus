# Gateway

> `gateway` is a transport-neutral control-plane package that multiplexes protorpc services over an application-supplied byte transport and exposes public Rust serde types while keeping protobuf types private.

## Read This When

Read this page before changing Agent registration, discovery, previews, session signaling semantics, protorpc services, or the public Rust/WASM gateway boundary.

## Responsibilities

- Define public control-plane data types.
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
- `Agent`, `SessionInfo`, `SessionParams`.
- `Snapshot`, `AgentEvent`, and fault types.

Rust serde types are the public contract. Proto values are converted and validated internally.

### Service Split

| Service                | Responsibility                                                         |
| ---------------------- | ---------------------------------------------------------------------- |
| Agent control          | Register, heartbeat, upload snapshot                                   |
| Console control        | List Agents, list sessions, fetch snapshot, watch events, open session |
| Agent session stream   | Receive `Open` then signals; return signals                            |
| Console session stream | Send `Open` then signals; receive `Opened` and signals                 |

## Implementation

### Connection

`GatewayConnection::client` and `server` create a yamux session and a protorpc route table. The yamux driver dispatches incoming logical streams to routes. Drop or `close()` aborts the driver.

### Agent Registration

`AgentClient::register` sends Agent name and capabilities. The Broker assigns an Agent ID, attaches the Agent transport, and returns the ID.

Heartbeats update liveness. Snapshot uploads enforce non-empty data and a 1 MiB size limit at the service boundary.

### Console Events

`ConsoleControlContext::watch_events`:

1. Registers a console event sender.
2. Emits an initial Agent list.
3. Streams later Agent/session/preview events.
4. Detaches the console when the stream is dropped or cancelled.

### Session Bridge

For a Console session request:

1. Read the first message and require `Open`.
2. Ask the Broker service to validate the session and return the Agent transport.
3. Open an Agent session and send the immutable session record.
4. Forward Console signals to Agent and Agent signals to Console.
5. Remove the session when either side closes.

The Broker does not inspect or relay media packets; it bridges control-plane signaling only.

### WASM Boundary

The browser build exposes a `Gateway` object backed by a JavaScript `ConsoleObserver`. The WebSocket implementation remains application-owned in the Console service layer.

## Collaborators

| Collaborator | Interaction                                                                  |
| ------------ | ---------------------------------------------------------------------------- |
| Agent        | Registers, heartbeats, uploads previews, serves session signals              |
| Broker       | Implements control-plane services and routes session streams                 |
| Console      | Uses WASM Gateway for discovery and session signaling                        |
| Core SDK     | Types are adapted at application boundaries; Gateway does not depend on core |

## Invariants and Failure Handling

- The same session stream carries `Open` first, followed by signaling.
- Generated protobuf types do not leak into public APIs.
- Snapshot uploads are bounded and non-empty.
- Agent capability values are validated during proto conversion.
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
