# Video Capture

> Video capture uses Windows Graphics Capture on a dedicated WinRT thread for
> either a monitor or a top-level window, rate-limits frames before conversion,
> and renders each accepted frame into a reusable NV12 graphics texture slot.

## Read This When

Read this page before changing monitor/window discovery, WGC thread setup, frame
pacing, texture-slot behavior, capture timestamps, or capture shutdown.

## Responsibilities

- Enumerate active monitors and expose stable `MonitorInfo`.
- Discover game windows by process and expose stable `WindowId`/`WindowInfo`.
- Represent monitor and window targets through one `CaptureInfo` enum.
- Create and control one WGC monitor or window capture session.
- Run the WGC message loop and WinRT apartment on a dedicated thread.
- Drop excess source or in-flight frames without building latency.
- Create and own the NV12 `TexturePool` used for capture output.
- Convert the current WGC texture directly into a pool texture.
- Invoke a non-blocking `VideoFrameSink`.

## Source Map

| Item                        | Path                                    |
| --------------------------- | --------------------------------------- |
| Public capture target types | `core/sender/src/capture/video.rs`      |
| Texture-pool conversion     | `core/sender/src/media/texture_pool.rs` |
| Hardware converter          | `core/sender/src/convert/video.rs`      |
| Capture frame sink          | `core/sender/src/session/capture.rs`    |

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

`TexturePool::prepare` atomically reserves a slot before conversion. If no slot is available, the WGC handler drops the current/newest source frame. It does not wait, queue, or evict a texture still owned by encoding or WebRTC.

`VideoCapture` creates this pool from the supplied shared `Graphics`, output
dimensions, and NV12 format. Callers do not construct or pass a `TexturePool`.

## Implementation

### Capture Target Discovery

`list_monitors()` enumerates monitors and obtains:

- Opaque `MonitorId`.
- One-based index.
- Friendly name or GDI device name.
- Width, height, virtual-desktop position, refresh rate, and primary flag.

`MonitorId` wraps the native monitor handle and compares by raw handle.
`CaptureInfo::Monitor(MonitorInfo)` combines that identity with display
metadata.

`find_window_for_processes()` enumerates visible, capturable top-level windows
owned by the supplied process identifiers and returns the largest matching
window. `WindowId` wraps its `HWND`; `WindowInfo` adds title, process ID, and
current dimensions. `CaptureInfo::Window(WindowInfo)` combines that identity
with window metadata. Callers that capture a process-owned window can use that
process tree as the lookup set.

### Capture Startup

`VideoCapture::new` validates the output frame rate and creates the private
texture pool. `VideoCapture::start()`:

1. Rejects an already running capture.
2. Stops any previous control.
3. Creates `VideoCaptureWorker`.
4. Spawns the `nictus-wgc` thread.
5. Waits until that thread publishes its halt handle and callback state.

On the WGC thread, the worker:

1. Initializes a multithreaded WinRT apartment.
2. Creates a current-thread `DispatcherQueue`.
3. Matches the selected `CaptureInfo`: activates the monitor interop factory or
   converts the window handle into its window capture item.
4. Creates the selected monitor or window capture item.
5. Creates `GraphicsCaptureApi` using the shared D3D11 device and immediate context.
6. Chooses cursor and border settings.
7. Starts capture and enters a Win32 message loop.

The WGC color format is BGRA8.

### Frame Handler

```text
WGC frame
  -> frame limiter
  -> read WGC timestamp
  -> TexturePool::prepare(raw texture)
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

| Collaborator                         | Interaction                                                    |
| ------------------------------------ | -------------------------------------------------------------- |
| `capture::initialize_runtime`        | Keeps process WinRT available                                  |
| `VideoCapture`                       | Owns and populates its private `TexturePool`                   |
| `HardwareConverter`                  | D3D11 Video Processor scaling and BGRA/RGBA-to-NV12 conversion |
| `session::capture::CaptureVideoSink` | Assigns Unix/RTP timestamps and submits the frame              |
| librtc / FFmpeg                      | Retains texture ownership through encoding                     |

## Invariants and Failure Handling

- WGC frame textures never leave the callback as raw borrowed handles.
- Monitor and window targets share the same conversion, pacing, and sink path.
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

WGC behavior, monitor/window selection, cursor visibility, and frame pacing
require user validation on Windows.

## Related Documents

- [Textures and pools](CoreSenderMediaTextures.md)
- [Video conversion](CoreSenderConvertVideo.md)
- [Capture media session](CoreSenderSdkCaptureSession.md)
