# Agent

> The Agent is one headless Windows executable configured entirely through command-line options.

## Read This When

Read this page before changing Agent arguments, startup, Broker registration, preview uploads, media-session ownership, or distribution staging.

## Responsibilities

`nictus-agent`:

- Parses all runtime settings directly from its command line.
- Initializes `nictus-core` and creates one shared `Nictus` instance.
- Registers its codec, resolution, and frame-rate capabilities with the Broker.
- Maintains a heartbeat and reconnects after Broker connection failures.
- Uploads periodic preview snapshots.
- Runs each requested media Session on its own thread and current-thread Tokio runtime.

The Agent is a normal user-mode process. It does not read a configuration file,
install or run as a Windows service, enumerate Windows Sessions, or supervise
child processes.

## Source Map

| Item                              | Path                    |
| --------------------------------- | ----------------------- |
| Executable entry and arguments    | `app/agent/src/main.rs` |
| Broker registration and reconnect | `app/agent/src/broker.rs` |
| Media-session adapter             | `app/agent/src/session.rs` |
| Display selection and previews    | `app/agent/src/monitor.rs` |

## Design

### Command Line

```powershell
nictus-agent.exe `
  --name "Nictus Agent" `
  --broker-url http://127.0.0.1:8080 `
  --graphics-adapter auto `
  --capture-resolutions 1920x1080,1280x720 `
  --capture-frame-rates 30,60 `
  --stream-codecs avc=h264_nvenc,hevc=hevc_nvenc,av1=av1_nvenc `
  --audio true `
  --input true
```

| Option                             | Purpose                                                                  |
| ---------------------------------- | ------------------------------------------------------------------------ |
| `--name`                           | Name shown to Consoles.                                                   |
| `--log`                            | Enable tracing output.                                                    |
| `--log-output`                     | Select `stdio` or `eventlog`.                                             |
| `--log-filter`                     | Maximum tracing level such as `warn`, `info`, or `debug`.                 |
| `--broker-url`                     | Broker base URL; the WebSocket endpoint uses the derived `ws` or `wss`.   |
| `--broker-ca-certificate`          | Optional private CA certificate for an HTTPS Broker.                      |
| `--broker-heartbeat-interval`      | Heartbeat period in seconds.                                              |
| `--broker-reconnect-interval`      | Delay before retrying a lost Broker connection.                           |
| `--graphics-adapter`               | `auto`, `default`, or a case-insensitive adapter-name substring.          |
| `--capture-monitor`                | Display device or friendly name; omitted selects the primary display.     |
| `--capture-cursor`                 | Include the cursor in WGC frames.                                         |
| `--capture-draw-border`            | Draw the WGC capture border.                                              |
| `--capture-resolutions`            | Comma-separated resolutions advertised to Consoles.                       |
| `--capture-frame-rates`            | Comma-separated frame rates advertised to Consoles.                       |
| `--audio`                          | Enable WASAPI output-loopback capture.                                    |
| `--audio-device`                   | Output device name; omitted uses the Windows default endpoint.            |
| `--input`                          | Allow Console mouse and keyboard injection through USB/IP.                |
| `--stream-ice-candidate-pool-size` | Candidates gathered before the offer is sent.                             |
| `--stream-codecs`                  | Comma-separated codec IDs with optional exact encoder names.              |

Run `nictus-agent.exe --help` to inspect the complete generated option list and
defaults.

### Broker Lifecycle

The Agent derives `/api/agent/stream` from `--broker-url`, connects with a
WebSocket, and registers the configured codecs together with deduplicated
resolutions and frame rates. It maintains a heartbeat task and enters a
reconnect loop after a failed connection.

A background task captures the selected monitor, scales the preview to at most
480 by 300, encodes JPEG, and uploads it through the registered Agent client.
Preview upload failures are logged without stopping registration or media
Sessions.

### Distribution Output

`node build.js build` stages the Agent and its runtime dependencies into
`dist/agent`:

```text
dist/agent/
    nictus-agent.exe
    <runtime DLLs>
```

There is no configuration file, installer, Windows service, or child worker
executable in the distribution.

## Implementation

### Startup

```text
nictus-agent.exe [command-line options]
  -> initialize tracing
  -> initialize nictus-core
  -> create one Nictus instance with the selected adapter policy
  -> register with the Broker and enter the reconnect loop
```

### Media Sessions

`AgentMediaSession::spawn` creates one named thread and one current-thread Tokio
runtime for each Broker-requested media Session. The shared `Nictus` instance
remains outside those session runtimes.

The session adapter maps Gateway signals to core signals, configures capture,
audio, input, and encoder selection from parsed arguments, and forwards local
WebRTC signals into the Agent connection. Core owns WGC capture, D3D11
conversion, hardware encoding, audio capture, USB/IP input, and WebRTC media.

## Collaborators

| Collaborator  | Interaction                                                           |
| ------------- | --------------------------------------------------------------------- |
| Broker        | Registration, heartbeat, preview upload, and session signaling.       |
| `nictus-core` | Capture, conversion, encoding, audio, input, and WebRTC media.        |
| Gateway       | Capability types, signal types, and session stream adaptation.        |
| Console       | Selects advertised capabilities and opens a media Session.            |

## Invariants and Failure Handling

- All Agent runtime settings come directly from command-line arguments.
- One `Nictus` instance shares one graphics device across all media Sessions.
- A Broker disconnect closes active session streams and enters the reconnect
  loop.
- Snapshot failures do not stop Broker registration or media Sessions.
- Process lifecycle, restart policy, and session selection belong to the
  process launcher or operator.
- Secure desktop and UAC capture are outside the Agent's current scope.

## Change Checklist

```powershell
cargo check -p nictus-agent
cargo clippy -p nictus-agent --all-targets --no-deps -- -D warnings
node build.js build --debug --skip-console
```

Broker connectivity, GPU capture, audio, and input require validation on a
Windows machine with an interactive desktop.

## Related Documents

- [Broker](broker.md)
- [Gateway](../gateway.md)
- [Architecture flows](../../architecture/flows.md)
- [Build guide](../../build.md)
