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
};

use windows_future::AsyncActionCompletedHandler;

use crate::{
    graphics::Texture,
    sender::{
        capture::{CaptureError, Result},
        texture_slots::{TextureSlots, TextureSlotsError},
    },
};

const EARLY_FRAME_TOLERANCE: Duration = Duration::from_micros(500);
const MAX_OUTPUT_FPS: f64 = 1_000.0;

/// Stable handle for one monitor returned by [`list_monitors`].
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

/// Metadata for one active display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    /// Opaque monitor handle accepted by [`VideoCapture::new`].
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

/// One captured video frame backed by a slot-pool lease.
pub struct VideoCapturedFrame {
    texture: Texture,
    timestamp: Duration,
}

impl VideoCapturedFrame {
    /// Returns the converted target texture.
    pub fn texture(&self) -> &Texture {
        &self.texture
    }

    /// Returns the target width in pixels.
    pub fn width(&self) -> u32 {
        self.texture.width()
    }

    /// Returns the target height in pixels.
    pub fn height(&self) -> u32 {
        self.texture.height()
    }

    /// Returns the capture timestamp relative to the Windows Graphics Capture
    /// clock.
    pub fn timestamp(&self) -> Duration {
        self.timestamp
    }
}

/// Receives captured frames directly from the Windows capture thread.
///
/// `on_frame` is called after rate limiting and direct GPU conversion into a
/// slot texture. It must return quickly and must not block.
pub trait VideoFrameSink: Send + Sync + 'static {
    /// Handles one independently owned captured frame.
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

/// Options for a display capture session.
#[derive(Clone, Copy, Debug)]
pub struct VideoCaptureOptions {
    /// Maximum callback rate.
    pub output_fps: f64,
    /// Include the Windows cursor in captured frames.
    pub cursor: bool,
    /// Draw the Windows Graphics Capture border when the OS allows it.
    pub draw_border: bool,
}

impl Default for VideoCaptureOptions {
    fn default() -> Self {
        Self {
            output_fps: 60.0,
            cursor: false,
            draw_border: false,
        }
    }
}

/// A display capture session using one reusable texture-slot pool.
///
/// ```no_run
/// use std::sync::Arc;
///
/// use nictus_core::{
///     graphics::{Graphics, TextureFormat},
///     sender::capture::video::{
///         VideoCapture, VideoCapturedFrame, VideoFrameSink, list_monitors,
///     },
///     sender::texture_slots::TextureSlots,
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
/// let slots = Arc::new(TextureSlots::new(
///     graphics,
///     1920,
///     1080,
///     TextureFormat::NV12,
///     8,
/// )?);
/// let monitor = list_monitors()?.into_iter().next().ok_or("no monitor")?;
/// let mut capture = VideoCapture::new(monitor.id, slots, Arc::new(Sink), 60.0)?;
/// capture.start()?;
/// capture.set_output_fps(30.0)?;
/// capture.stop()?;
/// # Ok(())
/// # }
/// ```
pub struct VideoCapture {
    monitor: MonitorId,
    slots: Arc<TextureSlots>,
    sink: Arc<dyn VideoFrameSink>,
    rate: Arc<VideoRateControl>,
    cursor: bool,
    draw_border: bool,
    control: Option<CaptureControl<VideoCaptureHandler, VideoCaptureHandlerError>>,
}

impl VideoCapture {
    /// Creates a paused capture session for one monitor.
    pub fn new<S>(
        monitor: MonitorId,
        slots: Arc<TextureSlots>,
        sink: S,
        output_fps: f64,
    ) -> Result<Self>
    where
        S: VideoFrameSink,
    {
        Self::new_with_options(
            monitor,
            slots,
            sink,
            VideoCaptureOptions {
                output_fps,
                ..VideoCaptureOptions::default()
            },
        )
    }

    /// Creates a paused capture session with explicit capture options.
    pub fn new_with_options<S>(
        monitor: MonitorId,
        slots: Arc<TextureSlots>,
        sink: S,
        options: VideoCaptureOptions,
    ) -> Result<Self>
    where
        S: VideoFrameSink,
    {
        Ok(Self {
            monitor,
            slots,
            sink: Arc::new(sink),
            rate: Arc::new(VideoRateControl::new(options.output_fps)?),
            cursor: options.cursor,
            draw_border: options.draw_border,
            control: None,
        })
    }

    /// Starts capture on a dedicated Windows Graphics Capture thread.
    pub fn start(&mut self) -> Result<()> {
        if self.is_running() {
            return Err(CaptureError::AlreadyRunning);
        }

        self.stop()?;

        let flags = VideoHandlerFlags {
            sink: self.sink.clone(),
            rate: self.rate.clone(),
            slots: self.slots.clone(),
        };

        let worker = VideoCaptureWorker {
            monitor: self.monitor,
            slots: self.slots.clone(),
            flags,
            cursor: self.cursor,
            draw_border: self.draw_border,
        };

        self.control = Some(worker.start()?);

        tracing::info!(
            target: "capture",
            monitor = ?self.monitor,
            output_fps = self.output_fps(),
            output_width = self.slots.width(),
            output_height = self.slots.height(),
            slot_count = self.slots.capacity(),
            cursor = self.cursor,
            draw_border = self.draw_border,
            "Windows Graphics Capture started"
        );

        Ok(())
    }

    /// Stops capture and waits for the capture thread to exit.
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
    /// dropped before texture-slot conversion and the sink.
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
    slots: Arc<TextureSlots>,
}

struct VideoCaptureHandler {
    sink: Arc<dyn VideoFrameSink>,
    rate: Arc<VideoRateControl>,
    slots: Arc<TextureSlots>,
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
            .slots
            .prepare(frame.as_raw_texture())
            .map_err(VideoCaptureHandlerError::Texture)?
        else {
            self.dropped_frames += 1;
            if self.dropped_frames.is_multiple_of(30) {
                tracing::warn!(
                    target: "capture",
                    captured = self.captured_frames,
                    dropped = self.dropped_frames,
                    available = self.slots.available(),
                    capacity = self.slots.capacity(),
                    "capture frame dropped because no texture slot is available"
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
                available = self.slots.available(),
                capacity = self.slots.capacity(),
                "capture texture-slot status"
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
            slots: flags.slots,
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

    #[error("failed to prepare captured texture: {0}")]
    Texture(#[from] TextureSlotsError),
}

struct VideoCaptureWorker {
    monitor: MonitorId,
    slots: Arc<TextureSlots>,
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
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|error| {
                tracing::error!(
                    target: "capture",
                    %error,
                    "failed to activate GraphicsCaptureItem factory"
                );

                GraphicsCaptureApiError::ItemConvertFailed
            })?;

        let monitor = HMONITOR(self.monitor.raw_hmonitor());
        let item = unsafe { interop.CreateForMonitor(monitor) }.map_err(|error| {
            tracing::error!(
                target: "capture",
                %error,
                hmonitor = ?self.monitor.raw_hmonitor(),
                "failed to create GraphicsCaptureItem for monitor"
            );

            GraphicsCaptureApiError::ItemConvertFailed
        })?;

        let item = GraphicsCaptureItemType::Monitor((item, self.monitor.monitor));
        let mut capture = GraphicsCaptureApi::new(
            self.slots.graphics().device().clone(),
            self.slots.graphics().context().clone(),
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
