//! Source-independent luminance and target-difference frames.

use std::{fmt, sync::Arc};

use thiserror::Error;

const RANGE_EPSILON: f32 = 1.0e-5;

/// Identifies one supervised frame within a source.
///
/// The trainer pairs a [`LumaFrame`] and its [`DifferenceFrame`] only when both
/// values are equal. `frame_id` need not be consecutive; temporal encoding is
/// deliberately left to the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameKey {
    /// Stable identifier of the producer or stream.
    pub source_id: u64,
    /// Producer-defined identifier of the frame in that source.
    pub frame_id: u64,
}

impl FrameKey {
    /// Creates a key for one frame supplied by a source.
    pub const fn new(source_id: u64, frame_id: u64) -> Self {
        Self {
            source_id,
            frame_id,
        }
    }
}

impl fmt::Display for FrameKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.source_id, self.frame_id)
    }
}

/// A source-provided luminance frame in normalized `[0, 1]` space.
///
/// The frame is the observed input to the model, typically decoded after lossy
/// compression. Pixels use row-major single-channel layout and are immutable
/// once accepted by an ingress handle.
#[derive(Debug, Clone)]
pub struct LumaFrame {
    key: FrameKey,
    width: u32,
    height: u32,
    pixels: Arc<[f32]>,
}

impl LumaFrame {
    /// Validates and wraps one normalized luminance frame.
    pub fn new(
        key: FrameKey,
        width: u32,
        height: u32,
        pixels: impl Into<Arc<[f32]>>,
    ) -> Result<Self, FrameError> {
        let pixels = pixels.into();
        validate_geometry(key, width, height, pixels.len())?;

        if let Some((index, value)) = pixels.iter().copied().enumerate().find(|(_, value)| {
            !value.is_finite() || *value < -RANGE_EPSILON || *value > 1.0 + RANGE_EPSILON
        }) {
            return Err(FrameError::LumaOutOfRange { key, index, value });
        }

        Ok(Self {
            key,
            width,
            height,
            pixels,
        })
    }

    /// Returns the identity used to pair this frame with its supervision.
    pub const fn key(&self) -> FrameKey {
        self.key
    }

    /// Returns the frame width in pixels.
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Returns the frame height in pixels.
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Returns the row-major normalized luminance samples.
    pub fn pixels(&self) -> &[f32] {
        &self.pixels
    }

    /// Returns a shared view suitable for zero-copy queuing.
    pub fn shared_pixels(&self) -> Arc<[f32]> {
        Arc::clone(&self.pixels)
    }
}

/// A source-provided target correction in normalized luminance units.
///
/// Its samples are `target_luminance - input_luminance`. For an observed frame
/// `x`, the trainer reconstructs the supervised target as `x + difference` and
/// trains the residual model to predict that difference from `x` alone.
#[derive(Debug, Clone)]
pub struct DifferenceFrame {
    key: FrameKey,
    width: u32,
    height: u32,
    pixels: Arc<[f32]>,
}

impl DifferenceFrame {
    /// Validates and wraps one signed target-difference frame.
    pub fn new(
        key: FrameKey,
        width: u32,
        height: u32,
        pixels: impl Into<Arc<[f32]>>,
    ) -> Result<Self, FrameError> {
        let pixels = pixels.into();
        validate_geometry(key, width, height, pixels.len())?;

        if let Some((index, value)) = pixels
            .iter()
            .copied()
            .enumerate()
            .find(|(_, value)| !value.is_finite() || value.abs() > 1.0 + RANGE_EPSILON)
        {
            return Err(FrameError::DifferenceOutOfRange { key, index, value });
        }

        Ok(Self {
            key,
            width,
            height,
            pixels,
        })
    }

    /// Returns the identity used to pair this difference with its input frame.
    pub const fn key(&self) -> FrameKey {
        self.key
    }

    /// Returns the frame width in pixels.
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Returns the frame height in pixels.
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Returns the row-major signed luminance corrections.
    pub fn pixels(&self) -> &[f32] {
        &self.pixels
    }

    /// Returns a shared view suitable for zero-copy queuing.
    pub fn shared_pixels(&self) -> Arc<[f32]> {
        Arc::clone(&self.pixels)
    }
}

/// One validated input frame and its target correction.
#[derive(Debug, Clone)]
pub struct SupervisedFrame {
    key: FrameKey,
    width: u32,
    height: u32,
    input: Arc<[f32]>,
    difference: Arc<[f32]>,
}

impl SupervisedFrame {
    /// Pairs a validated input frame and target difference.
    pub fn new(input: LumaFrame, difference: DifferenceFrame) -> Result<Self, PairValidationError> {
        if input.key != difference.key {
            return Err(PairValidationError::KeyMismatch {
                frame: input.key,
                difference: difference.key,
            });
        }

        if input.width != difference.width || input.height != difference.height {
            return Err(PairValidationError::GeometryMismatch {
                key: input.key,
                input: [input.width, input.height],
                difference: [difference.width, difference.height],
            });
        }

        for index in 0..input.pixels.len() {
            let input_value = input.pixels[index];
            let difference_value = difference.pixels[index];
            let target = input_value + difference_value;

            if !(-RANGE_EPSILON..=1.0 + RANGE_EPSILON).contains(&target) {
                return Err(PairValidationError::TargetOutOfRange {
                    key: input.key,
                    index,
                    input: input_value,
                    difference: difference_value,
                    target,
                });
            }
        }

        Ok(Self {
            key: input.key,
            width: input.width,
            height: input.height,
            input: input.pixels,
            difference: difference.pixels,
        })
    }

    /// Returns the paired frame identity.
    pub const fn key(&self) -> FrameKey {
        self.key
    }

    /// Returns the frame width in pixels.
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Returns the frame height in pixels.
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Returns the observed model input.
    pub fn input(&self) -> &[f32] {
        &self.input
    }

    /// Returns the supervised correction `target - input`.
    pub fn difference(&self) -> &[f32] {
        &self.difference
    }
}

/// Invalid frame data supplied by a source.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum FrameError {
    /// A frame dimension was zero.
    #[error("frame {key} has a zero dimension: {width}x{height}")]
    ZeroDimension {
        /// Frame identity.
        key: FrameKey,
        /// Supplied width.
        width: u32,
        /// Supplied height.
        height: u32,
    },
    /// The pixel count did not equal `width * height`.
    #[error("frame {key} declares {expected} pixels but contains {actual}")]
    PixelCountMismatch {
        /// Frame identity.
        key: FrameKey,
        /// Expected number of samples.
        expected: usize,
        /// Actual number of samples.
        actual: usize,
    },
    /// An input luminance sample was non-finite or outside normalized range.
    #[error("luminance frame {key} sample {index} is {value}, expected finite [0, 1]")]
    LumaOutOfRange {
        /// Frame identity.
        key: FrameKey,
        /// Linear sample index.
        index: usize,
        /// Invalid value.
        value: f32,
    },
    /// A target difference was non-finite or could not connect two normalized frames.
    #[error("difference frame {key} sample {index} is {value}, expected finite [-1, 1]")]
    DifferenceOutOfRange {
        /// Frame identity.
        key: FrameKey,
        /// Linear sample index.
        index: usize,
        /// Invalid value.
        value: f32,
    },
}

/// A frame and difference could not form a valid supervised pair.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum PairValidationError {
    /// The two inputs carried different identities.
    #[error("frame key {frame} does not match difference key {difference}")]
    KeyMismatch {
        /// Input key.
        frame: FrameKey,
        /// Difference key.
        difference: FrameKey,
    },
    /// The two inputs carried different dimensions.
    #[error("frame {key} geometry mismatch: input is {input:?}, difference is {difference:?}")]
    GeometryMismatch {
        /// Shared identity.
        key: FrameKey,
        /// Input dimensions as `[width, height]`.
        input: [u32; 2],
        /// Difference dimensions as `[width, height]`.
        difference: [u32; 2],
    },
    /// Reconstructing `input + difference` left normalized luminance range.
    #[error(
        "frame {key} sample {index} reconstructs target {target} from input {input} and difference {difference}"
    )]
    TargetOutOfRange {
        /// Shared identity.
        key: FrameKey,
        /// Linear sample index.
        index: usize,
        /// Input luminance.
        input: f32,
        /// Target difference.
        difference: f32,
        /// Reconstructed target luminance.
        target: f32,
    },
}

fn validate_geometry(
    key: FrameKey,
    width: u32,
    height: u32,
    actual: usize,
) -> Result<(), FrameError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .filter(|_| width > 0 && height > 0);

    match expected {
        Some(expected) if expected == actual => Ok(()),
        Some(expected) => Err(FrameError::PixelCountMismatch {
            key,
            expected,
            actual,
        }),
        None => Err(FrameError::ZeroDimension { key, width, height }),
    }
}
