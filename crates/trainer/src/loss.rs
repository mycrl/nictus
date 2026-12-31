//! Reconstruction, spatial-gradient, and residual-magnitude losses.

use burn::tensor::Tensor;
use thiserror::Error;

const CHARBONNIER_EPSILON: f32 = 1.0e-6;

/// Scalar weights of the luminance training objective.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LossWeights {
    /// Charbonnier reconstruction weight.
    pub reconstruction: f32,
    /// Horizontal and vertical gradient error weight.
    pub gradient: f32,
    /// L1 residual-magnitude regularizer.
    pub residual: f32,
}

impl Default for LossWeights {
    fn default() -> Self {
        Self {
            reconstruction: 1.0,
            gradient: 0.1,
            residual: 0.01,
        }
    }
}

impl LossWeights {
    /// Rejects negative or non-finite weights.
    pub fn validate(&self) -> Result<(), LossError> {
        for (name, value) in [
            ("reconstruction", self.reconstruction),
            ("gradient", self.gradient),
            ("residual", self.residual),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(LossError::InvalidWeight { name, value });
            }
        }

        Ok(())
    }
}

/// Differentiable terms produced for one forward pass.
#[derive(Debug)]
pub struct LumaLossTerms {
    /// Weighted objective consumed by `backward`.
    pub total: Tensor<1>,
    /// Charbonnier reconstruction loss in the valid center region.
    pub reconstruction: Tensor<1>,
    /// Gradient-mismatch loss in the valid center region.
    pub gradient: Tensor<1>,
    /// Mean absolute predicted residual in the valid center region.
    pub residual: Tensor<1>,
}

/// A loss input violated the single-channel tensor contract.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum LossError {
    /// A configured loss weight was negative or non-finite.
    #[error("{name} loss weight must be finite and non-negative, received {value}")]
    InvalidWeight {
        /// Weight name.
        name: &'static str,
        /// Invalid value.
        value: f32,
    },
    /// The batch did not start with rank-four single-channel tensors.
    #[error("luminance tensors must have shape [batch, 1, height, width]")]
    InvalidShape,
    /// The residual or target-difference tensor did not match the luminance shape.
    #[error("residual and target difference must match luminance shape {expected:?}")]
    ShapeMismatch {
        /// Expected input shape.
        expected: [usize; 4],
    },
    /// The requested halo left no supervised center pixels.
    #[error("halo {halo} leaves no pixels in a {height}x{width} feature map")]
    HaloTooLarge {
        /// Requested halo radius.
        halo: usize,
        /// Feature map width.
        width: usize,
        /// Feature map height.
        height: usize,
    },
}

/// Supervises predicted luminance residuals against source-provided differences.
#[derive(Debug, Clone, Copy)]
pub struct LumaEnhancementLoss {
    weights: LossWeights,
    halo: usize,
}

impl LumaEnhancementLoss {
    /// Creates a loss that ignores `halo` pixels on every side.
    pub fn new(weights: LossWeights, halo: usize) -> Result<Self, LossError> {
        weights.validate()?;

        Ok(Self { weights, halo })
    }

    /// Computes all loss terms.
    ///
    /// `luminance` and `target_difference` are the observed input and its
    /// supervised correction. The target image is reconstructed as
    /// `clamp(luminance + target_difference, 0, 1)`.
    pub fn forward(
        &self,
        luminance: Tensor<4>,
        target_difference: Tensor<4>,
        predicted_residual: Tensor<4>,
    ) -> Result<LumaLossTerms, LossError> {
        let shape = luminance.dims();
        let [_, channels, height, width] = shape;

        if channels != 1 {
            return Err(LossError::InvalidShape);
        }

        if target_difference.dims() != shape || predicted_residual.dims() != shape {
            return Err(LossError::ShapeMismatch { expected: shape });
        }

        if self.halo * 2 >= height || self.halo * 2 >= width {
            return Err(LossError::HaloTooLarge {
                halo: self.halo,
                width,
                height,
            });
        }

        let target = (luminance.clone() + target_difference).clamp(0.0, 1.0);
        let prediction = (luminance + predicted_residual.clone()).clamp(0.0, 1.0);
        let target = self.center(target);
        let prediction = self.center(prediction);
        let predicted_residual = self.center(predicted_residual);
        let reconstruction = charbonnier(prediction.clone() - target.clone());
        let gradient = gradient_error(prediction, target);
        let residual = predicted_residual.abs().mean();
        let total = reconstruction
            .clone()
            .mul_scalar(self.weights.reconstruction)
            + gradient.clone().mul_scalar(self.weights.gradient)
            + residual.clone().mul_scalar(self.weights.residual);

        Ok(LumaLossTerms {
            total,
            reconstruction,
            gradient,
            residual,
        })
    }

    fn center(&self, tensor: Tensor<4>) -> Tensor<4> {
        if self.halo == 0 {
            return tensor;
        }

        let [batch, channels, height, width] = tensor.dims();

        tensor.slice([
            0..batch,
            0..channels,
            self.halo..height - self.halo,
            self.halo..width - self.halo,
        ])
    }
}

fn charbonnier(difference: Tensor<4>) -> Tensor<1> {
    (difference.square() + CHARBONNIER_EPSILON).sqrt().mean()
}

fn gradient_error(prediction: Tensor<4>, target: Tensor<4>) -> Tensor<1> {
    let [batch, channels, height, width] = prediction.dims();

    let prediction_x = prediction
        .clone()
        .slice([0..batch, 0..channels, 0..height, 1..width]);

    let target_x = target
        .clone()
        .slice([0..batch, 0..channels, 0..height, 1..width]);

    let prediction_y = prediction
        .clone()
        .slice([0..batch, 0..channels, 1..height, 0..width]);

    let target_y = target.slice([0..batch, 0..channels, 1..height, 0..width]);
    let error_x = (prediction_x - target_x).square().mean();
    let error_y = (prediction_y - target_y).square().mean();

    (error_x + error_y + CHARBONNIER_EPSILON).sqrt()
}
