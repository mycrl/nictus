//! Luminance enhancement from a trained checkpoint.

use burn::tensor::{Device, Tensor, TensorData};
use thiserror::Error;

use crate::{
    checkpoint::{self, CheckpointError},
    model::LumaResidualNetwork,
};

/// A trained residual network and the Burn device that owns its parameters.
pub struct LumaEnhancer {
    device: Device,
    model: LumaResidualNetwork,
}

impl LumaEnhancer {
    /// Loads a trained network from a checkpoint directory onto `device`.
    pub fn from_checkpoint(
        device: Device,
        directory: impl AsRef<std::path::Path>,
    ) -> Result<Self, CheckpointError> {
        Ok(Self {
            model: checkpoint::load_model(device.clone(), directory)?,
            device,
        })
    }

    /// Enhances one row-major normalized luminance frame.
    ///
    /// The returned luminance is the network's bounded residual added to the
    /// input and clamped to `[0, 1]`, matching the exported ONNX contract.
    pub fn enhance(
        &self,
        width: u32,
        height: u32,
        luminance: &[f32],
    ) -> Result<Vec<f32>, InferenceError> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .filter(|_| width > 0 && height > 0)
            .ok_or(InferenceError::InvalidDimensions { width, height })?;

        if luminance.len() != expected {
            return Err(InferenceError::SampleCount {
                expected,
                actual: luminance.len(),
            });
        }

        let input = Tensor::<4>::from_data(
            TensorData::new(luminance.to_vec(), [1, 1, height as usize, width as usize]),
            &self.device,
        );
        let residual = self.model.forward(input.clone());
        let enhanced = (input + residual).clamp(0.0, 1.0);

        enhanced
            .into_data()
            .try_into_vec::<f32>()
            .map_err(|error| InferenceError::OutputRead(error.to_string()))
    }
}

/// Full-frame inference input or output was invalid.
#[derive(Debug, Error)]
pub enum InferenceError {
    /// One image dimension is zero or its pixel count overflows.
    #[error("invalid inference dimensions {width}x{height}")]
    InvalidDimensions {
        /// Requested frame width.
        width: u32,
        /// Requested frame height.
        height: u32,
    },
    /// The normalized luminance slice did not match the requested geometry.
    #[error("expected {expected} luminance samples, received {actual}")]
    SampleCount {
        /// Required sample count.
        expected: usize,
        /// Supplied sample count.
        actual: usize,
    },
    /// Burn could not copy the enhanced tensor back to host memory.
    #[error("could not read enhanced luminance: {0}")]
    OutputRead(String),
}
