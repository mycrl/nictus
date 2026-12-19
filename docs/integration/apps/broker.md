# Broker

> The Broker terminates optional TLS, serves the tonic gRPC gateway, coordinates discovery, and bridges control-plane signaling without carrying media.

## Read This When

Read this page before changing Broker startup arguments, gRPC endpoints, TLS,
ICE servers, Agent timeouts, session validation, or preview storage.

## Responsibilities

- Serve the Agent and Console tonic gRPC services.
- Maintain in-memory Agent, session, preview, and Console event state.
- Validate Agent capabilities and session requests.
- Route signaling between each Console session stream and an Agent relay.
- Remove disconnected or timed-out Agents.
- Optionally terminate TLS for HTTPS gRPC endpoints.

## Source Map

| Item                       | Path                          |
| -------------------------- | ----------------------------- |
| Process and TLS loading    | `app/broker/src/main.rs`      |
| Agent/session registry     | `app/broker/src/service.rs`   |
| Tonic server and services  | `gateway/src/broker.rs`       |
| Container image definition | `app/broker/Dockerfile`       |

## Design

### Configuration

| Argument          | Default          | Purpose                                      |
| ----------------- | ---------------- | -------------------------------------------- |
| `--bind`          | `127.0.0.1:8080` | gRPC listen address                          |
| `--ice-servers`   | `[]`             | JSON array shared by both peers              |
| `--tls-cert`      | None             | PEM certificate chain; requires `--tls-key`  |
| `--tls-key`       | None             | PEM private key; requires `--tls-cert`       |
| `--log-filter`    | `broker=info`    | Tracing filter                               |
| `--agent-timeout` | `35`             | Seconds before an inactive Agent is removed  |

### Basic Startup

```powershell
broker
```

Agent endpoints then use `--broker-url http://127.0.0.1:8080` or the configured
host and port. Console uses the same URL scheme with its `--broker-url` option.

### Container Image

The normal distribution build copies `app/broker/Dockerfile` into `dist/broker`
during staging. It does not run Docker. Build the image manually from the
staged directory:

```powershell
Set-Location dist/broker
docker build --file "$PWD/Dockerfile" --tag nictus-broker:latest ../..
```

Run without TLS:

```bash
docker run --rm --publish 8080:8080 nictus-broker
```

Mount certificates read-only and append the TLS arguments:

```bash
docker run --rm --publish 8443:8443 \
  --volume "$PWD/certs:/certs:ro" \
  nictus-broker \
  --bind 0.0.0.0:8443 \
  --tls-cert /certs/broker.pem \
  --tls-key /certs/broker-key.pem
```

### ICE Server Configuration

`--ice-servers` accepts a JSON array using the Gateway `RTCIceServer` fields:

```powershell
broker --ice-servers '[{"urls":["stun:stun.example.com:3478"]}]'
```

For TURN:

```json
[
    {
        "urls": ["turn:turn.example.com:3478"],
        "username": "user",
        "credential": "secret"
    }
]
```

The same list is placed in each session record and becomes the peer
configuration for both Console and Agent.

### TLS

TLS is enabled when both certificate and key are supplied:

```powershell
broker `
  --tls-cert ./certs/broker.pem `
  --tls-key ./certs/broker-key.pem
```

The certificate must cover the host name used by both Console and Agent. TLS is
configured on the tonic server; clients configure trust through tonic's
`ClientTlsConfig`. Agent and Console add an optional private CA certificate to
the web PKI roots.

### Tonic Services

| gRPC service                  | Purpose                                                  |
| ----------------------------- | -------------------------------------------------------- |
| `nictus.gateway.AgentControl` | Register, heartbeat, and snapshot upload                 |
| `nictus.gateway.ConsoleControl` | Discovery, previews, event stream, and Console sessions |
| `nictus.gateway.AgentSession` | Long-lived per-Agent session relay                       |

There are no HTTP or WebSocket route paths. HTTP/2 multiplexing replaces the
previous yamux stream layer.

## Implementation

### Server Composition

`GatewayBroker::new` receives the in-memory application `Service`. Its `serve`
method creates one tonic `Server`, optionally applies `ServerTlsConfig`,
registers the generated Agent and Console services, and runs maintenance on a
five-second interval.

Shutdown is driven by tonic's `serve_with_shutdown` using Ctrl+C.

### Registry

`Service` owns one `RwLock<Registry>` containing:

- Agents by assigned UUID.
- Consoles by numeric connection ID.
- Sessions by assigned UUID.
- Cached JPEG previews and revisions.

An Agent becomes discoverable only after its tonic `AgentSession.Serve` stream
attaches an `AgentLink`. Heartbeats and snapshot uploads update liveness. The
maintenance loop removes Agents whose `last_seen` exceeds `--agent-timeout`.

### Session Validation

The Broker rejects a session when:

- FPS, bitrate, width, or height is zero.
- The Agent is unknown or has no attached relay.
- The Agent already has an active session.
- Codec, resolution, or FPS is outside advertised capabilities.

Valid sessions receive the Broker ICE list and are routed through the Agent's
relay using a session ID.

### Media Boundary

Video and audio do not pass through the Broker. Only discovery, previews, SDP,
ICE, and control-plane events use gRPC.

## Collaborators

| Collaborator  | Interaction                                                |
| ------------- | ---------------------------------------------------------- |
| Agent         | Registration, heartbeat, previews, and session relay       |
| Console       | Discovery events and session signaling over tonic          |
| Gateway       | Tonic services, generated protobuf types, and routing      |
| `nictus-core` | Used indirectly by applications; Broker does not depend on it |

## Invariants and Failure Handling

- TLS certificate and key must be supplied together.
- The Broker serves gRPC control-plane services only; no static web application
  is hosted.
- The reference Broker allows one active session per Agent.
- Session requests cannot bypass advertised capabilities.
- Agent relay disconnection removes associated sessions.
- Preview snapshots are cached in memory and revisioned.
- Media remains peer-to-peer.

## Change Checklist

```powershell
cargo check -p nictus-broker -p nictus-gateway
cargo clippy -p nictus-broker -p nictus-gateway --all-targets -- -D warnings
```

Certificate trust, gRPC connectivity, and multi-process runtime behavior require
validation by the user.

## Related Documents

- [Agent](agent.md)
- [Console](console.md)
- [Gateway](../gateway.md)
- [End-to-end flows](../../architecture/flows.md)
