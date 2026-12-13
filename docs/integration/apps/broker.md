# Broker

> The Broker serves the Console application, terminates optional TLS, coordinates Agent discovery, and bridges control-plane signaling without carrying media.

## Read This When

Read this page before changing Broker startup arguments, HTTP/WebSocket routes, TLS, ICE servers, Agent timeouts, session validation, or preview storage.

## Responsibilities

- Serve Console static files and application routes.
- Expose Console and Agent WebSocket endpoints.
- Maintain in-memory Agent, session, preview, and Console event state.
- Validate Agent capabilities and session requests.
- Bridge Gateway signaling between Console and Agent.
- Remove disconnected or timed-out Agents.
- Optionally terminate HTTPS/WSS.

## Source Map

| Item                         | Path                           |
| ---------------------------- | ------------------------------ |
| Process and HTTP server      | `apps/broker/src/main.rs`      |
| Agent/session registry       | `apps/broker/src/service.rs`   |
| WebSocket connection manager | `apps/broker/src/transport.rs` |
| Axum-to-Gateway transport    | `apps/broker/src/socket.rs`    |
| Gateway services             | `gateway/src/broker.rs`        |
| Container image              | `apps/broker/Dockerfile`       |

## Design

### Configuration

The Broker is configured from command-line arguments:

| Argument          | Default          | Purpose                                     |
| ----------------- | ---------------- | ------------------------------------------- |
| `--bind`          | `127.0.0.1:8080` | HTTP/HTTPS listen address                   |
| `--console-dir`   | Required         | Built Console directory                     |
| `--ice-servers`   | `[]`             | JSON array shared by both peers             |
| `--tls-cert`      | None             | PEM certificate chain; requires `--tls-key` |
| `--tls-key`       | None             | PEM private key; requires `--tls-cert`      |
| `--log-filter`    | `broker=info`    | Tracing filter                              |
| `--agent-timeout` | `35`             | Seconds before an inactive Agent is removed |

### Basic Startup

```powershell
broker --console-dir ./dist/broker/console
```

### Container Image

Build the Console separately:

```bash
yarn build:gateway
yarn build:console
```

Build the Broker image from the repository root because it uses the Gateway
workspace:

```bash
docker build -f apps/broker/Dockerfile -t nictus-broker .
```

Mount the compiled Console directory and run without TLS:

```bash
docker run --rm --publish 8080:8080 \
  --volume "$PWD/apps/console/dist:/app/console:ro" \
  nictus-broker
```

Mount certificates read-only and append the normal TLS arguments:

```bash
docker run --rm --publish 8443:8443 \
  --volume "$PWD/apps/console/dist:/app/console:ro" \
  --volume "$PWD/certs:/certs:ro" \
  nictus-broker \
  --bind 0.0.0.0:8443 \
  --console-dir /app/console \
  --tls-cert /certs/broker.pem \
  --tls-key /certs/broker-key.pem
```

ICE servers are passed with the same `--ice-servers` JSON argument used by the
native executable.

### ICE Server Configuration

`--ice-servers` accepts a JSON array using the Gateway `RTCIceServer` fields:

```powershell
broker `
  --console-dir ./dist/broker/console `
  --ice-servers '[{"urls":["stun:stun.example.com:3478"]}]'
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

HTTPS and WSS are enabled when both certificate and key are supplied:

```powershell
broker `
  --console-dir ./dist/broker/console `
  --tls-cert ./certs/broker.pem `
  --tls-key ./certs/broker-key.pem
```

The certificate must cover the host name used by both the browser and Agent.
Browser trust and Agent CA trust are separate concerns: the Browser trusts the
certificate chain, while the Agent trusts public roots or its configured
`broker.ca-certificate`.

### Generated Development Certificates

`yarn build` stages development certificates:

```text
dist/broker/certs/broker-ca.pem
dist/broker/certs/broker.pem
dist/broker/certs/broker-key.pem
dist/agent/certs/broker-ca.pem
```

The generated certificate covers `localhost` and `127.0.0.1`. The Browser
still requires explicit trust before it stops showing a certificate warning.

### HTTP and WebSocket Routes

| Route                   | Purpose                          |
| ----------------------- | -------------------------------- |
| `GET /`                 | Console entry                    |
| `GET /stream/{session}` | Console stream application route |
| `/assets/*`             | Built Console assets             |
| `/api/console/stream`   | Console Gateway WebSocket        |
| `/api/agent/stream`     | Agent Gateway WebSocket          |

## Implementation

### Server Composition

The Broker builds one Axum router and nests the Gateway API under `/api`.
Without TLS it uses `axum::serve`; with TLS it uses `axum_server` and graceful
shutdown.

### Registry

`Service` owns one `RwLock<Registry>` containing:

- Agents by assigned UUID.
- Consoles by numeric connection ID.
- Sessions by assigned UUID.
- Cached JPEG previews and revisions.

Agent liveness is updated by heartbeats and snapshot uploads. A five-second
maintenance loop removes Agents whose `last_seen` exceeds `--agent-timeout`.

### Session Validation

The Broker rejects a session when:

- FPS, bitrate, width, or height is zero.
- The Agent is unknown or has no attached transport.
- The Agent already has an active session.
- Codec, resolution, or FPS is outside advertised capabilities.

Valid sessions receive the Broker ICE list and are bridged to the Agent Gateway
stream.

### Media Boundary

Video and audio do not pass through the Broker. Only discovery, previews, SDP,
ICE, and control-plane events use HTTP/WebSocket.

## Collaborators

| Collaborator | Interaction                                                |
| ------------ | ---------------------------------------------------------- |
| Agent        | Registration, heartbeat, preview upload, session signaling |
| Console      | Asset delivery, discovery events, session signaling        |
| Gateway      | Protorpc services, yamux streams, public protocol types    |

## Invariants and Failure Handling

- TLS certificate and key must be supplied together.
- The reference Broker allows one active session per Agent.
- Session requests cannot bypass advertised capabilities.
- Agent disconnect or timeout removes associated sessions.
- Preview snapshots are cached in memory and revisioned.
- Media remains peer-to-peer.

## Change Checklist

```powershell
cargo clippy -p nictus-broker -p nictus-gateway --all-targets -- -D warnings
yarn build:console
```

Certificate trust, WebSocket connectivity, and multi-process runtime behavior
require validation by the user.

## Related Documents

- [Agent](agent.md)
- [Console](console.md)
- [Gateway](../gateway.md)
- [End-to-end flows](../../architecture/flows.md)
