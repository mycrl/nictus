# Agent

> The Windows service owns configuration and supervises one long-running worker in each interactive user Session.

## Read This When

Read this page before changing Agent service startup, Session supervision, worker restart behavior, configuration loading, Broker connectivity, or media-session ownership.

## Responsibilities

`agent-service`:

- Runs as the LocalSystem Windows service.
- Loads one `agent.toml` selected by its startup `--config` argument.
- Discovers interactive Sessions that are already active when the service starts.
- Creates, stops, and restarts one `agent-worker` per interactive WTS Session.
- Reacts to Session logon, unlock, connect, lock, disconnect, logoff, and termination.
- Uses a Job Object so workers cannot outlive the service.

`agent-worker`:

- Runs inside one user Session on `winsta0\default`.
- Does not read `agent.toml`; the service passes its runtime settings as command-line arguments.
- Initializes `nictus-core` and its shared graphics instance.
- Connects to the Broker, reconnects after failures, sends heartbeats, and uploads optional previews.
- Runs capture, audio, input, and one thread per media Session.

## Source Map

| Item                               | Path                                                |
| ---------------------------------- | --------------------------------------------------- |
| Service entry                      | `app/agent/src/service/main.rs`                     |
| Service lifecycle and Session map  | `app/agent/src/service/host.rs`                     |
| Per-Session worker supervision     | `app/agent/src/service/session.rs`                  |
| Token, desktop, Job, and process   | `app/agent/src/service/process/mod.rs`              |
| Worker command-line construction   | `app/agent/src/service/process/worker.rs`           |
| Worker entry                       | `app/agent/src/worker/main.rs`                      |
| Broker registration and reconnect  | `app/agent/src/worker/broker.rs`                    |
| Worker media Sessions              | `app/agent/src/worker/session.rs`                   |
| Preview monitor                    | `app/agent/src/worker/monitor.rs`                   |
| Configuration                      | `app/agent/src/config.rs`, `app/agent/agent.toml`   |
| WiX installer definition           | `app/agent/msi/Product.wxs`                         |
| MSI build orchestration            | `scripts/agent-installer.js`                        |

## Design

### Configuration

The installer registers the service with machine-wide configuration stored in `ProgramData`:

```text
agent-service.exe --config C:\ProgramData\Nictus\Agent\agent.toml
```

This is a service launch argument stored in the service `ImagePath` (`binPath` in `sc.exe`), not a per-start argument passed through `StartServiceW`.

The service loads and validates the file once at startup. It retains the parsed configuration and passes the selected runtime values to each worker through explicit command-line options. The worker does not resolve or reload the file.

Relative paths in the file are resolved from the configuration file's directory. When `agent-worker-executable` is omitted, it defaults to `agent-worker.exe` beside `agent-service.exe`.

```toml
name = "Nictus Agent"

[broker]
url = "http://127.0.0.1:8080"
# ca-certificate = "./certs/broker-ca.pem"
heartbeat-interval = 10
reconnect-interval = 3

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
codecs = [
    { id = "avc", encoder = "h264_nvenc" },
    { id = "hevc", encoder = "hevc_nvenc" },
    { id = "av1", encoder = "av1_nvenc" },
]
```

There is currently no service-to-worker IPC. The service only supplies startup arguments and observes process termination. This is sufficient for one-way startup configuration and process supervision. Typed IPC becomes useful only if a future feature requires bidirectional runtime control, dynamic configuration updates, or secure-desktop coordination.

### Single-file MSI

`node build.js build` requires WiX Toolset v5 and produces one Agent MSI:

```text
dist/agent/nictus-agent-setup.msi
```

WiX embeds the CAB payload inside the MSI. It contains `agent-service.exe`, `agent-worker.exe`, runtime DLLs, and the default `agent.toml`.

The installed layout separates runtime files from machine-wide configuration:

```text
C:\Program Files\Nictus\Agent\
    agent-service.exe
    agent-worker.exe
    runtime DLLs

C:\ProgramData\Nictus\Agent\
    agent.toml
    certs\...
```

Installation:

```powershell
msiexec.exe /i .\nictus-agent-setup.msi
```

The MSI registers `NictusAgentService` through Windows Installer's `ServiceInstall` and `ServiceControl` tables as a LocalSystem manual-start service and adds the standard Apps & Features uninstall entry. It does not start the service after installation. After reviewing `agent.toml`, start it from Windows Services or run:

```powershell
sc.exe start NictusAgentService
```

`MajorUpgrade` stops the old service and replaces the runtime without restarting the upgraded service. The `agent.toml` component is permanent and marked never-overwrite so upgrades and repairs preserve user changes.

Uninstallation:

```powershell
msiexec.exe /x .\nictus-agent-setup.msi
```

Uninstallation can also be started from Windows Apps & Features. It stops and removes the service and removes runtime files. `C:\ProgramData\Nictus\Agent\agent.toml` is preserved by design and must be deleted manually if it is no longer wanted.

### Session Ownership

The service maps each WTS Session ID to one `SessionWorker`. Starting an already tracked Session is a no-op, so duplicate logon or unlock notifications cannot replace a running supervisor.

On logon, unlock, console connect, or remote connect, the service ensures that a supervisor exists for that Session. On lock, disconnect, logoff, or termination, it removes and stops only that Session's supervisor. Other logged-in Sessions remain independent.

When the service starts, it enumerates active interactive Sessions and starts supervisors for them. This covers a service restart while users are already logged in.

### Worker Restart

Each Session supervisor repeatedly:

1. Queries the user primary token for its Session.
2. Starts `agent-worker` on `winsta0\default`.
3. Assigns the process to the service Job Object.
4. Waits for the process to exit.
5. Logs the exit and starts another worker after three seconds.

Both exit code zero and abnormal exits trigger a restart because a worker is expected to remain alive until its Session is stopped. If token lookup or process creation fails, the supervisor retries using the same three-second interval. An intentional Session stop cancels the wait or terminates the current worker and prevents another restart.

## Implementation

### Service Lifecycle

```text
SCM starts agent-service --config PATH
  -> register control handler
  -> report StartPending
  -> parse arguments and load agent.toml
  -> create Job Object and Tokio runtime
  -> report Running
  -> enumerate active interactive Sessions
  -> start one Session worker supervisor per Session
  -> process Session-change and Stop controls
  -> report StopPending
  -> cancel all supervisors and terminate workers
  -> report Stopped
```

The service control handler never performs process management directly. It sends a non-blocking command to the service runtime, which owns the Session map.

### Worker Command Line

Worker settings are emitted as separate Clap arguments using hyphenated names, for example `--broker-url`, `--capture-cursor`, and `--stream-codecs`. Values are quoted using Windows command-line rules before `CreateProcessAsUserW` is called. This preserves spaces in names, paths, and audio-device names.

The worker logs to the Windows Event Log because a service-started process has no usable console.

### Media Sessions

Within one worker, `AgentMediaSession::spawn` creates one thread and one current-thread Tokio runtime per media Session. The shared `Nictus` instance remains outside those media-session runtimes.

## Collaborators

| Collaborator      | Interaction                                                           |
| ----------------- | --------------------------------------------------------------------- |
| Windows SCM       | Starts and stops the service; delivers Session-change controls.       |
| Broker            | Worker registration, heartbeat, preview upload, and session signaling. |
| `nictus-core`     | Capture, conversion, encoding, audio, input, and WebRTC inside worker. |
| Gateway           | Capability and signaling types used by worker.                        |
| Console           | Selects advertised capabilities and connects to a media Session.      |

## Invariants and Failure Handling

- Each WTS Session has at most one worker supervisor.
- Session events affect only the Session ID carried by the notification.
- A worker runs in its Session user's token and on `winsta0\default`.
- Workers are assigned to the service Job Object.
- Configuration is loaded from the service `--config` path and resolved from its directory.
- Runtime worker configuration is passed explicitly on the command line.
- The MSI embeds its CAB; service and worker do not run from inside the package.
- Installation preserves an existing `ProgramData` configuration during updates.
- An unexpected worker exit is restarted after three seconds.
- An intentional Session stop prevents automatic restart.
- Stopping the service stops every Session supervisor and worker.
- Secure desktop and UAC capture are outside the current service/worker scope.

## Change Checklist

```powershell
cargo build -p nictus-agent --bins
cargo clippy -p nictus-agent --bins --no-deps -- -D warnings
node build.js build --debug --skip-console
```

Installing the service, verifying LocalSystem token rights, Session transitions, GPU capture, Broker connectivity, and media output require validation on a Windows machine with an interactive desktop.

## Related Documents

- [Broker](broker.md)
- [Gateway](../gateway.md)
- [Architecture flows](../../architecture/flows.md)
