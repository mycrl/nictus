# Agent

> The Agent loads `agent.toml`, registers with a Broker, advertises validated capabilities, and runs each media session on a dedicated thread.

## Read This When

Read this page before changing Agent configuration, startup, reconnects, capability advertisement, snapshots, or per-session runtime ownership.

## Responsibilities

- Load and validate `agent.toml`.
- Initialize `nictus-core` and create the shared `Nictus` graphics instance.
- Validate configured codecs and encoders on the selected Graphics device.
- Connect to the Broker control plane.
- Register capabilities and send heartbeats.
- Reconnect after Broker connection loss.
- Upload optional desktop previews.
- Run each Gateway media session on its own thread.

## Source Map

| Item                       | Path                                                |
| -------------------------- | --------------------------------------------------- |
| Process entry              | `apps/agent/src/main.rs`                            |
| Registration and reconnect | `apps/agent/src/agent.rs`                           |
| Session adapter            | `apps/agent/src/session.rs`                         |
| Configuration              | `apps/agent/src/config.rs`, `apps/agent/agent.toml` |
| WebSocket transport        | `apps/agent/src/transport.rs`                       |
| Preview monitor            | `apps/agent/src/monitor.rs`                         |
| Gateway/core conversion    | `apps/agent/src/bridge.rs`                          |

## Design

### Configuration Source

The Agent reads one TOML file. Its default path is `./agent.toml`:

```powershell
agent --config ./agent.toml
```

`--log-filter` overrides the default tracing filter.

All relative file paths in the configuration are resolved from the Agent
process working directory.

### Configuration Reference

```toml
[broker]
address = "http://127.0.0.1:8080"
# ca-certificate = "./certs/broker-ca.pem"
name = "Nictus Agent"
heartbeat-seconds = 10
reconnect-seconds = 3

[graphics]
adapter = "auto"

[capture]
# monitor = "\\\\.\\DISPLAY1"
cursor = false
draw-border = false
resolutions = [{ width = 1920, height = 1080 }]
frame-rates = [30, 60]

[snapshot]
enabled = true
interval = 60

[audio]
enabled = true
# device = "Speakers"

[input]
enabled = true

[streaming]
ice-candidate-pool-size = 4
codecs = ["h264", "hevc", "av1"]

[streaming.encoders]
# h264 = "h264_nvenc"
# hevc = "hevc_nvenc"
# av1 = "av1_nvenc"
```

### Broker Connection

| Field               | Behavior                                                |
| ------------------- | ------------------------------------------------------- |
| `address`           | `http://` becomes `ws://`; `https://` becomes `wss://`  |
| `ca-certificate`    | Optional private-CA PEM file; requires an HTTPS address |
| `name`              | Human-readable name shown to Consoles                   |
| `heartbeat-seconds` | Registration heartbeat interval                         |
| `reconnect-seconds` | Delay before attempting another Broker connection       |

The Agent adds `/api/agent/stream` to the derived WebSocket URL.

### Graphics Selection

`graphics.adapter` accepts:

- `auto`: probe hardware adapters and prefer the best usable video encoders.
- `default` or `system-default`: use the Windows default D3D11 device.
- Any other text: case-insensitive DXGI adapter-name substring, such as
  `NVIDIA` or `Intel`.

The selected device is shared by capture, conversion, and encoding for the
entire Agent process.

### Capture and Streaming

| Section                             | Purpose                                                           |
| ----------------------------------- | ----------------------------------------------------------------- |
| `capture.monitor`                   | Friendly or device monitor name; omitted uses the primary display |
| `capture.cursor`                    | Include the Windows cursor in WGC output                          |
| `capture.draw-border`               | Draw the WGC capture border                                       |
| `capture.resolutions`               | Output resolutions advertised to Consoles                         |
| `capture.frame-rates`               | Output frame rates advertised to Consoles                         |
| `streaming.codecs`                  | Codecs advertised after encoder validation                        |
| `streaming.encoders`                | Optional exact FFmpeg encoder override per codec                  |
| `streaming.ice-candidate-pool-size` | Candidates gathered before local descriptions                     |

Explicit encoder names must be available on the selected Graphics device.
Configuring an encoder for a disabled codec is rejected.

### Optional Services

| Section    | Behavior                                                                                  |
| ---------- | ----------------------------------------------------------------------------------------- |
| `snapshot` | Periodically uploads previews; `interval` is in seconds and must be non-zero when enabled |
| `audio`    | Enables WASAPI output-loopback capture and optional device selection                      |
| `input`    | Enables Console keyboard and mouse injection through USB/IP                               |

USB input requires usbip-win2 and its signed driver. Disable `input.enabled` when
USB/IP is unavailable.

### TLS

For a Broker with a certificate from a private CA:

```toml
[broker]
address = "https://127.0.0.1:8080"
ca-certificate = "./certs/broker-ca.pem"
```

The certificate must be valid for the Broker host name. Public roots remain
trusted; `ca-certificate` adds a private trust anchor.

The staged Agent directory does not include a CA certificate. Place the CA
certificate used by the private chain in the location referenced by
`broker.ca-certificate`, for example:

```text
dist/agent/certs/broker-ca.pem
```

## Implementation

### Startup

```text
parse CLI and tracing filter
  -> load and validate agent.toml
  -> nictus_core::initialize()
  -> create Nictus
  -> agent run loop
  -> drop Nictus
  -> nictus_core::shutdown()
```

The high-performance NVIDIA Optimus and AMD PowerXpress preference symbols are
exported by the executable, but explicit `graphics.adapter` selection still
decides the DXGI device when it succeeds.

### Capability Validation

Before registration, the Agent checks:

- Codec list is non-empty and every codec has a usable encoder.
- Resolutions are non-empty, positive, and even.
- Frame rates are non-empty and within `1..=1000`.
- Explicit encoder names match detected implementations.
- Snapshot interval is valid when enabled.
- A configured private CA exists and is used with HTTPS.

The Agent deduplicates configured resolutions and frame rates before
advertising them.

### Session Execution

`AgentMediaSession::spawn` creates one thread and one current-thread Tokio
runtime per session. The thread builds a `DesktopMediaSession`, consumes remote
Gateway signals, and forwards local SDP/ICE through `SessionSignaling`.

The shared `Nictus` instance remains outside the per-session runtime.

## Collaborators

| Collaborator  | Interaction                                                           |
| ------------- | --------------------------------------------------------------------- |
| Broker        | Registration, heartbeat, preview upload, session signaling            |
| `nictus-core` | Shared Graphics, desktop capture, codecs, WebRTC, input               |
| Gateway       | Capability and signaling types                                        |
| Console       | Consumes advertised capabilities and connects to the selected session |

## Invariants and Failure Handling

- Advertised codecs, resolutions, and frame rates must be usable by core.
- The same shared Graphics device is used for every Agent session.
- Capture-backed sessions require hardware encoding.
- One session runtime does not serialize work for another session.
- Broker connection failure triggers reconnect after the configured delay.
- `nictus_core::shutdown()` runs only after `Nictus` is dropped.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-agent -p nictus-core --all-targets -- -D warnings
```

Adapter selection, capture, audio, TLS trust, and USB/IP attachment require
runtime validation by the user.

## Related Documents

- [Broker](broker.md)
- [Native desktop media session](../../core/sender/sdk/desktop-session.md)
- [End-to-end flows](../../architecture/flows.md)
- [Gateway](../gateway.md)
