//! Low-latency Windows desktop video and system-audio capture.
//!
//! Live video capture is exposed through [`video::VideoCapture`], audio capture
//! through [`audio::AudioCapture`], and one-shot screen snapshots through
//! [`snapshot`].

pub mod audio;
pub mod video;

use std::sync::OnceLock;

use windows::Win32::{
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
        CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits,
        GetMonitorInfoW, HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject,
    },
    System::Com::CoIncrementMTAUsage,
};

use crate::capture::video::MonitorId;

static RUNTIME_INITIALIZED: OnceLock<std::result::Result<(), String>> = OnceLock::new();

/// Errors returned by display discovery, live capture, and snapshots.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CaptureError {
    /// The Windows Runtime could not be initialized for capture.
    #[error("Windows Runtime initialization failed: {0}")]
    WindowsRuntime(String),

    /// Monitor discovery failed.
    #[error("monitor discovery failed: {0}")]
    Monitor(#[from] windows_capture::monitor::Error),

    /// Window discovery failed.
    #[error("window discovery failed: {0}")]
    Window(#[from] windows_capture::window::Error),

    /// The capture worker could not be started.
    #[error("capture start failed: {0}")]
    Start(String),

    /// The capture worker could not be stopped.
    #[error("capture stop failed: {0}")]
    Stop(String),

    /// Capture is already running.
    #[error("capture is already running")]
    AlreadyRunning,

    /// The shared graphics device could not create capture resources.
    #[error("graphics failed: {0}")]
    Graphics(#[from] crate::graphics::GraphicsError),

    /// Output FPS must be finite, positive, and no greater than 1000.
    #[error("invalid output FPS: {0}")]
    InvalidOutputFps(f64),

    /// A one-shot snapshot could not copy the display.
    #[error("snapshot failed: {0}")]
    Snapshot(String),
}

/// Result type used by this crate.
pub type Result<T> = std::result::Result<T, CaptureError>;

/// Keeps the process-wide multithreaded COM apartment available to capture
/// workers.
///
/// `windows-capture` initializes WinRT on every capture worker and releases its
/// thread initialization when that worker exits. Keep one MTA usage reference
/// alive for the process lifetime so capture threads can be created repeatedly.
///
/// This does not initialize COM on the calling thread, so applications whose
/// UI or engine thread already uses an STA can initialize Nictus Core without
/// changing that thread's apartment.
pub fn initialize() -> Result<()> {
    // SAFETY: `CoIncrementMTAUsage` has no pointer arguments. The returned
    // cookie is deliberately retained for the process lifetime rather than
    // decremented, which keeps the MTA available after individual capture
    // workers release their own apartment references.
    match RUNTIME_INITIALIZED.get_or_init(|| {
        unsafe { CoIncrementMTAUsage() }
            .map(|_| ())
            .map_err(|error| error.to_string())
    }) {
        Ok(()) => Ok(()),
        Err(error) => Err(CaptureError::WindowsRuntime(error.clone())),
    }
}

/// One CPU-readable screen snapshot.
///
/// Every row contains exactly `width * 4` bytes with no padding. The first
/// byte of each pixel is blue, followed by green, red, and alpha. GDI does not
/// define a useful alpha value for this capture path; treat the fourth byte as
/// opaque image data rather than a premultiplied or coverage mask.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct Snapshot {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bytes per pixel row in [`Snapshot::pixels_bgra`].
    pub stride: u32,
    /// Top-down, tightly packed BGRA pixel data.
    ///
    /// Its length is `stride * height`, and `stride == width * 4`.
    pub pixels_bgra: Vec<u8>,
}

/// Captures one display frame with the GDI screen-copy API.
///
/// This is intended for infrequent thumbnails or snapshots. The cursor is not
/// included, and this path must not be used for continuous capture. It can
/// only copy what GDI exposes on the caller's interactive desktop; protected
/// content, secure desktops, and some hardware overlays can be blank.
///
/// ```no_run
/// use nictus_core::capture::{snapshot, video::list_monitors};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let monitor = list_monitors()?.into_iter().next().ok_or("no monitor")?;
/// let image = snapshot(monitor.id)?;
/// println!("{}x{}", image.width, image.height);
/// # Ok(())
/// # }
/// ```
pub fn snapshot(monitor: MonitorId) -> Result<Snapshot> {
    let mut monitor_info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };

    let success = unsafe { GetMonitorInfoW(HMONITOR(monitor.raw_hmonitor()), &mut monitor_info) };
    if !success.as_bool() {
        return Err(CaptureError::Snapshot("GetMonitorInfoW failed".to_owned()));
    }

    let bounds = monitor_info.rcMonitor;
    let width = bounds.right.saturating_sub(bounds.left);
    let height = bounds.bottom.saturating_sub(bounds.top);
    if width <= 0 || height <= 0 {
        return Err(CaptureError::Snapshot(
            "monitor has no drawable area".to_owned(),
        ));
    }

    let screen = unsafe { GetDC(None) };
    if screen.is_invalid() {
        return Err(CaptureError::Snapshot(
            "GetDC returned no display DC".to_owned(),
        ));
    }

    let memory = unsafe { CreateCompatibleDC(Some(screen)) };
    if memory.is_invalid() {
        unsafe {
            ReleaseDC(None, screen);
        }

        return Err(CaptureError::Snapshot(
            "CreateCompatibleDC failed".to_owned(),
        ));
    }

    let bitmap = unsafe { CreateCompatibleBitmap(screen, width, height) };
    if bitmap.is_invalid() {
        unsafe {
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
        }

        return Err(CaptureError::Snapshot(
            "CreateCompatibleBitmap failed".to_owned(),
        ));
    }

    let previous = unsafe { SelectObject(memory, bitmap.into()) };
    if previous.is_invalid() {
        unsafe {
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
        }

        return Err(CaptureError::Snapshot("SelectObject failed".to_owned()));
    }

    let result = copy_display_to_bgra(
        screen,
        memory,
        bitmap,
        bounds.left,
        bounds.top,
        width,
        height,
    );

    unsafe {
        SelectObject(memory, previous);

        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);

        ReleaseDC(None, screen);
    }

    result
}

fn copy_display_to_bgra(
    screen: windows::Win32::Graphics::Gdi::HDC,
    memory: windows::Win32::Graphics::Gdi::HDC,
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    source_x: i32,
    source_y: i32,
    width: i32,
    height: i32,
) -> Result<Snapshot> {
    unsafe {
        BitBlt(
            memory,
            0,
            0,
            width,
            height,
            Some(screen),
            source_x,
            source_y,
            SRCCOPY | CAPTUREBLT,
        )
    }
    .map_err(|error| CaptureError::Snapshot(format!("BitBlt failed: {error}")))?;

    let stride = u32::try_from(width)
        .ok()
        .and_then(|width| width.checked_mul(4))
        .ok_or_else(|| CaptureError::Snapshot("snapshot row size overflow".to_owned()))?;

    let capacity = usize::try_from(stride)
        .ok()
        .and_then(|stride| stride.checked_mul(height as usize))
        .ok_or_else(|| CaptureError::Snapshot("snapshot size overflow".to_owned()))?;

    let mut pixels = vec![0; capacity];
    let mut bitmap_info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: capacity as u32,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };

    let lines = unsafe {
        GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut bitmap_info,
            DIB_RGB_COLORS,
        )
    };

    if lines == 0 {
        return Err(CaptureError::Snapshot("GetDIBits failed".to_owned()));
    }

    Ok(Snapshot {
        width: width as u32,
        height: height as u32,
        stride,
        pixels_bgra: pixels,
    })
}
