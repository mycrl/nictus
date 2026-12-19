//! Shared D3D11 device and immediate-context ownership.
//!
//! One [`Graphics`] value owns the D3D11 device shared by capture, decoding,
//! rendering, conversion, and encoding. Texture values retain that device
//! through an `Arc<Graphics>`.
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use nictus_core::graphics::Graphics;
//!
//! let graphics = Arc::new(Graphics::new()?);
//! let _device = graphics.device();
//! # Ok::<(), nictus_core::graphics::GraphicsError>(())
//! ```

use std::{ffi::c_void, mem::ManuallyDrop};

use thiserror::Error;
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL,
                D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
            },
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
                ID3D11Multithread,
            },
            Dxgi::{IDXGIAdapter, IDXGIAdapter1, IDXGIDevice},
        },
    },
    core::Interface,
};

use crate::graphics::adapter::{AdapterLuid, adapter_for_luid};

/// Failure while creating or using shared D3D11 graphics resources.
#[derive(Debug, Error)]
pub enum GraphicsError {
    /// A Windows or Direct3D API call failed.
    #[error(transparent)]
    Windows(#[from] windows::core::Error),

    /// Direct3D returned no texture after a successful creation call.
    #[error("D3D11 texture creation returned no texture")]
    TextureCreationFailed,

    /// Direct3D returned no device or immediate context.
    #[error("D3D11 device creation returned no device or context")]
    DeviceCreationFailed,

    /// No DXGI adapter with the requested LUID is available to the process.
    #[error("the requested DXGI adapter was not found")]
    AdapterNotFound,

    /// No DXGI adapter description matched the configured name.
    #[error("no DXGI adapter matched `{0}`")]
    AdapterNameNotFound(String),
}

/// The single D3D11 device shared by capture, decoding, rendering, conversion,
/// and encoding.
///
/// The immediate context is protected for use from multiple threads. GPU
/// conversion remains serialized by the internal converter mutex.
pub struct Graphics {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    adapter_luid: AdapterLuid,
}

impl Graphics {
    /// Creates a hardware D3D11 device with capture and video support.
    ///
    /// This constructor uses the system default hardware device. Callers that
    /// need deterministic encoder placement should use
    /// [`Graphics::new_for_adapter`] or the higher-level
    /// [`crate::Runtime::create_nictus_with_adapter_selection`] API.
    ///
    /// ```no_run
    /// use nictus_core::graphics::Graphics;
    ///
    /// let graphics = Graphics::new()?;
    /// let _device = graphics.device();
    /// # Ok::<(), nictus_core::graphics::GraphicsError>(())
    /// ```
    pub fn new() -> Result<Self, GraphicsError> {
        Self::create(None)
    }

    /// Creates a hardware D3D11 device on one specific DXGI adapter.
    ///
    /// Engine integrations use this constructor so shared engine textures and
    /// Nictus conversion and encoding resources belong to the same GPU.
    pub fn new_for_adapter(adapter_luid: AdapterLuid) -> Result<Self, GraphicsError> {
        Self::create(Some(adapter_for_luid(adapter_luid)?))
    }

    fn create(adapter: Option<IDXGIAdapter1>) -> Result<Self, GraphicsError> {
        let (device, context) = unsafe {
            let (mut device, mut context, mut feature_level) =
                (None, None, D3D_FEATURE_LEVEL::default());
            let driver_type = if adapter.is_some() {
                D3D_DRIVER_TYPE_UNKNOWN
            } else {
                D3D_DRIVER_TYPE_HARDWARE
            };

            D3D11CreateDevice(
                adapter
                    .as_ref()
                    .map(IDXGIAdapter1::cast::<IDXGIAdapter>)
                    .transpose()?
                    .as_ref(),
                driver_type,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut feature_level),
                Some(&mut context),
            )?;

            (
                device.ok_or(GraphicsError::DeviceCreationFailed)?,
                context.ok_or(GraphicsError::DeviceCreationFailed)?,
            )
        };

        unsafe {
            let _ = device
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
        }

        let adapter_luid = {
            let dxgi_device = device.cast::<IDXGIDevice>()?;
            let adapter = unsafe { dxgi_device.GetAdapter()? };
            let description = unsafe { adapter.GetDesc()? };
            let adapter_luid = AdapterLuid::new(
                description.AdapterLuid.LowPart,
                description.AdapterLuid.HighPart,
            );

            let name_len = description
                .Description
                .iter()
                .position(|character| *character == 0)
                .unwrap_or(description.Description.len());

            tracing::info!(
                target: "graphics",
                adapter = %String::from_utf16_lossy(&description.Description[..name_len]),
                vendor_id = format_args!("0x{:04x}", description.VendorId),
                device_id = format_args!("0x{:04x}", description.DeviceId),
                luid = ?description.AdapterLuid,
                "created shared D3D11 graphics"
            );

            adapter_luid
        };

        Ok(Self {
            device,
            context,
            adapter_luid,
        })
    }

    /// Returns the shared D3D11 device.
    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    /// Returns the shared immediate D3D11 context.
    pub fn context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    /// Returns the DXGI adapter that owns this device.
    ///
    /// ```no_run
    /// use nictus_core::graphics::Graphics;
    ///
    /// let graphics = Graphics::new()?;
    /// println!("{:?}", graphics.adapter_luid());
    /// # Ok::<(), nictus_core::graphics::GraphicsError>(())
    /// ```
    pub fn adapter_luid(&self) -> AdapterLuid {
        self.adapter_luid
    }

    /// Returns a retained native device handle for transfer to FFmpeg.
    ///
    /// The caller owns one strong reference and must release it exactly once.
    /// FFmpeg's D3D11 hardware-device context releases the device when freed.
    pub(crate) fn retain_device_handle(&self) -> *mut c_void {
        let device = ManuallyDrop::new(self.device.clone());
        device.as_raw().cast()
    }

    /// Returns a retained native immediate-context handle for transfer to
    /// FFmpeg.
    ///
    /// The caller owns one strong reference and must release it exactly once.
    /// FFmpeg's D3D11 hardware-device context releases the context when freed.
    pub(crate) fn retain_context_handle(&self) -> *mut c_void {
        let context = ManuallyDrop::new(self.context.clone());
        context.as_raw().cast()
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        tracing::info!(
            target: "graphics",
            "dropping shared D3D11 device and immediate context"
        );

        // The COM device and context are released by their own fields
        // immediately after this Drop implementation returns.
    }
}
