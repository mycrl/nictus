# Agent

> The Agent is one headless Windows executable that exposes desktop capture
> and a catalog of launchable games, and runs at most one session at a time.

## Read This When

Read this page before changing Agent configuration, game registration, WGC
window capture, Unreal bridge routing, process supervision, or distribution
staging.

## Responsibilities

`nictus-agent`:

- Loads all runtime settings from one TOML file.
- Optionally exposes primary-display capture as a desktop target.
- Registers one Agent with its desktop/game target capabilities.
- Launches a game only when a Console opens a session for that game.
- Uses Agent-owned WGC window capture for ordinary games.
- Uses the Unreal bridge for games explicitly marked as bridge-integrated.
- Maintains a heartbeat and reconnects after Broker connection failures.
- Runs each requested media Session on a dedicated thread and current-thread
  Tokio runtime.
- Kills the launched game when its Session closes or fails.

Desktop capture is optional and controlled by `capture.monitor.enabled`. The
Agent does not upload preview snapshots.

## Source Map

| Item                              | Path                        |
| --------------------------------- | --------------------------- |
| Executable entry                  | `app/agent/src/main.rs`     |
| TOML configuration and defaults   | `app/agent/src/config.rs`   |
| Example configuration             | `app/agent/agent.toml`      |
| Broker registration and routing   | `app/agent/src/broker.rs`   |
| WGC desktop/game session adapter  | `app/agent/src/session.rs`  |
| Game catalog and integration mode | `app/agent/src/game/mod.rs` |
| Bridge-backed game launch         | `app/agent/src/game/instance.rs` |
| WGC bridge client                 | `app/agent/src/game/bridge.rs` |
| Process, Job Object, and window activation | `app/agent/src/game/process.rs` |
| Bridge Gateway session mapping    | `app/agent/src/game/session.rs` |

## Design

### Configuration File

The Agent reads `agent.toml` beside `agent.exe` by default; use `--config` or
`-c` for another TOML file:

```powershell
agent.exe
agent.exe --config D:\Nictus\agent.toml
```

The repository includes a complete sample at `app/agent/agent.toml`:

```toml
name = "Nictus Game Agent"

codecs = [
    { codec = "avc", encoder = "h264_nvenc" },
    { codec = "hevc", encoder = "hevc_nvenc" },
    { codec = "av1", encoder = "av1_nvenc" },
]

[log]
enabled = true
output = "stdio"
filter = "info"

[broker]
url = "http://localhost:8080"
# ca-certificate = "./certs/broker-ca.pem"
heartbeat-interval = 10
reconnect-interval = 5

[graphics]
adapter = "auto"

[capture.monitor]
enabled = true
cursor = false
draw-border = false
resolutions = [
    { width = 1920, height = 1080 },
    { width = 1280, height = 720 },
]
frame-rates = [30, 60]
audio = true
# audio-device = "Speakers (Realtek(R) Audio)"
input = true

[[capture.games]]
id = "game-a"
name = "Game A"
executable = 'C:\Games\GameA.exe'
arguments = ["-fullscreen"]
integration = "wgc"

[[capture.games]]
id = "game-b"
name = "Game B"
executable = 'C:\Games\GameB.exe'
integration = "unrealBridge"
```

| Section                | Purpose                                                              |
| ---------------------- | -------------------------------------------------------------------- |
| `name`                 | Name shown for the Agent node.                                       |
| `codecs`               | Advertised codecs and optional exact encoder names.                  |
| `log`                  | `enabled`, `output` (`stdio`/`eventlog`), and `filter`.              |
| `broker`               | Base URL, optional private CA, heartbeat, and reconnect interval.    |
| `graphics`             | DXGI adapter selection for WGC media.                                |
| `capture.monitor`      | Optional desktop target, cursor, border, resolutions/FPS, audio, and input. |
| `capture.games`        | Launchable games, arguments, paths, and per-game integration mode.   |

`broker.url` uses `http`/`https`; the WebSocket endpoint derives `ws`/`wss`.
`broker.ca-certificate` and every `capture.games[].executable` accept absolute
paths or paths relative to the configuration file. Unknown fields and invalid
values fail startup instead of being ignored.

The executable embeds a `requireAdministrator` manifest. Launching `agent.exe`
from a normal shell prompts for UAC and starts it with administrator privileges;
launching it from an already elevated shell does not prompt again.

`capture.monitor.enabled` defaults to `true`. Disable it for a game-only Agent.
At least one desktop or game target must remain available, and both target
types use the configured codecs, resolutions, and frame rates.

### Game Integration Modes

Each game is advertised with one of two integration modes:

- `wgc`: default. The Agent launches the executable without bridge variables,
  waits for a visible top-level window owned by its Job Object process tree,
  focuses that window, and streams it through Agent-owned Core WGC capture.
- `unrealBridge`: selected with `integration = "unrealBridge"` on one game
  entry. The Agent creates a private Named Pipe, passes `NICTUS_BRIDGE_PIPE` and
  `NICTUS_BRIDGE_TOKEN`, validates the plugin handshake, and forwards only
  session control and WebRTC signaling. The Unreal plugin owns capture, D3D12
  texture delivery, audio, input, and WebRTC.

Game IDs are stable and unique within the Agent. The Agent advertises a complete
`AgentGame` entry, including integration mode and video capabilities, through
one Broker registration. No game process is started during registration.

### Session Lifecycle

- The Broker permits one active session per Agent; the Agent also keeps a local
  one-permit semaphore.
- A desktop Session captures the primary display directly and does not launch
  a process. Games remain unavailable until that Session closes.
- Opening a Session launches only the selected game and assigns it to a Win32
  Job Object with `KILL_ON_JOB_CLOSE`.
- WGC sessions capture only the selected top-level game window, not the whole
  display. The Agent detects process exit and window closure while the session
  runs.
- Closing or failing a Session, losing the Broker connection, or terminating
  the Agent releases capture and kills the launched game.
- Another desktop or game target can be selected only after the previous
  Session and game process have fully ended.

## Implementation

### Registration

The Agent creates `VideoCapabilities` from configured codecs, resolutions, and
frame rates. Registration includes those capabilities for desktop when
`capture.monitor.enabled` is true and for every configured game. It reconnects
after transport errors using the configured interval.

### WGC Desktop Sessions

A desktop Session selects the primary active display and creates the same
Core capture-backed media Session used for games, with the monitor as the WGC
target. It does not start a game process. Process and window liveness polling
is skipped because no owned process or window exists.

### WGC Game Sessions

The WGC runtime lazily creates one shared `Nictus` instance. A dedicated
session thread:

1. Waits up to 30 seconds for a visible top-level window in the game process
   tree.
2. Fails and kills the process if the game exits or no window appears.
3. Activates the window and creates a Core capture-backed media session using
   that window as the WGC target.
4. Maps Broker signals to Core signals and Core signals back to the Broker.
5. Polls process and window liveness while the session is active.

WGC video is captured in BGRA, converted through D3D11 Video Processor, encoded
by Core, and sent peer-to-peer over WebRTC. Existing Core input and system audio
paths are used. Audio is output-loopback rather than isolated to the game
process.

### Unreal Bridge Sessions

The bridge path creates an owner-only Named Pipe server and launches the game
with its one-time token. It validates `bridge.hello` and `bridge.describe`,
checks the selected codec against both Agent configuration and plugin
capabilities, then opens `session.open`. Console offers, answers, and ICE
candidates cross the pipe as JSON-RPC; media never crosses the pipe.

## Collaborators

| Collaborator   | Interaction                                                        |
| -------------- | ------------------------------------------------------------------ |
| Broker         | Registration, heartbeat, session signaling, occupancy updates      |
| `nictus-core`  | WGC desktop/window capture, conversion, encoding, audio, input, WebRTC |
| Unreal plugin  | Bridge handshake and game-owned Core media session                 |
| Game executable | Launched once per selected session and terminated with that session |
| Console        | Selects desktop or one game and its video settings                 |

## Invariants and Failure Handling

- All Agent runtime settings come from one TOML configuration file.
- At least desktop or one unique game must be configured.
- Desktop capture is exposed only when `capture.monitor.enabled` is true.
- Only one desktop or game target may own a Session at a time.
- Desktop Sessions capture the primary monitor; WGC game Sessions capture only
  the selected game window.
- A bridge game must complete the authenticated handshake before signaling.
- A launched game is always owned by a kill-on-close Job Object.
- The ICE candidate pool size is fixed at 4 in the Agent.
- A failed launch, missing window, closed window, process exit, Broker
  disconnect, or Session close releases all capture and process resources.
- The Agent requests administrator privileges during process startup so games
  with elevated manifests can inherit them without per-game `runas`; per-game
  elevation would break Job Object ownership and the bridge environment
  contract.
- Session interruption can leave the game terminated; it is not resumed
  automatically.

## Change Checklist

```powershell
cargo check -p nictus-agent
cargo clippy -p nictus-agent --all-targets --no-deps -- -D warnings
node build.ts build --debug --skip-console
```

Window capture, input, audio, and plugin interoperability require validation on
a Windows machine with an interactive desktop.

## Related Documents

- [Broker](broker.md)
- [Console](console.md)
- [Gateway](../gateway.md)
- [Unreal Agent Bridge](../../core/sender/unreal-agent-bridge.md)
- [Architecture flows](../../architecture/flows.md)
