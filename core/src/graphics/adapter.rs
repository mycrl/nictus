//! DXGI adapter metadata and graphics-device selection.

use std::str::FromStr;

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter1, IDXGIFactory1,
};

use crate::graphics::{Graphics, GraphicsError};

/// A stable identifier for one physical or software DXGI adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// Policy for selecting the DXGI adapter used by a [`Graphics`] device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AdapterSelection {
    /// Select the hardware adapter with the most dedicated video memory.
    #[default]
    Auto,
    /// Let Windows and D3D11 choose the default hardware device.
    SystemDefault,
    /// Select the best matching adapter whose description contains this text.
    ///
    /// Matching is case-insensitive. Multiple matches prefer the adapter with
    /// the most dedicated video memory.
    Name(String),
    /// Select one exact DXGI adapter.
    Luid(AdapterLuid),
}

impl FromStr for AdapterSelection {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Ok(match value.trim().to_ascii_lowercase().as_str() {
            "auto" => AdapterSelection::Auto,
            "default" | "system-default" => AdapterSelection::SystemDefault,
            _ => AdapterSelection::Name(value.to_owned()),
        })
    }
}

/// Adapter discovery and [`Graphics`] device construction.
pub struct AdapterSelector;

impl AdapterSelector {
    /// Enumerates all DXGI adapters currently visible to the process.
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

    /// Creates a D3D11 graphics device according to `selection`.
    pub fn create_graphics(selection: AdapterSelection) -> Result<Graphics, GraphicsError> {
        tracing::info!(
            target: "graphics",
            selection = ?selection,
            "creating Nictus graphics device"
        );

        match selection {
            AdapterSelection::SystemDefault => Graphics::new(),
            AdapterSelection::Luid(luid) => Graphics::new_for_adapter(luid),
            AdapterSelection::Name(name) => {
                let wanted = name.trim().to_lowercase();
                let adapter = Self::available_adapters()?
                    .into_iter()
                    .filter(|adapter| {
                        !adapter.software && adapter.name.to_lowercase().contains(&wanted)
                    })
                    .max_by_key(|adapter| adapter.dedicated_video_memory)
                    .ok_or(GraphicsError::AdapterNameNotFound(name))?;

                tracing::info!(
                    target: "graphics",
                    adapter = %adapter.name,
                    luid = ?adapter.luid,
                    "selected matching D3D11 adapter"
                );

                Graphics::new_for_adapter(adapter.luid)
            }
            AdapterSelection::Auto => {
                let adapter = Self::available_adapters()?
                    .into_iter()
                    .filter(|adapter| !adapter.software)
                    .max_by_key(|adapter| adapter.dedicated_video_memory);

                let Some(adapter) = adapter else {
                    tracing::warn!(
                        target: "graphics",
                        "no hardware adapter was enumerated; using the Windows default D3D11 adapter"
                    );

                    return Graphics::new();
                };

                tracing::info!(
                    target: "graphics",
                    adapter = %adapter.name,
                    luid = ?adapter.luid,
                    dedicated_video_memory = adapter.dedicated_video_memory,
                    "selected D3D11 adapter with the largest dedicated video memory"
                );

                Graphics::new_for_adapter(adapter.luid)
            }
        }
    }
}

pub(crate) fn adapter_for_luid(adapter_luid: AdapterLuid) -> Result<IDXGIAdapter1, GraphicsError> {
    let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>()? };
    let mut index = 0;

    loop {
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(_) => return Err(GraphicsError::AdapterNotFound),
        };
        let description = unsafe { adapter.GetDesc1() }?;

        if description.AdapterLuid.LowPart == adapter_luid.low_part
            && description.AdapterLuid.HighPart == adapter_luid.high_part
        {
            return Ok(adapter);
        }

        index += 1;
    }
}
