# Gateway

> `gateway` is the tonic gRPC control plane shared by Nictus Agents, the Broker, and Consoles.

## Read This When

Read this page before changing Agent registration, discovery, previews, session signaling, tonic code generation, TLS connection setup, or the session relay protocol.

## Responsibilities

- Define public Rust control-plane types while keeping generated protobuf types private.
- Generate tonic clients and servers from `gateway/proto/nictus.proto`.
- Own tonic Channel and Broker server transport configuration.
- Implement Agent control, Console discovery, and session signaling RPCs.
- Relay signaling between Console streams and each Agent's long-lived stream.
- Keep tonic status mapping, HTTP/2 streaming, and protobuf conversion inside the crate.

Gateway does not define a byte transport, stream multiplexer, WebSocket adapter, or native FFI boundary.

## Source Map

| Item                         | Path                         |
| ---------------------------- | ---------------------------- |
| Public types and conversions | `gateway/src/lib.rs`         |
| Tonic client connection      | `gateway/src/connection.rs`  |
| Agent client and relay       | `gateway/src/agent.rs`       |
| Console client               | `gateway/src/console.rs`     |
| Tonic server and services    | `gateway/src/broker.rs`      |
| Protocol schema              | `gateway/proto/nictus.proto` |
| Code generation              | `gateway/build.rs`           |

## Design

### Tonic Transport

Agent and Console connect directly to the Broker with `tonic::transport::Channel`.
HTTP endpoints use cleartext HTTP/2; HTTPS endpoints configure tonic client TLS
with the web PKI roots and an optional private CA certificate.

The Broker is a `tonic::transport::Server`. HTTP/2 provides connection
multiplexing and flow control, so Gateway no longer wraps an application
transport with yamux.

### Service Split

| Tonic service                    | Kind              | Responsibility                                           |
| -------------------------------- | ----------------- | -------------------------------------------------------- |
| `nictus.gateway.AgentControl`    | unary RPCs        | Register, heartbeat, and snapshot upload                 |
| `nictus.gateway.ConsoleControl`  | unary and streams | Agent discovery, session listing, previews, open session |
| `nictus.gateway.AgentSession`    | bidirectional     | Long-lived per-Agent session relay                       |

### Public Data Types

Public Gateway values include video capabilities and settings, ICE and SDP
values, Agent and Session metadata, snapshots, events, signals, and faults.

Generated protobuf messages are converted and validated inside Gateway. They do
not leak into Broker, Agent, Console, or Core APIs.

## Implementation

### Connection

`GatewayConnection::connect` parses the Broker URL, optionally enables TLS,
applies a five-second connect timeout, and returns a cloneable tonic Channel.
Cloning a connection or generated client is cheap and shares the same HTTP/2
connection.

### Agent Control

`AgentClient::register` calls `AgentControl.Register` and retains the assigned
Agent ID. `send_heartbeat` and `upload_snapshot` are unary RPCs on the same
tonic Channel.

Snapshot uploads carry the registered Agent ID explicitly, validate a non-empty
JPEG no larger than 1 MiB, and return the new revision.

### Agent Relay

After registration, `serve_agent_sessions` opens
`AgentSession.Serve(stream AgentSessionRequest) returns (stream BrokerSessionMessage)`.

The first Agent message is `Hello { agent }`. The Broker validates that Agent
and attaches an `AgentLink` containing the outbound response sender and a map
from session ID to Console signal senders.

The Broker sends:

- `Open { session }` with immutable session metadata.
- `Signal { session, signal }` for Console-originated signaling.
- `Close { session }` when a Console session ends.

The Agent sends:

- `Signal { session, signal }` from its session handler.
- `Close { session }` when the handler's output stream ends.

`serve_agent_sessions` routes messages by session ID to the existing
`SessionHandler` API. Application media-session code still receives one
`SignalInput` and returns one `SignalOutput` per session.

### Console Events

`ConsoleControl.WatchEvents`:

1. Allocates a console ID and registers an event sender with the Broker service.
2. Emits an initial `AgentList`.
3. Streams later Agent, snapshot, and session events.
4. Detaches the console when the response stream is dropped.

### Console Session Bridge

`ConsoleControl.OpenSession` is a bidirectional tonic stream:

1. The first console message must be `Open(SessionParams)`.
2. The Broker validates the request and creates the immutable Session.
3. The Broker registers a route on the selected Agent's link and sends `Open`.
4. The Broker sends `Opened(Session)` to the Console.
5. Console signals are tagged with the session ID and written to the Agent relay.
6. Agent signals are routed by session ID into the Console response stream.
7. Dropping either side closes the route, sends `Close` to the Agent, and removes
   the session from Broker state.

The Broker never carries video or audio media. Only discovery, previews, SDP,
ICE, and control-plane lifecycle messages pass through tonic.

## Collaborators

| Collaborator  | Interaction                                                        |
| ------------- | ------------------------------------------------------------------ |
| Agent         | Registers, maintains control RPCs, and serves one relay stream      |
| Broker        | Implements the generated tonic services and session routing         |
| Console       | Uses tonic clients for discovery and session streams                |
| `nictus-core` | Adapted only at application boundaries; Gateway does not depend on it |

## Invariants and Failure Handling

- Generated protobuf types remain private.
- Agent and Console use tonic Channel directly; no custom transport trait exists.
- Snapshot uploads are bounded and non-empty.
- Agent capability values are validated during protobuf conversion.
- A relay must start with Hello and is detached when its stream ends.
- Every relayed signal and lifecycle message carries its session ID.
- Session cleanup is idempotent when either side closes.
- Tonic errors are mapped to `GatewayFault` in Rust client APIs.
- Gateway does not expose C ABI, callbacks, or transport pumping functions.

## Change Checklist

```powershell
cargo check -p nictus-gateway -p nictus-broker
cargo clippy -p nictus-gateway --all-targets -- -D warnings
```

TLS certificate validation and multi-process connectivity require runtime
validation by the user.

## Related Documents

- [Reference application index](apps/README.md)
- [Broker](apps/broker.md)
- [Agent](apps/agent.md)
- [Console](apps/console.md)
