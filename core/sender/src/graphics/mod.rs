//! Windows hardware interop for Nictus video components.
//!
//! One [`Graphics`] value owns the D3D11 device shared by capture, conversion,
//! and encoding. Media textures retain that device through an [`std::sync::Arc`], so
//! texture lifetime does not depend on capture-frame callbacks.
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

use parking_lot::Mutex;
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
            Dxgi::{
                CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter, IDXGIAdapter1,
                IDXGIDevice, IDXGIFactory1,
            },
        },
    },
    core::Interface,
};

use crate::convert::video::HardwareConverter;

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

    /// The GPU image converter failed.
    #[error(transparent)]
    Converter(#[from] crate::convert::video::HardwareConverterError),

    /// A source and target texture use different D3D11 devices.
    #[error("D3D11 textures belong to different devices")]
    DeviceMismatch,

    /// A software frame cannot be produced for the requested texture.
    #[error("texture cannot be converted to an I420 software frame")]
    InvalidSoftwareFrame,

    /// Texture-pool dimensions, format, or capacity are invalid.
    #[error("invalid texture-slot configuration")]
    InvalidTextureSlotConfiguration,

    /// No DXGI adapter with the requested LUID is available to the process.
    #[error("the requested DXGI adapter was not found")]
    AdapterNotFound,

    /// No DXGI adapter description matched the configured name.
    #[error("no DXGI adapter matched `{0}`")]
    AdapterNameNotFound(String),
}

/// A stable identifier for one physical or software DXGI adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct AdapterLuid {
    /// Low 32 bits of the adapter LUID.
    pub low_part: u32,
    /// Signed high 32 bits of the adapter LUID.
    pub high_part: i32,
}

impl AdapterLuid {
    /// Creates an adapter identifier from the two LUID components.
    pub const fn new(low_part: u32, high_part: i32) -> Self {
        Self {
            low_part,
            high_part,
        }
    }
}

/// Metadata for one DXGI adapter available to the process.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize, serde::Serialize))]
pub struct AdapterInfo {
    /// Stable adapter identifier.
    pub luid: AdapterLuid,
    /// Human-readable adapter description.
    pub name: String,
    /// PCI vendor identifier.
    pub vendor_id: u32,
    /// PCI device identifier.
    pub device_id: u32,
    /// Dedicated video memory reported by DXGI.
    pub dedicated_video_memory: usize,
    /// Whether DXGI identifies this adapter as a software renderer.
    pub software: bool,
}

/// The single D3D11 device shared by capture, conversion, and encoding.
///
/// The immediate context is marked multithread-protected when the device is
/// created. Components that own reusable D3D11 Video Processor state still
/// serialize access to that state explicitly. The device owns one converter
/// shared by all texture pools, textures, and downloaders created on it.
pub struct Graphics {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    adapter_luid: AdapterLuid,
    converter: Mutex<HardwareConverter>,
}

impl Graphics {
    /// Creates a hardware D3D11 device with capture and video support.
    ///
    /// This constructor uses the system default hardware device. Callers that
    /// need deterministic encoder placement should use
    /// [`Graphics::new_for_adapter`] or the higher-level
    /// [`crate::Nictus::new_with_adapter_selection`] API.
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

    /// Enumerates all DXGI adapters currently visible to the process.
    ///
    /// Software adapters are included and marked through
    /// [`AdapterInfo::software`].
    ///
    /// ```no_run
    /// use nictus_core::graphics::Graphics;
    ///
    /// for adapter in Graphics::available_adapters()? {
    ///     println!("{}: {:?}", adapter.name, adapter.luid);
    /// }
    /// # Ok::<(), nictus_core::graphics::GraphicsError>(())
    /// ```
    pub fn available_adapters() -> Result<Vec<AdapterInfo>, GraphicsError> {
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }?;
        let mut adapters = Vec::new();
        let mut index = 0;

        loop {
            let adapter = match unsafe { factory.EnumAdapters1(index) } {
                Ok(adapter) => adapter,
                Err(_) => break,
            };

            let description = unsafe { adapter.GetDesc1() }?;
            let name_len = description
                .Description
                .iter()
                .position(|character| *character == 0)
                .unwrap_or(description.Description.len());

            adapters.push(AdapterInfo {
                luid: AdapterLuid::new(
                    description.AdapterLuid.LowPart,
                    description.AdapterLuid.HighPart,
                ),
                name: String::from_utf16_lossy(&description.Description[..name_len]),
                vendor_id: description.VendorId,
                device_id: description.DeviceId,
                dedicated_video_memory: description.DedicatedVideoMemory,
                software: description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
            });

            index += 1;
        }

        let software_adapters = adapters.iter().filter(|adapter| adapter.software).count();

        tracing::info!(
            target: "graphics",
            total_adapters = adapters.len(),
            hardware_adapters = adapters.len() - software_adapters,
            software_adapters,
            "enumerated DXGI adapters"
        );

        Ok(adapters)
    }

    /// Creates a D3D11 device on one specific DXGI adapter.
    ///
    /// Engine integrations use this constructor so shared engine textures and
    /// Nictus conversion and encoding resources belong to the same GPU. The
    /// adapter is selected by LUID rather than enumeration order. The
    /// constructor itself accepts any enumerated adapter; callers that require
    /// hardware-only placement should reject [`AdapterInfo::software`] first.
    pub fn new_for_adapter(adapter_luid: AdapterLuid) -> Result<Self, GraphicsError> {
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }?;
        let mut index = 0;

        loop {
            let adapter = match unsafe { factory.EnumAdapters1(index) } {
                Ok(adapter) => adapter,
                Err(_) => {
                    return Err(GraphicsError::AdapterNotFound);
                }
            };

            let description = unsafe { adapter.GetDesc1() }?;
            if description.AdapterLuid.LowPart == adapter_luid.low_part
                && description.AdapterLuid.HighPart == adapter_luid.high_part
            {
                return Self::create(Some(adapter));
            }

            index += 1;
        }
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

        let converter = Mutex::new(HardwareConverter::new(&device, &context)?);

        Ok(Self {
            device,
            context,
            adapter_luid,
            converter,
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

    /// Returns whether `device` is the underlying COM device used by this
    /// graphics context.
    ///
    /// ```no_run
    /// use nictus_core::graphics::Graphics;
    ///
    /// let graphics = Graphics::new()?;
    /// assert!(graphics.uses_device(graphics.device()));
    /// # Ok::<(), nictus_core::graphics::GraphicsError>(())
    /// ```
    pub fn uses_device(&self, device: &ID3D11Device) -> bool {
        self.device.as_raw() == device.as_raw()
    }

    /// Returns a retained native device handle for transfer to FFmpeg.
    ///
    /// The caller owns one strong reference and must release it exactly once.
    /// FFmpeg's D3D11 hardware-device context releases the device when freed.
    pub fn retain_device_handle(&self) -> *mut c_void {
        let device = ManuallyDrop::new(self.device.clone());
        device.as_raw().cast()
    }

    /// Returns a retained native immediate-context handle for transfer to
    /// FFmpeg.
    ///
    /// The caller owns one strong reference and must release it exactly once.
    /// FFmpeg's D3D11 hardware-device context releases the context when freed.
    pub fn retain_context_handle(&self) -> *mut c_void {
        let context = ManuallyDrop::new(self.context.clone());
        context.as_raw().cast()
    }

    /// Returns the video processor shared by resources on this device.
    ///
    /// The converter is created and validated with the device and is owned only
    /// by this `Graphics`. It holds its own D3D11 interfaces but no `Graphics`
    /// reference. Borrowing the mutex avoids cloning an `Arc` for every
    /// conversion; locking it serializes access to processor state.
    pub(crate) fn converter(&self) -> &Mutex<HardwareConverter> {
        &self.converter
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        tracing::info!(
            target: "graphics",
            "dropping shared D3D11 graphics device and immediate context"
        );

        // The COM device and context are released by their own fields
        // immediately after this Drop implementation returns.
    }
}
