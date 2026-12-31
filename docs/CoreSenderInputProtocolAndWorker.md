# Input Protocol and Worker

> The native input path decodes named-field MessagePack, drops new work when its bounded queue is full, and keeps injection off WebRTC callback threads.

## Read This When

Read this page before changing input messages, keyboard/mouse fields, queue sizes, cursor publication, or input worker lifecycle.

## Responsibilities

- Define the wire-compatible `InputMessage` schema.
- Decode MessagePack at the WebRTC data-channel boundary.
- Move input work to a dedicated worker thread.
- Track Windows cursor visibility and publish pointer-mode state.
- Bound queued input so media latency is never traded for stale events.

## Source Map

| Item                  | Path                                 |
| --------------------- | ------------------------------------ |
| Protocol and worker   | `core/sender/src/input/mod.rs`       |
| Cursor monitor        | `core/sender/src/input/cursor.rs`    |
| USB/IP HID            | `core/sender/src/input/service.rs`   |
| Session input channel | `core/sender/src/session/mod.rs`     |
| Capture attachment    | `core/sender/src/session/capture.rs` |

## Design

### Named MessagePack

The browser sends one named-field MessagePack object per data-channel message. The top-level variants are:

```text
Keyboard(KeyboardEvent)
Mouse(MouseEvent)
```

Keyboard events contain:

- `Key::Virtual(VirtualKey)` or `Key::Scan(ScanCode)`.
- `KeyState::Down` or `KeyState::Up`.

Mouse events are:

- `MoveAbsolute { x, y }`.
- `MoveRelative { dx, dy }`.
- `Button { button, state }`.
- `Wheel { delta }`.
- `HorizontalWheel { delta }`.

Absolute coordinates use the browser's normalized `0..=65535` range.

### Bounded Queue

`InputDispatcher` wraps a `SyncSender<InputMessage>` with capacity 256. It uses `try_send`:

- Full queue: drop the new message and warn.
- Disconnected queue: mark the worker stopped.

The WebRTC callback therefore never blocks.

### Cursor-Driven Pointer Mode

The native cursor monitor publishes a `HostCursorStateMessage` over the session's `input` data channel:

```text
{ "cursor": { "visible": true|false } }
```

The browser uses this state to choose absolute positioning or Pointer Lock plus relative movement.

## Implementation

### Input Worker

`InputWorker::start`:

1. Starts the cursor monitor.
2. Creates a bounded input channel.
3. Creates the USB/IP input service.
4. Spawns `nictus-input`.
5. Receives messages with a 100 ms timeout so shutdown is observable.
6. Calls `Input::send` for each message.

The worker owns the `Input` service. `CaptureMediaSession` retains the worker and stops it first during teardown.

### Standalone Input API

Applications can also use `Input::new()` and `Input::send()` directly. This creates the same USB/IP HID service without a media session.

### Cursor Monitor

`CursorStateMonitor` starts `nictus-cursor`:

- Polls `GetCursorInfo` every 100 ms.
- Publishes immediately when visibility changes.
- Publishes a heartbeat every 10 polls, approximately 1 second.
- Falls back to `visible = true` if the Windows query fails.
- Retries later if publication fails.

The periodic heartbeat lets a newly attached or temporarily interrupted data channel resynchronize.

### Session Publication

`HostCursorPublisher::publish_cursor_state` serializes the cursor message and
sends it to every open `input` channel. It clones lightweight channel handles
under the lock and performs native sends outside the lock.

## Collaborators

| Collaborator     | Interaction                                                 |
| ---------------- | ----------------------------------------------------------- |
| Browser receiver | Encodes matching MessagePack input and decodes cursor state |
| `session`        | Decodes channel bytes and invokes the installed handler     |
| `desktop`        | Starts/stops the input worker and publishes cursor changes  |
| USB/IP HID       | Converts messages into HID reports                          |

## Invariants and Failure Handling

- Input is best effort; full queue drops new events.
- No input callback waits for USB/IP or media work.
- Named-field MessagePack is the compatibility contract.
- The browser owns local release events for held keys/buttons.
- Native teardown also clears held keyboard and mouse state.
- Cursor publication failure is retried on later polls.
- Invalid MessagePack is discarded and logged.

## Change Checklist

```powershell
cargo test -p nictus-core --doc
cargo clippy -p nictus-core -p nictus-agent --all-targets -- -D warnings
yarn workspace @nictus/core typecheck
```

Update the receiver protocol page whenever a field name or variant changes.

## Related Documents

- [USB/IP HID](CoreSenderInputUsbipHid.md)
- [Receiver input protocol](CoreReceiverInput.md)
- [Capture media session](CoreSenderSdkCaptureSession.md)
