# Capture Runtime and Snapshots

> The capture module keeps one process-wide WinRT MTA reference alive and provides an infrequent GDI-based BGRA snapshot path that is separate from the live WGC pipeline.

## Read This When

Read this page before changing WinRT initialization, monitor enumeration support, capture error types, or preview snapshot generation.

## Responsibilities

- Initialize and retain process-wide Windows Runtime state.
- Expose capture error types shared by live capture and snapshots.
- Capture one display image for infrequent previews or thumbnails.

## Source Map

| Item                 | Path                               |
| -------------------- | ---------------------------------- |
| Capture module root  | `core/sender/src/capture/mod.rs`   |
| Monitor discovery    | `core/sender/src/capture/video.rs` |
| Live desktop capture | `core/sender/src/capture/video.rs` |
| System audio capture | `core/sender/src/capture/audio.rs` |

## Design

### Process WinRT Reference

`windows-capture` initializes and releases WinRT on each capture worker. `initialize_runtime()` therefore keeps one `RO_INIT_MULTITHREADED` reference for the process lifetime. This prevents repeated capture sessions from racing process-wide WinRT teardown.

Initialization is cached in a `OnceLock<Result<(), String>>`, so later calls return the original result.

### Snapshot Versus Live Capture

`snapshot()` is implemented with GDI `BitBlt` and `GetDIBits`. It is intentionally a one-shot path:

- It does not include the cursor.
- It blocks on synchronous display-copy operations.
- It returns tightly packed BGRA rows.
- It is not used by continuous video capture.

Live media uses WGC and the graphics path described in [Video capture](CoreSenderCaptureVideo.md).

## Implementation

### Runtime Initialization

```text
RO_INIT_MULTITHREADED
  -> Ok(()) or S_FALSE => initialized
  -> other error       => CaptureError::WindowsRuntime
```

`S_FALSE` is treated as success because it indicates that the thread's COM apartment was already initialized with a compatible model.

### Snapshot Flow

1. Read monitor bounds from `GetMonitorInfoW`.
2. Validate positive drawable dimensions.
3. Acquire the screen DC and create a compatible memory DC and bitmap.
4. Copy the monitor rectangle with `BitBlt`.
5. Read pixels with a top-down 32-bit BI_RGB `BITMAPINFO`.
6. Return `Snapshot { width, height, stride, pixels_bgra }`.

The function releases GDI resources on every failure after acquisition.

## Collaborators

- `capture::video::MonitorId` supplies the raw monitor handle.
- SDK consumers may call the snapshot path for infrequent thumbnails, never per
  video frame.
- The reference Agent and Broker do not upload or cache desktop previews even
  though the Agent can stream the desktop.

## Invariants and Failure Handling

- Snapshot rows are tightly packed BGRA with a stride of `width * 4`.
- Snapshot geometry and allocation size are checked for overflow.
- GDI objects are released before returning, including failure paths.
- Continuous media must not use `snapshot()`.
- The persistent runtime reference is process-wide and not reference-counted.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core -p nictus-agent --all-targets -- -D warnings
```

Runtime monitor and multi-display behavior must be validated by the user on Windows.

## Related Documents

- [Video capture](CoreSenderCaptureVideo.md)
- [Agent integration](IntegrationAppsAgent.md)
- [End-to-end flows](ArchitectureFlows.md)
