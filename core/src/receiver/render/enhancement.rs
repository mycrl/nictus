//! Public receiver-side video enhancement configuration.

/// NVIDIA RTX Video Super Resolution quality level.
///
/// Higher levels perform more reconstruction work and may increase GPU latency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoEnhancementQuality {
    /// Lowest-cost VSR model.
    Low,
    /// Balanced VSR model.
    #[default]
    Medium,
    /// Higher-quality VSR model.
    High,
    /// Highest-quality VSR model.
    Ultra,
}

impl VideoEnhancementQuality {
    pub const fn ngx_level(self) -> u32 {
        match self {
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
            Self::Ultra => 4,
        }
    }
}

/// Runtime configuration for receiver-side video enhancement.
///
/// Enhancement is disabled by default. When enabled, frames whose presentation
/// target is smaller than the decoded frame use the normal D3D11 path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoEnhancementConfig {
    /// Whether NVIDIA RTX Video Super Resolution is applied.
    pub enabled: bool,
    /// VSR quality level used while enhancement is enabled.
    pub quality: VideoEnhancementQuality,
}

impl VideoEnhancementConfig {
    /// Creates an enabled VSR configuration with the selected quality.
    pub const fn enabled(quality: VideoEnhancementQuality) -> Self {
        Self {
            enabled: true,
            quality,
        }
    }
}

/// Current availability of receiver-side video enhancement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoEnhancementState {
    /// Enhancement is disabled by the caller.
    #[default]
    Disabled,
    /// Enhancement is ready and will be used for eligible frames.
    Active,
    /// This GPU or driver does not support VSR, or initialization or evaluation failed.
    Unavailable,
}
