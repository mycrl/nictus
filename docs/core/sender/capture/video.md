# Video Capture

> Video capture uses Windows Graphics Capture on a dedicated WinRT thread, rate-limits frames before conversion, and renders each accepted frame into a reusable NV12 graphics texture slot.

## Read This When

Read this page before changing monitor discovery, WGC thread setup, frame pacing, texture-slot behavior, capture timestamps, or capture shutdown.

## Responsibilities

- Enumerate active monitors and expose stable `MonitorInfo`.
- Create and control one WGC monitor capture session.
- Run the WGC message loop and WinRT apartment on a dedicated thread.
- Drop excess source or in-flight frames without building latency.
- Convert the current WGC texture directly into a graphics slot.
- Invoke a non-blocking `VideoFrameSink`.

## Source Map

| Item                             | Path                                   |
| -------------------------------- | -------------------------------------- |
| Public monitor and capture types | `core/sender/src/capture/video.rs`     |
| Texture-slot conversion          | `core/sender/src/graphics/texture_slots.rs` |
| Hardware converter               | `core/sender/src/convert/video.rs`     |
| Desktop frame sink               | `core/sender/src/desktop.rs`           |

## Design

### Raw Frame Lifetime

`windows-capture` exposes the original WGC texture through `Frame::as_raw_texture`. That texture is valid only during `on_frame_arrived`. The handler therefore performs all required conversion before invoking the sink.

### Rate Limit Before Conversion

The frame limiter runs before reserving a texture slot. Source-rate frames that exceed the configured output rate cost no GPU conversion work.

The limiter:

- Holds the next deadline.
- Accepts frames up to 500 microseconds early.
- Preserves the nominal cadence when a frame is late but not more than one interval late.
- Resets its schedule when the output FPS generation changes.

### Drop the Newest Frame on Slot Exhaustion

`TextureSlots::prepare` atomically reserves a slot before conversion. If no slot is available, the WGC handler drops the current/newest source frame. It does not wait, queue, or evict a texture still owned by encoding or WebRTC.

## Implementation

### Monitor Discovery

`list_monitors()` enumerates monitors and obtains:

- Opaque `MonitorId`.
- One-based index.
- Friendly name or GDI device name.
- Width, height, virtual-desktop position, refresh rate, and primary flag.

`MonitorId` wraps the native monitor handle and compares by raw handle.

### Capture Startup

`VideoCapture::start()`:

1. Rejects an already running capture.
2. Stops any previous control.
3. Creates `VideoCaptureWorker`.
4. Spawns the `nictus-wgc` thread.
5. Waits until that thread publishes its halt handle and callback state.

On the WGC thread, the worker:

1. Initializes a multithreaded WinRT apartment.
2. Creates a current-thread `DispatcherQueue`.
3. Activates the `GraphicsCaptureItem` interop factory.
4. Creates a capture item for the monitor.
5. Creates `GraphicsCaptureApi` using the shared D3D11 device and immediate context.
6. Chooses cursor and border settings.
7. Starts capture and enters a Win32 message loop.

The WGC color format is BGRA8.

### Frame Handler

```text
WGC frame
  -> frame limiter
  -> read WGC timestamp
  -> TextureSlots::prepare(raw texture)
  -> reserve one slot or drop
  -> D3D11 Video Processor convert to NV12
  -> VideoCapturedFrame
  -> sink.on_frame
```

The handler counts captured and dropped frames. Slot exhaustion is logged periodically rather than per frame.

The sink call is wrapped in `catch_unwind`. A panic is reported as `VideoCaptureHandlerError::SinkPanicked`, which stops the capture worker through its normal error path.

### Stop

`VideoCapture::stop()` consumes the `CaptureControl`, stops WGC, and waits for the capture thread to exit. `Drop` calls the same stop path. The worker shuts down the dispatcher queue in stages before returning.

## Collaborators

| Collaborator                  | Interaction                                           |
| ----------------------------- | ----------------------------------------------------- |
| `capture::initialize_runtime` | Keeps process WinRT available                         |
| `TextureSlots`                | Reserves and owns the output texture slot             |
| `HardwareConverter`           | D3D11 Video Processor scaling and BGRA/RGBA-to-NV12 conversion |
| `desktop::DesktopVideoSink`   | Assigns Unix/RTP timestamps and submits the frame     |
| librtc / FFmpeg               | Retains texture ownership through encoding            |

## Invariants and Failure Handling

- WGC frame textures never leave the callback as raw borrowed handles.
- Frame limiting occurs before GPU conversion.
- No code waits for a slot.
- A slot stays occupied until the final `Arc<Texture>` is dropped.
- Output FPS must be finite, positive, and at most 1000.
- Capture worker startup failures are returned synchronously to `start()`.
- The sink must return quickly and must not sleep or perform network work.

## Change Checklist

```powershell
cargo build -p nictus-agent
cargo clippy -p nictus-core -p nictus-agent --all-targets -- -D warnings
```

WGC behavior, multi-monitor selection, cursor visibility, and frame pacing require user validation on Windows.

## Related Documents

- [Texture slots and ownership](../graphics/textures.md)
- [Video conversion](../convert/video.md)
- [Desktop media session](../sdk/desktop-session.md)
