# Agent

> The Agent is a headless Windows executable that registers monitor and game
> sources with the Broker and opens either a Core capture session or a bridged
> game session on demand.

## Read This When

Read this page before changing Agent configuration, source registration,
monitor sessions, game bridge launches, signaling relay behavior, or Agent
distribution staging.

## Responsibilities

`nictus-agent`:

- Loads runtime settings from one JSON file.
- Registers configured monitor and game sources with their advertised
  capabilities.
- Captures a selected monitor directly through the shared Core `Nictus`
  runtime.
- Launches a selected game executable and connects to its named-pipe bridge.
- Relays WebRTC signaling in both directions, logs child-reported state and
  error notifications, and ends the relay on terminal `failed` or `closed`
  state.
- Prevents a launched game from surviving a failed bridge startup or closed
  session, and closes the Gateway output when the game exits or its pipe fails.
- Registers with the Broker before reporting heartbeats, then reconnects after
  connection failures.

The Agent does not provide its own window-capture fallback for games. A
configured game is expected to own capture, media encoding, audio, and input
through the bridge protocol. Monitor capture remains implemented inside the
Agent.

## Source Map

| Item                              | Path                                     |
| --------------------------------- | ---------------------------------------- |
| Executable entry and logging      | `app/agent/src/main.rs`                  |
| JSON configuration model          | `app/agent/src/configure.rs`             |
| Example configuration             | `app/agent/agent.json`                   |
| WebSocket transport               | `app/agent/src/service/socket.rs`        |
| Registration and service lifetime | `app/agent/src/service/mod.rs`           |
| Session creation and signaling    | `app/agent/src/service/session/mod.rs`   |
| Game launch and pipe relay        | `app/agent/src/service/session/child.rs` |
| Gateway/Core type conversion      | `app/agent/src/service/compatible.rs`    |
| Named-pipe protocol               | `crates/agent-bridge/src/lib.rs`         |
| Bridge protocol DTOs              | `crates/agent-bridge/src/protocol.rs`    |

## Design

### Configuration

The Agent reads `./agent.json` by default. Use `--config` for another path:

```powershell
agent.exe
agent.exe --config D:\Nictus\agent.json
```

The repository includes a sample at `app/agent/agent.json`:

```json
{
    "id": "test",
    "name": "test agent",
    "log": {
        "enabled": true,
        "target": "stdio",
        "level": "info"
    },
    "broker": {
        "url": "http://localhost:8080"
    },
    "graphics": {
        "adapter": "auto"
    },
    "sources": [
        {
            "type": "monitor",
            "cursor": false,
            "drawBorder": false,
            "capabilities": {
                "codecs": ["av1"],
                "resolutions": ["1920x1200"],
                "frameRates": [60, 30],
                "bitrateKbps": [3000, 5000, 8000]
            }
        },
        {
            "type": "game",
            "name": "Test",
            "executable": "C:/Games/GameA.exe",
            "arguments": ["-fullscreen"],
            "capabilities": {
                "codecs": ["av1"],
                "resolutions": ["1920x1200"],
                "frameRates": [60, 30],
                "bitrateKbps": [3000, 5000, 8000]
            }
        }
    ],
    "codecs": [
        { "codec": "av1", "encoder": "av1_nvenc" },
        { "codec": "hevc", "encoder": "hevc_nvenc" },
        { "codec": "avc", "encoder": "h264_nvenc" }
    ]
}
```

| Field          | Purpose                                                                    |
| -------------- | -------------------------------------------------------------------------- |
| `id`           | Stable Agent identifier used for Broker registration.                      |
| `name`         | Human-readable Agent name shown by the Console.                            |
| `log`          | Enables tracing, selects `stdio`/`eventlog`, and sets the maximum level.   |
| `broker`       | Broker base URL and optional `caCertificate` PEM path.                     |
| `graphics`     | Core adapter selector; `auto` lets Core choose.                            |
| `sources`      | Monitor and game entries, each with its own capability lists.              |
| `codecs`       | Global exact codec/encoder pairs exposed by this Agent.                    |

The Agent derives the `/api/agent/stream` WebSocket URL from `broker.url` and
maps `http`/`https` to `ws`/`wss`. Logging is disabled when `log.enabled` is
false. JSON parsing is strict about field types but ignores unknown fields;
semantic constraints are checked when a source is registered or opened.

Monitor entry order follows the JSON array. A monitor without `name` selects
the current primary display. A configured `name` must match the Windows
monitor's GDI device name when the session is opened. Each source receives a
new UUID while the configuration is deserialized, so its identifier remains
stable across reconnects in one Agent process but changes after restart.

Game `executable` and `arguments` are passed directly to process creation.
`audio` defaults to false. Game entries may be mixed with monitor entries.

### Broker Connection

The service creates one WebSocket transport, starts the Gateway session
service, and registers the complete Agent record. It then sends an `Active`
heartbeat every two seconds. A WebSocket Ping is emitted every twenty seconds
as a control frame and never enters the Gateway binary stream.

When the endpoint closes, the session service and heartbeat task are aborted
together. The outer loop waits five seconds and creates a fresh connection
while reusing the Core runtime and named-pipe listener.

### Session Opening

The Broker permits one active session per Agent and sends the selected source
ID, codec, resolution, frame rate, minimum/target/maximum bitrate, and optional
ICE server. The Agent resolves the exact encoder from its global `codecs`
configuration and builds a Core `MediaSessionConfig` with:

- the three bitrate values supplied by the Console, without deriving or
  clamping them again;
- no configurable ICE candidate pool; candidates always belong to the current
  peer connection;
- no initial local offer, because the Console is the WebRTC offerer.

A monitor source creates a Core `CaptureMediaSession` directly. It uses the
configured cursor, border, audio, and input flags and sends outbound signals
through the Gateway session output stream.

A game source calls `ChildLauncher::create_child`. The Agent launches the
executable with `kill_on_drop`, waits up to 30 seconds for a bridge connection
whose client PID equals the launched process, and waits up to another 30
seconds for the startup result. Any failure drops the process handle and
  terminates the game. After startup, the relay forwards Gateway signals to the
  bridge, queues bridge-generated WebRTC signals for the Gateway session, and
  logs bridge-generated state and error messages. A terminal `failed` or
  `closed` state ends the relay and drops the child process handle.

The relay also awaits the game process. Process exit ends the relay, drops the
Gateway signaling sender, and closes the RPC output stream; the Broker then
finishes the session. Dropping the Agent-side session aborts the relay, which
drops the process handle and requests termination.

### Named-Pipe Bridge

`nictus-agent-bridge` uses one process-wide pipe name:

`\\.\pipe\nictus-agent-bridge`.

`BridgeServer::new` creates the first instance exclusively, so only one Agent
bridge listener can exist at a time. `accept` creates the replacement pipe
instance before waiting for the next child. The Agent correlates each accepted
connection with its launched process by PID.

Every wire message is UTF-8 JSON preceded by a four-byte big-endian payload
length. Before startup completes, the Agent sends a private session
configuration and waits for a private success/failure result. After startup,
`Message` carries WebRTC signals, media state changes, or error text. Separate
reader and writer tasks share a close signal, and EOF or an I/O error in one
direction stops the other.

The accept loop logs an error and retries after 500 ms instead of terminating
after the first accept failure.

## Implementation

### Registration

`BrokerService::connect` enumerates active displays so an unnamed monitor source
can use the primary display's friendly name. It then registers the configured
`id`, `name`, and all sources. A source with no monitor available fails
registration instead of indexing an empty display list.

Registration completes before the heartbeat loop starts. The Gateway session
service task is spawned before registration so a session opened immediately
after the registration response can be routed.

### Signaling Conversion

`service::compatible` converts both Gateway and bridge protocol DTOs to and
from their Core equivalents. Core continues to own WebRTC and media state;
Gateway owns the RPC-facing types, and `nictus-agent-bridge` owns its
Core-independent pipe protocol types.

### Logging

When logging is enabled, `stdio` logs go to standard error and `eventlog` uses
the Windows Application event log with a source name derived from the Agent
name. Both targets apply the configured `log.level` filter, except that
`protorpc` is capped at `warn` so its informational lifecycle logs are not
emitted. Protorpc warnings and errors remain visible when allowed by
`log.level`.

## Collaborators

| Collaborator    | Interaction                                                      |
| --------------- | ---------------------------------------------------------------- |
| Broker          | Registration, heartbeat, session requests, and signaling stream  |
| `nictus-core`   | Monitor WGC capture and Agent-owned media session                |
| Game executable | Bridge-aware process that owns game capture and media session    |
| `agent-bridge`  | Length-prefixed JSON transport over a Windows named pipe         |
| Console         | Selects a registered source and supplies WebRTC signaling        |

## Invariants and Failure Handling

- All Agent settings come from one JSON file; monitor and game source IDs are
  generated during deserialization and remain stable for that process.
- The Broker enforces one active session per Agent.
- Monitor sessions capture the primary display or the configured GDI device.
- Game sessions do not fall back to Agent-owned WGC capture.
- A launched game is owned by the relay with `kill_on_drop`, so timeout,
  handshake failure, bridge failure, or Agent-side session close terminates it.
- A process exit or bridge failure closes the Gateway output stream instead of
  leaving a silently stalled session.
- A game-reported terminal session state closes the relay instead of leaving
  an unusable child process alive.
- The pipe listener retries accept failures and marks the bridge connection as
  closed on EOF in either the length prefix or payload.
- No game process starts during registration.
- No capture or USB/IP device is probed during compilation or static checks.

## Change Checklist

```powershell
cargo check -p nictus-agent-bridge -p nictus-agent
cargo clippy -p nictus-agent-bridge -p nictus-agent --all-targets --no-deps -- -D warnings
```

Window capture, game plugin interoperability, audio, input, and process
termination require validation on a Windows desktop.

## Related Documents

- [Broker](IntegrationAppsBroker.md)
- [Console](IntegrationAppsConsole.md)
- [Gateway](IntegrationGateway.md)
- [Native sender overview](CoreSenderOverview.md)
- [Architecture flows](ArchitectureFlows.md)
