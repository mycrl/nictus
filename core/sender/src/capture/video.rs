use std::{
    any::Any,
    mem,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use windows::{
    Graphics::Capture::GraphicsCaptureItem,
    Win32::{
        Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO},
        System::{
            Threading::GetCurrentThreadId,
            WinRT::{
                CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT,
                DispatcherQueueOptions, Graphics::Capture::IGraphicsCaptureItemInterop,
                RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
            },
        },
        UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, MSG, PostQuitMessage, TranslateMessage,
        },
    },
    core::Result as WindowsResult,
};

use windows_capture::{
    capture::{CaptureControl, Context, GraphicsCaptureApiError, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::{GraphicsCaptureApi, InternalCaptureControl},
    monitor::Monitor,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        GraphicsCaptureItemType, MinimumUpdateIntervalSettings, SecondaryWindowSettings,
    },
    window::Window,
};

use windows_future::AsyncActionCompletedHandler;

use crate::{
    capture::{CaptureError, Result},
    graphics::Graphics,
    media::{
        Texture, TextureFormat,
        texture_pool::{DEFAULT_VIDEO_TEXTURE_POOL_CAPACITY, TexturePool},
    },
};

const EARLY_FRAME_TOLERANCE: Duration = Duration::from_micros(500);
const MAX_OUTPUT_FPS: f64 = 1_000.0;

/// Opaque handle for one monitor returned by [`list_monitors`].
///
/// The handle identifies the monitor in the current desktop configuration. A
/// display topology change can invalidate handles obtained before that change;
/// enumerate the monitors again before reconnecting or recreating capture.
#[derive(Clone, Copy, Debug)]
pub struct MonitorId {
    monitor: Monitor,
}

impl MonitorId {
    pub(crate) fn raw_hmonitor(&self) -> *mut std::ffi::c_void {
        self.monitor.as_raw_hmonitor()
    }
}

impl PartialEq for MonitorId {
    fn eq(&self, other: &Self) -> bool {
        self.raw_hmonitor() == other.raw_hmonitor()
    }
}

impl Eq for MonitorId {}

/// Opaque handle for one top-level window.
///
/// Equality compares the underlying Win32 `HWND`. The handle does not keep the
/// window alive, so a window can be destroyed before capture starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowId {
    window: Window,
}

impl WindowId {
    /// Creates a window identifier from a Win32 `HWND`.
    ///
    /// The identifier only stores the handle. The caller remains responsible
    /// for supplying a live top-level window when starting capture.
    pub const fn from_raw_hwnd(raw: *mut std::ffi::c_void) -> Self {
        Self {
            window: Window::from_raw_hwnd(raw),
        }
    }

    /// Returns the underlying Win32 `HWND`.
    pub const fn raw_hwnd(&self) -> *mut std::ffi::c_void {
        self.window.as_raw_hwnd()
    }
}

/// Metadata for one capturable top-level window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    /// Window handle accepted by window capture.
    pub id: WindowId,
    /// Current window title.
    pub title: String,
    /// Identifier of the process that owns the window.
    pub process_id: u32,
    /// Current window width.
    pub width: u32,
    /// Current window height.
    pub height: u32,
}

/// Returns the largest capturable top-level window owned by one of the
/// supplied processes.
///
/// Enumeration ignores windows with zero width or height. If two windows have
/// the same largest area, the first one returned by Windows is selected.
pub fn find_window_for_processes(process_ids: &[u32]) -> Result<Option<WindowInfo>> {
    if process_ids.is_empty() {
        return Ok(None);
    }

    let mut best: Option<(u64, WindowInfo)> = None;
    for window in Window::enumerate()? {
        let process_id = window.process_id()?;
        if !process_ids.contains(&process_id) {
            continue;
        }

        let rect = window.rect()?;
        let width = u32::try_from(rect.right.saturating_sub(rect.left)).unwrap_or_default();
        let height = u32::try_from(rect.bottom.saturating_sub(rect.top)).unwrap_or_default();
        if width == 0 || height == 0 {
            continue;
        }

        let area = u64::from(width) * u64::from(height);
        if best
            .as_ref()
            .is_some_and(|(best_area, _)| *best_area >= area)
        {
            continue;
        }

        best = Some((
            area,
            WindowInfo {
                id: WindowId { window },
                title: window.title()?,
                process_id,
                width,
                height,
            },
        ));
    }

    Ok(best.map(|(_, window)| window))
}

/// Metadata for one active display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    /// Opaque monitor handle used for monitor capture.
    pub id: MonitorId,
    /// One-based position in the enumeration returned by Windows.
    pub index: usize,
    /// Friendly monitor name, or the GDI device name when unavailable.
    pub name: String,
    /// GDI device name, for example `\\.\DISPLAY1`.
    pub device_name: String,
    /// Current horizontal resolution.
    pub width: u32,
    /// Current vertical resolution.
    pub height: u32,
    /// Left edge in Windows virtual-desktop coordinates.
    pub left: i32,
    /// Top edge in Windows virtual-desktop coordinates.
    pub top: i32,
    /// Current display refresh rate.
    pub refresh_rate: u32,
    /// Whether this is the primary display.
    pub primary: bool,
}

/// Lists every active display.
pub fn list_monitors() -> Result<Vec<MonitorInfo>> {
    let primary = Monitor::primary().ok();
    let monitors = Monitor::enumerate()?;

    monitors
        .into_iter()
        .enumerate()
        .map(|(index, monitor)| {
            let device_name = monitor.device_name()?;
            let name = monitor.name().unwrap_or_else(|_| device_name.clone());
            let mut bounds = MONITORINFO {
                cbSize: u32::try_from(mem::size_of::<MONITORINFO>()).unwrap(),
                ..MONITORINFO::default()
            };

            if unsafe {
                !GetMonitorInfoW(HMONITOR(monitor.as_raw_hmonitor()), &mut bounds).as_bool()
            } {
                return Err(windows_capture::monitor::Error::FailedToGetMonitorInfo.into());
            }

            let width = u32::try_from(bounds.rcMonitor.right - bounds.rcMonitor.left)
                .map_err(|_| windows_capture::monitor::Error::FailedToGetMonitorInfo)?;

            let height = u32::try_from(bounds.rcMonitor.bottom - bounds.rcMonitor.top)
                .map_err(|_| windows_capture::monitor::Error::FailedToGetMonitorInfo)?;

            Ok(MonitorInfo {
                id: MonitorId { monitor },
                index: index + 1,
                name,
                device_name,
                width,
                height,
                left: bounds.rcMonitor.left,
                top: bounds.rcMonitor.top,
                refresh_rate: monitor.refresh_rate()?,
                primary: primary == Some(monitor),
            })
        })
        .collect()
}

/// One captured video frame backed by a [`TexturePool`] lease.
///
/// The frame is valid for the duration of
/// [`VideoFrameSink::on_frame`]. Clone the [`Arc<Texture>`] returned by
/// [`texture`](Self::texture) to keep the GPU image alive after the callback;
/// each retained lease prevents that pool texture from being reused.
pub struct VideoCapturedFrame {
    texture: Arc<Texture>,
    timestamp: Duration,
}

impl VideoCapturedFrame {
    /// Returns a shared lease on the converted NV12 target texture.
    ///
    /// The texture belongs to the capture session's internal [`TexturePool`]
    /// and is returned to it after the final [`Arc`] clone is dropped.
    pub fn texture(&self) -> &Arc<Texture> {
        &self.texture
    }

    /// Returns the target texture width in pixels.
    pub fn width(&self) -> u32 {
        self.texture.width()
    }

    /// Returns the target texture height in pixels.
    pub fn height(&self) -> u32 {
        self.texture.height()
    }

    /// Returns the timestamp supplied on the Windows Graphics Capture frame.
    ///
    /// This is a non-negative duration on the WGC system-relative clock. It is
    /// not relative to the first captured frame and is not a Unix timestamp.
    pub fn timestamp(&self) -> Duration {
        self.timestamp
    }
}

/// Receives captured frames directly from the Windows capture thread.
///
/// `on_frame` is called after rate limiting and GPU conversion into a pooled
/// NV12 texture. It runs on the capture worker thread, must return quickly,
/// and must not block. A panic is caught by the worker and stops the capture
/// session.
pub trait VideoFrameSink: Send + Sync + 'static {
    /// Handles one captured frame for the duration of the call.
    fn on_frame(&self, frame: &VideoCapturedFrame);
}

impl<T> VideoFrameSink for Arc<T>
where
    T: VideoFrameSink + ?Sized,
{
    fn on_frame(&self, frame: &VideoCapturedFrame) {
        (**self).on_frame(frame);
    }
}

/// Output format and behavior for a display capture session.
#[derive(Clone, Copy, Debug)]
pub struct VideoCaptureOptions {
    /// Captured texture width in pixels.
    pub output_width: u32,
    /// Captured texture height in pixels.
    pub output_height: u32,
    /// Maximum callback rate.
    pub output_fps: f64,
    /// Include the Windows cursor in captured frames.
    pub cursor: bool,
    /// Draw the Windows Graphics Capture border when the OS allows it.
    pub draw_border: bool,
}

impl VideoCaptureOptions {
    /// Creates options for one output format with cursor capture and the
    /// capture border disabled.
    ///
    /// Dimensions and FPS are validated by [`VideoCapture::new`] and
    /// [`VideoCapture::set_output_fps`], not by this constructor.
    pub fn new(output_width: u32, output_height: u32, output_fps: f64) -> Self {
        Self {
            output_width,
            output_height,
            output_fps,
            cursor: false,
            draw_border: false,
        }
    }
}

/// A display capture session with an internally managed NV12 texture pool.
///
/// ```no_run
/// use std::sync::Arc;
///
/// use nictus_core::{
///     capture::video::{
///         CaptureInfo, VideoCapture, VideoCaptureOptions, VideoCapturedFrame,
///         VideoFrameSink, list_monitors,
///     },
///     graphics::Graphics,
/// };
///
/// struct Sink;
///
/// impl VideoFrameSink for Sink {
///     fn on_frame(&self, frame: &VideoCapturedFrame) {
///         let _texture = frame.texture();
///     }
/// }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let graphics = Arc::new(Graphics::new()?);
/// let monitor = list_monitors()?.into_iter().next().ok_or("no monitor")?;
/// let options = VideoCaptureOptions::new(1920, 1080, 60.0);
/// let mut capture = VideoCapture::new(
///     CaptureInfo::Monitor(monitor),
///     graphics,
///     options,
///     Arc::new(Sink),
/// )?;
/// capture.start()?;
/// capture.set_output_fps(30.0)?;
/// capture.stop()?;
/// # Ok(())
/// # }
/// ```
pub struct VideoCapture {
    target: CaptureInfo,
    pool: Arc<TexturePool>,
    sink: Arc<dyn VideoFrameSink>,
    rate: Arc<VideoRateControl>,
    cursor: bool,
    draw_border: bool,
    control: Option<CaptureControl<VideoCaptureHandler, VideoCaptureHandlerError>>,
}

/// Metadata and identity for one Windows Graphics Capture target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureInfo {
    /// Capture one top-level application window.
    Window(WindowInfo),
    /// Capture one entire display.
    Monitor(MonitorInfo),
}

impl VideoCapture {
    /// Creates a paused capture session and its private NV12 texture pool.
    ///
    /// The output dimensions must be non-zero and even, and `output_fps` must
    /// be finite, positive, and at most 1000. No frames are captured until
    /// [`start`](Self::start) succeeds.
    pub fn new<S>(
        target: CaptureInfo,
        graphics: Arc<Graphics>,
        options: VideoCaptureOptions,
        sink: S,
    ) -> Result<Self>
    where
        S: VideoFrameSink,
    {
        let rate = Arc::new(VideoRateControl::new(options.output_fps)?);
        let pool = Arc::new(TexturePool::new(
            graphics,
            options.output_width,
            options.output_height,
            TextureFormat::NV12,
            DEFAULT_VIDEO_TEXTURE_POOL_CAPACITY,
        )?);

        Ok(Self {
            target,
            pool,
            sink: Arc::new(sink),
            rate,
            cursor: options.cursor,
            draw_border: options.draw_border,
            control: None,
        })
    }

    /// Starts capture on a dedicated Windows Graphics Capture thread.
    ///
    /// Returns [`CaptureError::AlreadyRunning`] if the worker is still live.
    /// A worker that previously terminated is cleaned up and replaced.
    pub fn start(&mut self) -> Result<()> {
        if self.is_running() {
            return Err(CaptureError::AlreadyRunning);
        }

        self.stop()?;

        self.control = Some(
            VideoCaptureWorker {
                target: self.target.clone(),
                pool: self.pool.clone(),
                cursor: self.cursor,
                draw_border: self.draw_border,
                flags: VideoHandlerFlags {
                    sink: self.sink.clone(),
                    rate: self.rate.clone(),
                    pool: self.pool.clone(),
                },
            }
            .start()?,
        );

        tracing::info!(
            target: "capture",
            capture_target = ?self.target,
            output_fps = self.output_fps(),
            output_width = self.pool.width(),
            output_height = self.pool.height(),
            texture_count = self.pool.capacity(),
            cursor = self.cursor,
            draw_border = self.draw_border,
            "Windows Graphics Capture started"
        );

        Ok(())
    }

    /// Stops capture and waits for the capture thread to exit.
    ///
    /// Calling this method while capture is paused or stopped is a no-op.
    pub fn stop(&mut self) -> Result<()> {
        let Some(control) = self.control.take() else {
            return Ok(());
        };

        control
            .stop()
            .map_err(|error| CaptureError::Stop(error.to_string()))?;

        tracing::info!(target: "capture", "Windows Graphics Capture stopped");

        Ok(())
    }

    /// Stops capture and consumes the session.
    pub fn close(mut self) -> Result<()> {
        self.stop()
    }

    /// Changes the maximum output FPS for the running session.
    ///
    /// The next captured frame can be delivered immediately. Excess frames are
    /// dropped before texture-pool conversion and the sink.
    pub fn set_output_fps(&self, output_fps: f64) -> Result<()> {
        self.rate.set_fps(output_fps)?;

        tracing::info!(
            target: "capture",
            output_fps,
            "Windows Graphics Capture output rate updated"
        );

        Ok(())
    }

    /// Returns the configured maximum output FPS.
    pub fn output_fps(&self) -> f64 {
        self.rate.output_fps()
    }

    /// Returns whether the capture worker is currently running.
    pub fn is_running(&self) -> bool {
        self.control
            .as_ref()
            .is_some_and(|control| !control.is_finished())
    }
}

impl Drop for VideoCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

struct VideoHandlerFlags {
    sink: Arc<dyn VideoFrameSink>,
    rate: Arc<VideoRateControl>,
    pool: Arc<TexturePool>,
}

struct VideoCaptureHandler {
    sink: Arc<dyn VideoFrameSink>,
    rate: Arc<VideoRateControl>,
    pool: Arc<TexturePool>,
    limiter: VideoFrameLimiter,
    captured_frames: u64,
    dropped_frames: u64,
    last_report: Instant,
}

impl GraphicsCaptureApiHandler for VideoCaptureHandler {
    type Flags = VideoHandlerFlags;
    type Error = VideoCaptureHandlerError;

    fn new(context: Context<Self::Flags>) -> std::result::Result<Self, Self::Error> {
        Ok(Self::from_flags(context.flags))
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame<'_>,
        _capture_control: InternalCaptureControl,
    ) -> std::result::Result<(), Self::Error> {
        if !self.limiter.should_emit(&self.rate, Instant::now()) {
            return Ok(());
        }

        let timestamp = duration_from_ticks(frame.timestamp()?.Duration);
        let Some(texture) = self
            .pool
            .prepare(frame.as_raw_texture())
            .map_err(VideoCaptureHandlerError::Texture)?
        else {
            self.dropped_frames += 1;

            if self.dropped_frames.is_multiple_of(30) {
                tracing::warn!(
                    target: "capture",
                    captured = self.captured_frames,
                    dropped = self.dropped_frames,
                    available = self.pool.available(),
                    capacity = self.pool.capacity(),
                    "capture frame dropped because no texture is available"
                );
            }

            return Ok(());
        };

        self.captured_frames += 1;
        if self.last_report.elapsed() >= Duration::from_secs(1) {
            tracing::debug!(
                target: "capture",
                captured = self.captured_frames,
                dropped = self.dropped_frames,
                available = self.pool.available(),
                capacity = self.pool.capacity(),
                "capture texture-pool status"
            );

            self.last_report = Instant::now();
        }

        let captured = VideoCapturedFrame { texture, timestamp };
        let sink = self.sink.clone();

        match catch_unwind(AssertUnwindSafe(|| sink.on_frame(&captured))) {
            Ok(()) => Ok(()),
            Err(payload) => Err(VideoCaptureHandlerError::SinkPanicked(panic_message(
                payload.as_ref(),
            ))),
        }
    }
}

impl VideoCaptureHandler {
    fn from_flags(flags: VideoHandlerFlags) -> Self {
        Self {
            sink: flags.sink,
            rate: flags.rate,
            pool: flags.pool,
            limiter: VideoFrameLimiter::default(),
            captured_frames: 0,
            dropped_frames: 0,
            last_report: Instant::now(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum VideoCaptureHandlerError {
    #[error("frame sink panicked: {0}")]
    SinkPanicked(String),

    #[error("failed to read capture timestamp: {0}")]
    Timestamp(#[from] windows::core::Error),

    #[error("failed to convert captured texture: {0}")]
    Texture(#[from] crate::graphics::GraphicsError),
}

struct VideoCaptureWorker {
    target: CaptureInfo,
    pool: Arc<TexturePool>,
    flags: VideoHandlerFlags,
    cursor: bool,
    draw_border: bool,
}

impl VideoCaptureWorker {
    fn start(self) -> Result<CaptureControl<VideoCaptureHandler, VideoCaptureHandlerError>> {
        let (startup_tx, startup_rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("nictus-wgc".to_owned())
            .spawn(move || {
                let result = self.run(startup_tx);
                if let Err(error) = &result {
                    tracing::error!(target: "capture", %error, "Windows Graphics Capture worker stopped");
                }

                result
            })
            .map_err(|error| CaptureError::Start(error.to_string()))?;

        let startup = match startup_rx.recv() {
            Ok(startup) => startup,
            Err(_) => {
                return match thread.join() {
                    Ok(Ok(())) => Err(CaptureError::Start(
                        "capture thread exited before publishing its control handles".to_owned(),
                    )),
                    Ok(Err(error)) => Err(CaptureError::Start(error.to_string())),
                    Err(_) => Err(CaptureError::Start("capture thread panicked".to_owned())),
                };
            }
        };

        Ok(CaptureControl::new(thread, startup.halt, startup.callback))
    }

    fn run(
        self,
        startup_tx: mpsc::Sender<VideoCaptureStartup>,
    ) -> std::result::Result<(), GraphicsCaptureApiError<VideoCaptureHandlerError>> {
        let _apartment =
            Apartment::initialize().map_err(|_| GraphicsCaptureApiError::FailedToInitWinRT)?;

        let controller = unsafe { CreateDispatcherQueueController(dispatcher_queue_options()) }
            .map_err(|_| GraphicsCaptureApiError::FailedToCreateDispatcherQueueController)?;

        let thread_id = unsafe { GetCurrentThreadId() };
        let result = Arc::new(Mutex::new(None));
        let callback = Arc::new(Mutex::new(VideoCaptureHandler::from_flags(self.flags)));
        let item = match self.target {
            CaptureInfo::Monitor(monitor) => {
                let interop =
                    windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
                        .map_err(|error| {
                            tracing::error!(
                                target: "capture",
                                %error,
                                "failed to activate GraphicsCaptureItem factory"
                            );

                            GraphicsCaptureApiError::ItemConvertFailed
                        })?;

                let hmonitor = HMONITOR(monitor.id.raw_hmonitor());
                let item = unsafe { interop.CreateForMonitor(hmonitor) }.map_err(|error| {
                    tracing::error!(
                        target: "capture",
                        %error,
                        hmonitor = ?monitor.id.raw_hmonitor(),
                        "failed to create GraphicsCaptureItem for monitor"
                    );

                    GraphicsCaptureApiError::ItemConvertFailed
                })?;

                GraphicsCaptureItemType::Monitor((item, monitor.id.monitor))
            }
            CaptureInfo::Window(window) => window.id.window.try_into().map_err(|error| {
                tracing::error!(
                    target: "capture",
                    %error,
                    hwnd = ?window.id.raw_hwnd(),
                    "failed to create GraphicsCaptureItem for window"
                );

                GraphicsCaptureApiError::ItemConvertFailed
            })?,
        };

        let mut capture = GraphicsCaptureApi::new(
            self.pool.graphics().device().clone(),
            self.pool.graphics().context().clone(),
            item,
            callback.clone(),
            if self.cursor {
                CursorCaptureSettings::WithCursor
            } else {
                CursorCaptureSettings::WithoutCursor
            },
            if self.draw_border {
                DrawBorderSettings::WithBorder
            } else {
                DrawBorderSettings::WithoutBorder
            },
            SecondaryWindowSettings::Default,
            MinimumUpdateIntervalSettings::Default,
            DirtyRegionSettings::Default,
            ColorFormat::Bgra8,
            thread_id,
            result.clone(),
        )
        .map_err(GraphicsCaptureApiError::GraphicsCaptureApiError)?;

        capture
            .start_capture()
            .map_err(GraphicsCaptureApiError::GraphicsCaptureApiError)?;

        startup_tx
            .send(VideoCaptureStartup {
                halt: capture.halt_handle(),
                callback,
            })
            .map_err(|_| GraphicsCaptureApiError::FailedToStartCaptureThread)?;

        capture_message_loop()?;

        let async_action = controller
            .ShutdownQueueAsync()
            .map_err(|_| GraphicsCaptureApiError::FailedToShutdownDispatcherQueue)?;

        async_action
            .SetCompleted(&AsyncActionCompletedHandler::new(
                move |_, _| -> WindowsResult<()> {
                    unsafe {
                        PostQuitMessage(0);
                    }

                    Ok(())
                },
            ))
            .map_err(|_| GraphicsCaptureApiError::FailedToSetDispatcherQueueCompletedHandler)?;

        capture_message_loop()?;
        capture.stop_capture();

        if let Some(error) = result.lock().take() {
            return Err(GraphicsCaptureApiError::FrameHandlerError(error));
        }

        Ok(())
    }
}

struct VideoCaptureStartup {
    halt: Arc<AtomicBool>,
    callback: Arc<Mutex<VideoCaptureHandler>>,
}

struct Apartment;

impl Apartment {
    fn initialize() -> WindowsResult<Self> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }

        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            RoUninitialize();
        }
    }
}

const fn dispatcher_queue_options() -> DispatcherQueueOptions {
    DispatcherQueueOptions {
        dwSize: mem::size_of::<DispatcherQueueOptions>() as u32,
        threadType: DQTYPE_THREAD_CURRENT,
        apartmentType: DQTAT_COM_NONE,
    }
}

fn capture_message_loop<E>() -> std::result::Result<(), GraphicsCaptureApiError<E>> {
    let mut message = MSG::default();

    loop {
        match unsafe { GetMessageW(&mut message, None, 0, 0).0 } {
            -1 => return Err(GraphicsCaptureApiError::FailedToRunMessageLoop),
            0 => return Ok(()),
            _ => unsafe {
                let _ = TranslateMessage(&message);

                DispatchMessageW(&message);
            },
        }
    }
}

struct VideoRateControl {
    interval_nanos: AtomicU64,
    generation: AtomicU64,
    fps_bits: AtomicU64,
}

impl VideoRateControl {
    fn new(output_fps: f64) -> Result<Self> {
        let (fps_bits, interval_nanos) = Self::fps_state(output_fps)?;

        Ok(Self {
            interval_nanos: AtomicU64::new(interval_nanos),
            generation: AtomicU64::new(0),
            fps_bits: AtomicU64::new(fps_bits),
        })
    }

    fn set_fps(&self, output_fps: f64) -> Result<()> {
        let (fps_bits, interval_nanos) = Self::fps_state(output_fps)?;

        self.interval_nanos.store(interval_nanos, Ordering::Relaxed);
        self.fps_bits.store(fps_bits, Ordering::Relaxed);
        self.generation.fetch_add(1, Ordering::Release);

        Ok(())
    }

    fn output_fps(&self) -> f64 {
        f64::from_bits(self.fps_bits.load(Ordering::Relaxed))
    }

    fn snapshot(&self) -> (u64, u64) {
        (
            self.generation.load(Ordering::Acquire),
            self.interval_nanos.load(Ordering::Relaxed),
        )
    }

    fn fps_state(output_fps: f64) -> Result<(u64, u64)> {
        if !output_fps.is_finite() || output_fps <= 0.0 || output_fps > MAX_OUTPUT_FPS {
            return Err(CaptureError::InvalidOutputFps(output_fps));
        }

        let interval_nanos = (1_000_000_000.0 / output_fps).round() as u64;
        Ok((output_fps.to_bits(), interval_nanos.max(1)))
    }
}

#[derive(Default)]
struct VideoFrameLimiter {
    generation: u64,
    next_deadline: Option<Instant>,
}

impl VideoFrameLimiter {
    fn should_emit(&mut self, rate: &VideoRateControl, now: Instant) -> bool {
        let (generation, interval_nanos) = rate.snapshot();
        let interval = Duration::from_nanos(interval_nanos);

        if self.generation != generation {
            self.generation = generation;
            self.next_deadline = None;
        }

        let Some(deadline) = self.next_deadline else {
            self.next_deadline = Some(now + interval);
            return true;
        };

        if now + EARLY_FRAME_TOLERANCE < deadline {
            return false;
        }

        self.next_deadline = if now >= deadline + interval {
            Some(now + interval)
        } else {
            Some(deadline + interval)
        };

        true
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic payload".to_owned()
    }
}

fn duration_from_ticks(ticks: i64) -> Duration {
    Duration::from_nanos((ticks.max(0) as u64).saturating_mul(100))
}
