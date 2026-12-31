# Browser Input Capture and Transport

> Browser input capture converts DOM keyboard and pointer events into the native MessagePack input protocol, but only while control is enabled, an element is attached, and the data channel is open.

## Read This When

Read this page before changing input activation, pointer modes, key mapping, mouse geometry, wheel conversion, event release behavior, or input transport.

## Responsibilities

### Connection Layer

`InputSession` coordinates:

- Control enablement.
- Attached input element.
- Input data-channel state.
- Host cursor visibility.
- Pointer Lock ownership.
- `InputController` lifecycle.

### DOM Layer

`InputController` owns DOM listeners and delegates state/event conversion to:

- `KeyboardInputState`.
- `MouseInputState`.
- `PointerLockController`.

## Source Map

| Item                            | Path                                                                     |
| ------------------------------- | ------------------------------------------------------------------------ |
| Input session                   | `core/receiver/src/input/session.ts`                                     |
| Input wire protocol             | `core/receiver/src/input/protocol.ts`                                    |
| Public input types              | `core/receiver/src/input/index.ts`                                       |
| DOM lifecycle                   | `core/receiver/src/input/controller.ts`                                  |
| Keyboard state and scan mapping | `core/receiver/src/input/keyboard.ts`, `core/receiver/src/input/scan.ts` |
| Mouse state                     | `core/receiver/src/input/mouse.ts`                                       |
| Pointer Lock                    | `core/receiver/src/input/pointer.ts`                                     |
| Keyboard Lock                   | `core/receiver/src/input/keyboard-lock.ts`                               |
| DOM helpers                     | `core/receiver/src/input/dom.ts`                                         |

## Design

### Three Activation Conditions

Input starts only when all are true:

1. Control is enabled.
2. An input element is attached.
3. The `input` data channel is open.

If the channel closes, capture stops and control is disabled.

### Host Cursor Chooses Pointer Mode

The remote peer publishes cursor visibility over the same `input` channel.

- Visible host cursor:
    - No Pointer Lock.
    - Mouse movement sends normalized absolute coordinates.
- Hidden host cursor:
    - Pointer Lock is enabled.
    - Mouse movement sends relative `movementX` / `movementY`.

Pointer Lock requests `unadjustedMovement: true` first and retries the legacy call shape when the browser rejects options.

### Release on Context Loss

Holding local input state is unsafe when the browser stops delivering releases. The SDK emits releases for every tracked key and button on:

- Window blur.
- Page becoming hidden.
- Pointer Lock exit.
- Input stop.
- Control disable.
- Channel close.

### Emergency Capture Release

`Ctrl+Shift+M` is reserved by the browser receiver while Pointer Lock is active
or the page is fullscreen. It prevents the chord from reaching the browser or
remote application, releases every tracked remote key and mouse button, unlocks
Keyboard Lock, exits Pointer Lock, and exits fullscreen.

`Ctrl+Shift+Esc` is not used because Windows reserves it for opening Task
Manager, so the browser cannot reliably receive it.

## Implementation

### Start

`InputSession` creates `InputController`, starts it, applies the latest host
cursor visibility, and requests Keyboard Lock for:

```text
Escape, Tab, Space, ArrowUp, ArrowDown, ArrowLeft, ArrowRight
```

Keyboard Lock is best effort because it normally requires fullscreen and user activation. Applications that provide a fullscreen control should call `MediaSessionMedia.lockKeyboard()` from the same click gesture and request fullscreen immediately afterward. The console uses this path so a short `Escape` press reaches remote input instead of exiting fullscreen. A long `Escape` hold remains the browser's mandatory emergency exit.

### Keyboard

`KeyboardInputState`:

- Ignores editable targets such as inputs, textareas, selects, and contenteditable nodes.
- Prevents the browser default while remote keyboard capture is active.
- Suppresses auto-repeat and duplicate key-down events.
- Uses the original key identity for key-up when available.
- Maps physical `event.code` scan codes from a static table.
- Falls back to `event.keyCode` as a virtual key when no scan mapping exists.

### Mouse

`MouseInputState` tracks pressed buttons, fractional relative movement, and wheel remainders.

Absolute mode:

- Handles events only inside the visible content area.
- Ignores letterbox padding.
- Scales coordinates to `0..=65535`.
- Handles button-down position before sending the button event.

Relative mode:

- Pointer Lock grants global capture.
- Outside Pointer Lock, events are limited to the configured input geometry.
- Fractional movement is accumulated and only whole deltas are emitted.
- Relative movement is scaled by visible video geometry unless Pointer Lock provides unadjusted movement.

### Wheel

DOM wheel modes are normalized to the native 120-unit convention:

```text
pixel: delta * 120 / 100
line:  delta * 120
page:  delta * 120 * 3
```

Sub-unit remainders stay local, and vertical/horizontal deltas are emitted separately.

### Button Mapping

| DOM button | Protocol value |
| ---------- | -------------- |
| 0          | `left`         |
| 1          | `middle`       |
| 2          | `right`        |
| 3          | `x1`           |
| 4          | `x2`           |

### Encoding and Send

`InputController.emit` passes the message through `input/protocol.ts`, then calls
the input-channel send function. Encoding or send failure is contained so local
pressed state cannot become stuck.

`PeerConnectionController.sendInput` copies bytes before sending because producers may reuse buffers.

## Collaborators

| Collaborator    | Interaction                                     |
| --------------- | ----------------------------------------------- |
| Canvas renderer | Supplies visible video geometry                 |
| Peer connection | Supplies data-channel state and send capability |
| Native session  | Decodes MessagePack and routes to input worker  |
| USB/IP HID      | Applies final Windows injection                 |

## Invariants and Failure Handling

- Input is inactive until all three activation conditions hold.
- Visible host cursor uses absolute input; hidden cursor uses relative Pointer Lock.
- Editable HTML controls keep native keyboard behavior.
- No event accumulation can block media.
- Held keys and buttons are released on every context-loss path.
- Pointer Lock and Keyboard Lock are optional browser capabilities.
- Input message field names must match the native serde schema exactly.

## Change Checklist

```powershell
yarn workspace @nictus/core typecheck
yarn build:console
```

Update the native input protocol page for any schema change. Validate pointer capture, scan-code coverage, and USB input behavior in a real browser.

## Related Documents

- [Native input protocol](CoreSenderInputProtocolAndWorker.md)
- [Peer and signaling](CoreReceiverSessionPeerSignaling.md)
- [Media output service](CoreReceiverRenderOutput.md)
