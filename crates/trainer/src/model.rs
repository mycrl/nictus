//! Burn implementation of the bounded luminance residual CNN.

use burn::{
    module::Module,
    nn::{
        Initializer, PaddingConfig2d,
        conv::{Conv2d, Conv2dConfig},
    },
    tensor::{
        Device, Tensor,
        activation::{leaky_relu, relu},
    },
};

use thiserror::Error;

/// Shape of the fully convolutional residual model.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelConfig {
    /// Width of every hidden feature map.
    pub channels: usize,
    /// Number of depthwise-separable residual blocks.
    pub blocks: usize,
    /// Symmetric bound of the predicted normalized luminance correction.
    pub residual_limit: f32,
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            channels: 16,
            blocks: 6,
            residual_limit: 0.25,
        }
    }
}

impl ModelConfig {
    /// Rejects configurations that cannot form the intended network.
    pub fn validate(&self) -> Result<(), ModelConfigError> {
        if self.channels == 0 {
            return Err(ModelConfigError::ZeroChannels);
        }

        if self.channels > i32::MAX as usize {
            return Err(ModelConfigError::TooManyChannels(self.channels));
        }

        if self.blocks == 0 {
            return Err(ModelConfigError::ZeroBlocks);
        }

        if !self.residual_limit.is_finite()
            || self.residual_limit <= 0.0
            || self.residual_limit >= 1.0
        {
            return Err(ModelConfigError::InvalidResidualLimit(self.residual_limit));
        }

        Ok(())
    }
}

/// Model configuration is not usable.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum ModelConfigError {
    /// A feature map needs at least one channel.
    #[error("model channels must be positive")]
    ZeroChannels,
    /// The channel count cannot be represented by the backend convolution API.
    #[error("model channels {0} exceed the backend limit")]
    TooManyChannels(usize),
    /// At least one residual block is required.
    #[error("model blocks must be positive")]
    ZeroBlocks,
    /// The output correction needs a bounded range inside normalized luminance.
    #[error("residual limit must be finite and between zero and one, received {0}")]
    InvalidResidualLimit(f32),
}

/// A depthwise 3x3 convolution, pointwise 1x1 convolution, and identity skip.
#[derive(Module, Debug)]
pub struct DepthwiseResidualBlock {
    depthwise: Conv2d,
    pointwise: Conv2d,
}

impl DepthwiseResidualBlock {
    fn new(channels: usize, device: &Device) -> Self {
        Self {
            depthwise: Conv2dConfig::new([channels, channels], [3, 3])
                .with_groups(channels)
                .with_padding(PaddingConfig2d::Same)
                .init(device),
            pointwise: Conv2dConfig::new([channels, channels], [1, 1]).init(device),
        }
    }

    fn forward(&self, input: Tensor<4>) -> Tensor<4> {
        let residual = self
            .pointwise
            .forward(leaky_relu(self.depthwise.forward(input.clone()), 0.1));

        input + residual
    }

    fn forward_for_onnx_export(&self, input: Tensor<4>) -> Tensor<4> {
        let residual = self.pointwise.forward(export_leaky_relu(
            self.depthwise.forward(input.clone()),
            0.1,
        ));

        input + residual
    }
}

/// Fully convolutional network that predicts one bounded luminance correction.
#[derive(Module, Debug)]
pub struct LumaResidualNetwork {
    #[module(skip)]
    config: ModelConfig,
    stem: Conv2d,
    blocks: Vec<DepthwiseResidualBlock>,
    head: Conv2d,
}

impl LumaResidualNetwork {
    /// Initializes a model whose head emits exactly zero correction.
    ///
    /// The zero head makes the initial network an identity transform, matching
    /// the exported deployment contract.
    pub fn new(device: &Device, config: ModelConfig) -> Result<Self, ModelConfigError> {
        config.validate()?;

        let stem = Conv2dConfig::new([1, config.channels], [3, 3])
            .with_padding(PaddingConfig2d::Same)
            .init(device);

        let blocks = (0..config.blocks)
            .map(|_| DepthwiseResidualBlock::new(config.channels, device))
            .collect();

        let head = Conv2dConfig::new([config.channels, 1], [3, 3])
            .with_padding(PaddingConfig2d::Same)
            .with_initializer(Initializer::Zeros)
            .init(device);

        Ok(Self {
            config,
            stem,
            blocks,
            head,
        })
    }

    /// Applies the network to `[batch, 1, height, width]` luminance.
    pub fn forward(&self, luminance: Tensor<4>) -> Tensor<4> {
        let mut features = leaky_relu(self.stem.forward(luminance), 0.1);

        for block in &self.blocks {
            features = block.forward(features);
        }

        self.head
            .forward(features)
            .clamp(-self.config.residual_limit, self.config.residual_limit)
    }

    pub(crate) fn forward_for_onnx_export(&self, luminance: Tensor<4>) -> Tensor<4> {
        let mut features = export_leaky_relu(self.stem.forward(luminance), 0.1);

        for block in &self.blocks {
            features = block.forward_for_onnx_export(features);
        }

        export_clamp(self.head.forward(features), self.config.residual_limit)
    }

    /// Returns the immutable architecture configuration.
    pub fn config(&self) -> &ModelConfig {
        &self.config
    }
}

fn export_leaky_relu(input: Tensor<4>, negative_slope: f32) -> Tensor<4> {
    let positive = relu(input.clone());
    let negative = input - positive.clone();

    positive + negative.mul_scalar(negative_slope)
}

fn export_clamp(input: Tensor<4>, limit: f32) -> Tensor<4> {
    let lower = relu(input.clone().neg() - limit);
    let upper = relu(input.clone() - limit);

    input + lower - upper
}
