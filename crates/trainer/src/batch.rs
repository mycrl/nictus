//! Deterministic patch extraction from source-provided frames.

use burn::tensor::{Device, Tensor, TensorData};
use rand::{Rng, SeedableRng, rngs::StdRng};
use thiserror::Error;

use crate::{
    config::TrainingConfig,
    frame::{FrameKey, SupervisedFrame},
};

/// Device tensors and identities for one optimizer step.
pub struct TrainingBatch {
    /// Observed normalized luminance with shape `[batch, 1, side, side]`.
    pub input: Tensor<4>,
    /// Supervised correction with the same shape as [`Self::input`].
    pub target_difference: Tensor<4>,
    /// Source identities sampled into this batch.
    pub keys: Vec<FrameKey>,
}

/// A source frame cannot supply the configured patch.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum BatchError {
    /// No frames were supplied.
    #[error("cannot build a training batch from zero frames")]
    Empty,
    /// More frames were supplied than the configured batch size.
    #[error("received {received} frames for a batch with capacity {capacity}")]
    TooManyFrames {
        /// Configured capacity.
        capacity: usize,
        /// Supplied frame count.
        received: usize,
    },
    /// A source frame was smaller than the requested patch and halo.
    #[error("frame {key} is {width}x{height}, smaller than required {side}x{side} input patch")]
    FrameTooSmall {
        /// Frame identity.
        key: FrameKey,
        /// Frame width.
        width: u32,
        /// Frame height.
        height: u32,
        /// Required width and height including halo.
        side: usize,
    },
}

/// Randomly crops full source frames into fixed-size training tensors.
pub struct PatchBatcher {
    side: usize,
    capacity: usize,
    rng: StdRng,
}

impl PatchBatcher {
    /// Creates a deterministic sampler from the training configuration.
    pub fn new(config: &TrainingConfig) -> Self {
        let side = config
            .input_patch_size()
            .expect("validated patch size cannot overflow");

        Self {
            side,
            capacity: config.batch_size,
            rng: StdRng::seed_from_u64(config.sampling_seed),
        }
    }

    /// Crops each frame independently and uploads one contiguous NCHW batch.
    pub fn batch(
        &mut self,
        frames: &[SupervisedFrame],
        device: &Device,
    ) -> Result<TrainingBatch, BatchError> {
        if frames.is_empty() {
            return Err(BatchError::Empty);
        }

        if frames.len() > self.capacity {
            return Err(BatchError::TooManyFrames {
                capacity: self.capacity,
                received: frames.len(),
            });
        }

        let side = self.side;
        let samples = side * side;
        let mut input = Vec::with_capacity(frames.len() * samples);
        let mut target_difference = Vec::with_capacity(frames.len() * samples);
        let mut keys = Vec::with_capacity(frames.len());

        for frame in frames {
            let width = frame.width() as usize;
            let height = frame.height() as usize;

            if width < side || height < side {
                return Err(BatchError::FrameTooSmall {
                    key: frame.key(),
                    width: frame.width(),
                    height: frame.height(),
                    side,
                });
            }

            let top = self.rng.gen_range(0..=height - side);
            let left = self.rng.gen_range(0..=width - side);

            for row in top..top + side {
                let start = row * width + left;
                let end = start + side;
                input.extend_from_slice(&frame.input()[start..end]);
                target_difference.extend_from_slice(&frame.difference()[start..end]);
            }

            keys.push(frame.key());
        }

        let dimensions = vec![frames.len(), 1, side, side];
        let input = Tensor::<4>::from_data(TensorData::new(input, dimensions.clone()), device);
        let target_difference =
            Tensor::<4>::from_data(TensorData::new(target_difference, dimensions), device);

        Ok(TrainingBatch {
            input,
            target_difference,
            keys,
        })
    }
}
