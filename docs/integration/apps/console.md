# Console

> The Console is a native Rust command-line application that discovers Agents through Gateway, drives a terminal UI, and opens a separate resizable Windows video window through the native receiver SDK.

## Read This When

Read this page before changing Console discovery, TUI controls, session creation, audio playback, remote input, the video window event loop, or Console distribution staging.

## Responsibilities

- Connect to the Broker tonic endpoint and display online Agents.
- Let the user choose codec, resolution, frame rate, and bitrate advertised by the selected Agent.
- Create native Gateway sessions and drive `nictus-core` receiver signaling.
- Create an independent resizable Win32 window and forward its winit events into
  the core receiver.
- Toggle audio playback, remote control, and RTX Video enhancement at runtime.
- Display live WebRTC statistics and Console errors in the terminal UI.

## Source Map

| Item                    | Path                                   |
| ----------------------- | -------------------------------------- |
| Startup and arguments   | `app/console/src/main.rs`              |
| Shared UI model         | `app/console/src/model.rs`             |
| Gateway/controller loop | `app/console/src/controller.rs`        |
| Broker tonic connection | `app/console/src/broker.rs`            |
| Terminal UI             | `app/console/src/tui.rs`               |
| Winit window handler    | `app/console/src/window.rs`            |
| Session worker          | `app/console/src/session/mod.rs`       |
| Core/gateway signaling  | `app/console/src/session/signaling.rs` |
| Native Console Gateway  | `gateway/src/console.rs`               |
| Core audio playback     | `core/src/receiver/audio.rs`           |
| Core remote input       | `core/src/receiver/input.rs`           |

## Design

### Process Structure

- The main thread runs the winit event loop and owns created video windows.
- A terminal UI thread renders with `ratatui` and reads keyboard commands with `crossterm`.
- A Tokio controller owns the tonic Channel, Agent event stream, and session lifecycle.
- Each open session runs on a dedicated worker thread with a current-thread Tokio runtime. The worker owns the `Receiver` and gateway session stream; decoding, D3D11 rendering, audio playback, and remote input behavior stay inside `nictus-core`.

The model is shared through a small mutex-protected façade. The TUI reads snapshots; the controller and session worker publish state and statistics through model methods.

### Broker Connection

`broker::connect` passes `--broker-url` directly to a tonic Endpoint:

```text
http://host:port  -> cleartext HTTP/2
https://host:port -> tonic TLS
```

Private Brokers can be verified with `--broker-ca-certificate`. Public roots remain trusted. The controller watches Agent discovery events and retries a lost connection after three seconds.

### Session Creation

1. The user selects an online Agent and presses Enter in the TUI.
2. The controller calls `ConsoleClient::open_session` with the selected `VideoSettings`.
3. The winit application creates a separate resizable video window.
4. The session worker creates `Receiver` through `Nictus::create_receiver` and starts negotiation.
5. Core signaling callbacks become Gateway signals; remote answers and ICE candidates are applied with `Receiver::on_signal`.
6. The worker forwards winit window and device events into the core receiver and polls statistics once per second.

### Runtime Controls

- `a` calls the core audio playback toggle. The audio section is always negotiated so audio can be enabled after connection without renegotiating.
- `m` calls the core remote-control toggle. Core owns keyboard/mouse mapping, held-key cleanup, and pointer capture.
- `e` cycles core RTX Video Super Resolution off, Low, Medium, High, and Ultra.
- `d` or Esc disconnects the active session; `q` or Ctrl+C exits.
- Core uses absolute pointer coordinates while the host cursor is visible and locks the window for relative movement while the host cursor is hidden.
- Core maps pointer input to the aspect-fitted video rectangle inside the resizable window.

### Window Lifecycle

The native window is created by `WindowApplication` on the main winit thread. Raw winit `WindowEvent` and `DeviceEvent` values are forwarded to the session worker through `SessionCommand`, which calls `Receiver::handle_window_event` and `Receiver::handle_device_event`. Core handles resize, redraw, focus, keyboard, pointer, wheel, host-cursor lock state, and presentation; Console does not translate input or touch renderer state.

Closing the video window ends its session and returns the TUI to node selection. Quitting the TUI sends a close command, waits briefly for the worker, and exits the event loop.

## Collaborators

| Collaborator          | Interaction                                                    |
| --------------------- | -------------------------------------------------------------- |
| Broker                | Tonic Channel, discovery events, session signaling bridge       |
| `nictus-gateway`      | Native `ConsoleClient`, event stream, and session stream       |
| `nictus-core`         | Decoding, rendering, audio playback, input, and window events  |
| `winit`               | Native resizable window creation and event forwarding          |
| `ratatui`/`crossterm` | Terminal UI rendering and keyboard controls                    |

## Invariants and Failure Handling

- Session choices come from Agent capabilities; the Console does not invent codec, resolution, or frame-rate values.
- Only one Console session is active at a time.
- The video window never exposes D3D11 or swap-chain objects to the TUI thread.
- Input remains disabled until the user enables Control.
- Core releases every held remote key and mouse button when Control is disabled, focus is lost, the window closes, or `Receiver::shutdown` runs.
- Core reports audio device failure through `AudioPlaybackState::Unavailable`; playback failure does not close the media session.
- RTX Video enhancement failure falls back inside core rendering and is shown as `unavailable`.
- A Broker disconnect closes the active gRPC streams and retries discovery automatically.
- Console logs go to `nictus-console.log` (or `--log-file`) so tracing never corrupts the terminal UI.

## Change Checklist

```powershell
cargo clippy -p nictus-console --all-targets -- -D warnings
cargo build -p nictus-console
```

Audio devices, real video decode/presentation, resize behavior, input injection, and TUI interaction require validation by the user.

## Related Documents

- [Broker](broker.md)
- [Gateway](../gateway.md)
- [Native receiver](../../core/receiver.md)
- [Core renderer](../../core/render.md)
