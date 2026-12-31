//! Optimization and batch-sampling configuration.

use thiserror::Error;

use crate::loss::LossWeights;

/// Training configuration is not usable.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum TrainingConfigError {
    /// A batch must contain at least one item.
    #[error("training batch size must be positive")]
    ZeroBatchSize,
    /// A patch must contain at least one supervised pixel.
    #[error("training patch size must be positive")]
    ZeroPatchSize,
    /// Patch and halo sizes overflow `usize`.
    #[error("training patch and halo sizes overflow")]
    PatchSizeOverflow,
    /// Learning rate must be finite and positive.
    #[error("learning rate must be finite and positive, received {0}")]
    InvalidLearningRate(f64),
    /// Weight decay must be finite and non-negative.
    #[error("weight decay must be finite and non-negative, received {0}")]
    InvalidWeightDecay(f32),
    /// Gradient clipping must be finite and positive when present.
    #[error("gradient clip must be finite and positive, received {0}")]
    InvalidGradientClip(f32),
    /// A loss weight was invalid.
    #[error(transparent)]
    Loss(#[from] crate::loss::LossError),
}

/// Trainer, optimizer, and fixed patch-sampling settings.
#[derive(Debug, Clone, PartialEq)]
pub struct TrainingConfig {
    /// Maximum number of frame pairs consumed by one optimizer step.
    pub batch_size: usize,
    /// Width and height of the supervised output patch.
    pub patch_size: usize,
    /// Context pixels retained around every supervised patch edge.
    pub halo: usize,
    /// AdamW learning rate.
    pub learning_rate: f64,
    /// Decoupled AdamW weight decay.
    pub weight_decay: f32,
    /// Optional global gradient-norm clipping threshold.
    pub gradient_clip: Option<f32>,
    /// Reconstruction, gradient, and residual weights.
    pub loss_weights: LossWeights,
    /// Seed for deterministic patch positions.
    pub sampling_seed: u64,
}

impl Default for TrainingConfig {
    fn default() -> Self {
        Self {
            batch_size: 16,
            patch_size: 256,
            halo: 8,
            learning_rate: 1.0e-3,
            weight_decay: 1.0e-4,
            gradient_clip: Some(1.0),
            loss_weights: LossWeights::default(),
            sampling_seed: 0,
        }
    }
}

impl TrainingConfig {
    /// Returns the full extent cropped from each source frame.
    pub fn input_patch_size(&self) -> Option<usize> {
        self.patch_size.checked_add(self.halo.checked_mul(2)?)
    }

    /// Rejects invalid optimizer or geometry settings.
    pub fn validate(&self) -> Result<(), TrainingConfigError> {
        if self.batch_size == 0 {
            return Err(TrainingConfigError::ZeroBatchSize);
        }

        if self.patch_size == 0 {
            return Err(TrainingConfigError::ZeroPatchSize);
        }

        if self.input_patch_size().is_none() {
            return Err(TrainingConfigError::PatchSizeOverflow);
        }

        if !self.learning_rate.is_finite() || self.learning_rate <= 0.0 {
            return Err(TrainingConfigError::InvalidLearningRate(self.learning_rate));
        }

        if !self.weight_decay.is_finite() || self.weight_decay < 0.0 {
            return Err(TrainingConfigError::InvalidWeightDecay(self.weight_decay));
        }

        if let Some(clip) = self.gradient_clip
            && (!clip.is_finite() || clip <= 0.0)
        {
            return Err(TrainingConfigError::InvalidGradientClip(clip));
        }

        self.loss_weights.validate()?;

        Ok(())
    }
}
