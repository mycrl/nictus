# Broker

> The Broker serves the Console application, terminates optional TLS, coordinates Agent discovery, and bridges control-plane signaling without carrying media.

## Read This When

Read this page before changing Broker startup arguments, HTTP/WebSocket routes,
TLS, ICE configuration, Agent timeouts, source validation, or session validation.

## Responsibilities

- Serve Console static files and application routes.
- Expose Console and Agent WebSocket endpoints.
- Maintain in-memory Agent, source, session, and Console event state.
- Validate Source capabilities and session requests.
- Bridge Gateway signaling between Console and Agent.
- Remove disconnected or timed-out Agents.
- Optionally terminate HTTPS/WSS.

## Source Map

| Item                         | Path                          |
| ---------------------------- | ----------------------------- |
| Process and HTTP server      | `app/broker/src/main.rs`      |
| Agent/session registry       | `app/broker/src/service.rs`   |
| WebSocket connection manager | `app/broker/src/transport.rs` |
| Axum-to-Gateway transport    | `app/broker/src/socket.rs`    |
| Gateway services             | `crates/gateway/src/broker.rs` |
| Gateway protocol types       | `crates/gateway/src/lib.rs`    |
| Container image              | `app/broker/Dockerfile`       |

## Design

### Configuration

The Broker is configured from command-line arguments:

| Argument          | Default                     | Purpose                                     |
| ----------------- | --------------------------- | ------------------------------------------- |
| `--bind`          | `127.0.0.1:8080`            | HTTP/HTTPS listen address                   |
| `--console-dir`   | Required                    | Built Console directory                     |
| `--ice-server`    | None                        | JSON object shared by both peers             |
| `--tls-cert`      | None                        | PEM certificate chain; requires `--tls-key` |
| `--tls-key`       | None                        | PEM private key; requires `--tls-cert`      |
| `--log-filter`    | `broker=info,protorpc=warn` | Tracing filter                              |
| `--agent-timeout` | `35`                        | Seconds before an inactive Agent is removed |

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
docker build -f app/broker/Dockerfile -t nictus-broker .
```

Mount the compiled Console directory and run without TLS:

```bash
docker run --rm --publish 8080:8080 \
  --volume "$PWD/app/console/dist:/app/console:ro" \
  nictus-broker
```

Mount certificates read-only and append the normal TLS arguments:

```bash
docker run --rm --publish 8443:8443 \
  --volume "$PWD/app/console/dist:/app/console:ro" \
  --volume "$PWD/certs:/certs:ro" \
  nictus-broker \
  --bind 0.0.0.0:8443 \
  --console-dir /app/console \
  --tls-cert /certs/broker.pem \
  --tls-key /certs/broker-key.pem
```

ICE configuration is passed with the same `--ice-server` JSON argument used by
the native executable.

### ICE Server Configuration

`--ice-server` accepts one JSON object using the Gateway `RTCIceServer` fields.
Multiple endpoints that share the same username and credential can be placed in
its `urls` array:

```powershell
broker `
  --console-dir ./dist/broker/console `
  --ice-server '{"urls":["stun:stun.example.com:3478"]}'
```

For TURN:

```json
{
    "urls": ["turn:turn.example.com:3478"],
    "username": "user",
    "credential": "secret"
}
```

The same configuration is placed in the Broker-to-Agent session request header
and the Broker-to-Console response header.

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

### Distributing Certificates

The build does not generate development certificates. Provide the certificate
chain and private key separately when starting the Broker, and configure the
Agent with the private CA certificate when the chain is not signed by a public
root. The Browser must also trust the chain before it stops showing a
certificate warning.

### HTTP and WebSocket Routes

| Route                   | Purpose                          |
| ----------------------- | -------------------------------- |
| `GET /`                 | Console entry                    |
| `GET /stream`           | Console stream application route |
| `GET /stream/{session}` | Console nested stream route      |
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

- Agents by their Agent-generated identifiers.
- Consoles by numeric connection ID.
- Sessions by assigned UUID.

Agent liveness is updated by heartbeats. A five-second maintenance loop removes
Agents whose `last_seen` exceeds `--agent-timeout`. WebSocket Ping/Pong control
frames are also sent periodically by the Broker and are handled by the
WebSocket layer, independently from Gateway binary messages. Disconnect and
timeout removal broadcast an `unspecified` Agent state so Consoles refresh their
Agent list.

The Registry also owns each Agent's live session status. Opening a session
reserves the Agent and broadcasts `AgentState.status_code = occupied`; finishing
or failing that session restores `status_code = available`. An Agent
registration starts as `available`; disconnect and timeout events publish
`unspecified`. Host system-state heartbeats only update `systemStatus`, so an
Agent heartbeat cannot overwrite Broker-managed `status_code`.

### Session Validation

The Console sends `agentId`, `sourceId`, `codec`, `resolution`, `frameRate`,
`minBitrateKbps`, `bitrateKbps`, and `maxBitrateKbps` in the `OpenSession`
request header. The Broker rejects a session when:

- Any identifier is empty, the frame rate is zero, a bitrate is zero, the range
  does not satisfy `min <= target <= max`, or a resolution dimension is zero.
- The Agent is unknown or has no attached transport.
- The selected Source is not exposed by the Agent.
- The codec, resolution, frame rate, or target bitrate is not listed in that
  Source's advertised capabilities.
- The Agent already has an active session.

Agent registration is rejected unless every advertised Source has a non-empty
codec list and non-empty lists of positive resolutions, frame rates, and
bitrates.

Valid sessions receive the Broker ICE configuration in both session headers.
The signaling stream itself carries only SDP and ICE events.

An Agent may advertise multiple Sources, but the Broker permits only one active
session per Agent. Another Source cannot start until the active session stream
closes and the Agent confirms that its media session has finished releasing
resources. Active session details are Broker-internal and are not exposed
through a `ListSessions` RPC; Consoles receive only `AgentState.status_code`.
The availability check and reservation are performed under the same registry
write lock, so two simultaneous Console requests cannot both acquire the Agent.

### Media Boundary

Video and audio do not pass through the Broker. Only discovery, SDP, ICE, and
control-plane events use HTTP/WebSocket.

## Collaborators

| Collaborator | Interaction                                                |
| ------------ | ---------------------------------------------------------- |
| Agent        | Registration, heartbeat, session signaling                  |
| Console      | Asset delivery, discovery events, session signaling        |
| Gateway      | Protorpc services, yamux streams, public protocol types    |

## Invariants and Failure Handling

- TLS certificate and key must be supplied together.
- The reference Broker allows one active session per Agent.
- Switching between Sources requires closing the current session first.
- Session requests cannot bypass a Source's advertised codec, resolution,
  frame-rate, and bitrate lists.
- Agent disconnect or timeout removes associated sessions.
- Media remains peer-to-peer.

## Change Checklist

```powershell
cargo clippy -p nictus-broker -p nictus-gateway --all-targets -- -D warnings
yarn build:console
```

Certificate trust, WebSocket connectivity, and multi-process runtime behavior
require validation by the user.

## Related Documents

- [Agent](IntegrationAppsAgent.md)
- [Console](IntegrationAppsConsole.md)
- [Gateway](IntegrationGateway.md)
- [End-to-end flows](ArchitectureFlows.md)
