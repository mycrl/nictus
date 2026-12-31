//! Source-agnostic training for the Nictus luminance residual model.
//!
//! The library API owns no capture, file decoding, or video codecs. A producer
//! constructs normalized [`LumaFrame`] and [`DifferenceFrame`] values and
//! pushes them into a bounded [`TrainingIngress`]. The trainer pairs them by
//! [`FrameKey`], crops fixed patches including halo, and performs one Burn
//! forward/backward/AdamW step per batch. Video file adapters, command-line
//! training, and visual validation live in the `app/trainer` application.
//!
//! ```no_run
//! use burn::tensor::Device;
//! use nictus_trainer::{
//!     config::TrainingConfig, ingress::TrainingIngress, model::ModelConfig, LumaTrainer,
//! };
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let (ingress, receiver) = TrainingIngress::new(64);
//! let device = Device::wgpu(Default::default());
//! let mut trainer = LumaTrainer::new(
//!     device,
//!     ModelConfig::default(),
//!     TrainingConfig::default(),
//! )?;
//!
//! // A source task owns a clone of `ingress` and actively pushes both parts:
//! // ingress.push_frame(luma_frame)?;
//! // ingress.push_difference(difference_frame)?;
//! ingress.close();
//!
//! let summary = trainer.run_until_closed(&receiver)?;
//! println!("trained {} steps", summary.steps);
//! # Ok(())
//! # }
//! ```

pub mod batch;
pub mod checkpoint;
pub mod config;
pub mod frame;
pub mod inference;
pub mod ingress;
pub mod loss;
pub mod model;
pub mod onnx;
pub mod trainer;

use std::path::Path;

use burn::{
    grad_clipping::GradientClipping,
    module::Module,
    optim::{AdamWConfig, GradientsParams, ModuleOptimizer},
    tensor::Device,
};

use thiserror::Error;

use crate::{
    batch::{BatchError, PatchBatcher, TrainingBatch},
    checkpoint::StoredCheckpoint,
    config::{TrainingConfig, TrainingConfigError},
    frame::SupervisedFrame,
    ingress::FrameReceiver,
    loss::{LumaEnhancementLoss, LumaLossTerms},
    model::{LumaResidualNetwork, ModelConfig, ModelConfigError},
};

/// Scalar values reported after one optimizer step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrainReport {
    /// One-based optimizer step after this update.
    pub step: u64,
    /// Number of source pairs used by this update.
    pub samples: usize,
    /// Weighted objective before the update.
    pub total: f32,
    /// Charbonnier reconstruction term.
    pub reconstruction: f32,
    /// Gradient-mismatch term.
    pub gradient: f32,
    /// Residual-magnitude term.
    pub residual: f32,
}

/// Aggregate result of one continuous source-driven run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunSummary {
    /// Optimizer steps completed by this call.
    pub steps: u64,
    /// Source pairs consumed by this call.
    pub samples: u64,
    /// Report from the final step, if any work was done.
    pub last: Option<TrainReport>,
}

/// Trainer setup, source delivery, or checkpoint restoration failed.
#[derive(Debug, Error)]
pub enum TrainingError {
    /// Training configuration was invalid.
    #[error(transparent)]
    Config(#[from] TrainingConfigError),
    /// Model configuration was invalid.
    #[error(transparent)]
    Model(#[from] ModelConfigError),
    /// The loss configuration was invalid.
    #[error(transparent)]
    Loss(#[from] crate::loss::LossError),
    /// A source pair could not be cropped into a batch.
    #[error(transparent)]
    Batch(#[from] BatchError),
    /// Checkpoint files could not be written or restored.
    #[error("checkpoint persistence failed: {0}")]
    Persistence(String),
}

/// Owns the Burn model, AdamW state, sampling RNG, and optimizer step counter.
///
/// Construction enables Burn's runtime autodiff context on the supplied
/// device. Pass a concrete device such as `Device::cuda(0)`; the trainer owns
/// the autodiff decoration.
pub struct LumaTrainer {
    config: TrainingConfig,
    device: Device,
    model: Option<LumaResidualNetwork>,
    optimizer: ModuleOptimizer,
    loss: LumaEnhancementLoss,
    batcher: PatchBatcher,
    step: u64,
}

impl LumaTrainer {
    /// Initializes the residual network at identity and its AdamW optimizer.
    pub fn new(
        device: Device,
        model_config: ModelConfig,
        config: TrainingConfig,
    ) -> Result<Self, TrainingError> {
        config.validate()?;
        let device = device.autodiff();
        let model = LumaResidualNetwork::new(&device, model_config)?;
        let mut optimizer = AdamWConfig::new()
            .with_weight_decay(config.weight_decay)
            .init();

        if let Some(clip) = config.gradient_clip {
            optimizer = optimizer.with_grad_clipping(GradientClipping::Norm(clip));
        }

        let loss = LumaEnhancementLoss::new(config.loss_weights, config.halo)?;
        let batcher = PatchBatcher::new(&config);

        Ok(Self {
            config,
            device,
            model: Some(model),
            optimizer,
            loss,
            batcher,
            step: 0,
        })
    }

    /// Returns the concrete autodiff-enabled Burn device.
    pub fn device(&self) -> &Device {
        &self.device
    }

    /// Returns the current model.
    pub fn model(&self) -> &LumaResidualNetwork {
        self.model
            .as_ref()
            .expect("trainer always owns its model between steps")
    }

    /// Returns the number of completed optimizer steps.
    pub const fn step(&self) -> u64 {
        self.step
    }

    /// Crops, uploads, backpropagates, clips, and applies one optimizer step.
    pub fn train_batch(
        &mut self,
        frames: Vec<SupervisedFrame>,
    ) -> Result<TrainReport, TrainingError> {
        let samples = frames.len();
        let batch = self.batcher.batch(&frames, &self.device)?;
        let TrainingBatch {
            input,
            target_difference,
            ..
        } = batch;

        let model = self
            .model
            .as_ref()
            .expect("trainer always owns its model between steps");

        let predicted_residual = model.forward(input.clone());
        let terms: LumaLossTerms =
            self.loss
                .forward(input, target_difference, predicted_residual)?;

        let total = scalar(&terms.total);
        let reconstruction = scalar(&terms.reconstruction);
        let gradient = scalar(&terms.gradient);
        let residual = scalar(&terms.residual);
        let gradients = terms.total.backward();
        let gradients = GradientsParams::from_grads(gradients, model);
        let model = self
            .model
            .take()
            .expect("trainer always owns its model between steps");

        self.model = Some(
            self.optimizer
                .step(self.config.learning_rate, model, gradients),
        );

        self.step += 1;

        Ok(TrainReport {
            step: self.step,
            samples,
            total,
            reconstruction,
            gradient,
            residual,
        })
    }

    /// Consumes up to `target_steps` full batches, stopping early on closure.
    ///
    /// If the source closes with a final partial batch, that batch still gets
    /// one optimizer step. The returned count reflects work actually performed.
    pub fn run_for_steps(
        &mut self,
        receiver: &FrameReceiver,
        target_steps: u64,
    ) -> Result<RunSummary, TrainingError> {
        let start_step = self.step;
        let mut samples = 0;
        let mut last = None;

        while self.step - start_step < target_steps {
            let Some(frames) = receiver.recv_batch(self.config.batch_size) else {
                break;
            };

            let report = self.train_batch(frames)?;
            samples += report.samples as u64;
            last = Some(report);
        }

        Ok(RunSummary {
            steps: self.step - start_step,
            samples,
            last,
        })
    }

    /// Trains until all ingress handles close and every queued pair is consumed.
    pub fn run_until_closed(
        &mut self,
        receiver: &FrameReceiver,
    ) -> Result<RunSummary, TrainingError> {
        let start_step = self.step;
        let mut samples = 0;
        let mut last = None;

        while let Some(frames) = receiver.recv_batch(self.config.batch_size) {
            let report = self.train_batch(frames)?;
            samples += report.samples as u64;
            last = Some(report);
        }

        Ok(RunSummary {
            steps: self.step - start_step,
            samples,
            last,
        })
    }

    /// Writes model weights, optimizer moments, model configuration, and step
    /// into `directory`.
    pub fn save_checkpoint(&self, directory: impl AsRef<Path>) -> Result<(), TrainingError> {
        let model_config = self.model().config().clone();
        let model = self.model().clone().into_record();
        let optimizer = self.optimizer.to_record();

        checkpoint::save(
            directory.as_ref(),
            StoredCheckpoint {
                model_config,
                model,
                optimizer,
                step: self.step,
            },
        )
        .map_err(|error| TrainingError::Persistence(error.to_string()))
    }

    /// Restores checkpoint files previously written by [`Self::save_checkpoint`].
    ///
    /// The supplied training configuration must describe the same optimizer,
    /// loss, sampler, and device backend used for that checkpoint.
    pub fn load_checkpoint(
        device: Device,
        config: TrainingConfig,
        directory: impl AsRef<Path>,
    ) -> Result<Self, TrainingError> {
        let checkpoint = checkpoint::load(directory.as_ref())
            .map_err(|error| TrainingError::Persistence(error.to_string()))?;

        Self::from_checkpoint(device, config, checkpoint)
    }

    fn from_checkpoint(
        device: Device,
        config: TrainingConfig,
        checkpoint: StoredCheckpoint,
    ) -> Result<Self, TrainingError> {
        let mut trainer = Self::new(device, checkpoint.model_config, config)?;
        let model = trainer
            .model
            .take()
            .expect("trainer always owns its model between steps");
        let model = model
            .try_load_record(checkpoint.model)
            .map_err(|error| TrainingError::Persistence(error.to_string()))?;
        trainer.optimizer = trainer
            .optimizer
            .try_load_record(checkpoint.optimizer)
            .map_err(|error| TrainingError::Persistence(error.to_string()))?;
        trainer.model = Some(model);
        trainer.step = checkpoint.step;

        Ok(trainer)
    }
}

fn scalar(tensor: &burn::tensor::Tensor<1>) -> f32 {
    tensor.clone().into_scalar()
}
