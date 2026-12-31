//! Local checkpoint files written by [`LumaTrainer`](crate::LumaTrainer).

use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

use burn::{module::Module, optim::OptimizerRecord, store::ModuleRecord, tensor::Device};
use thiserror::Error;

use crate::model::{LumaResidualNetwork, ModelConfig, ModelConfigError};

const CONFIG_VERSION: u32 = 1;
const MODEL_FILE: &str = "model.bpk";
const OPTIMIZER_FILE: &str = "optimizer.bpk";
const CONFIG_FILE: &str = "model-config.txt";
const STEP_FILE: &str = "step.txt";

pub(crate) struct StoredCheckpoint {
    pub(crate) model_config: ModelConfig,
    pub(crate) model: ModuleRecord,
    pub(crate) optimizer: OptimizerRecord,
    pub(crate) step: u64,
}

/// A checkpoint or model configuration could not be read or restored.
#[derive(Debug, Error)]
pub enum CheckpointError {
    /// A checkpoint file could not be opened or written.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Burn could not decode a stored model or optimizer record.
    #[error(transparent)]
    Record(#[from] burn::store::RecordError),
    /// A checkpoint metadata field was missing, malformed, or unsupported.
    #[error("invalid checkpoint metadata: {0}")]
    InvalidMetadata(String),
    /// The stored model architecture was not valid.
    #[error(transparent)]
    Model(#[from] ModelConfigError),
}

pub(crate) fn save(directory: &Path, checkpoint: StoredCheckpoint) -> Result<(), CheckpointError> {
    fs::create_dir_all(directory)?;

    let model = checkpoint.model.into_bytes()?;
    let optimizer = checkpoint.optimizer.into_bytes()?;
    let config = encode_config(&checkpoint.model_config);

    write_atomic(&directory.join(MODEL_FILE), &model)?;
    write_atomic(&directory.join(OPTIMIZER_FILE), &optimizer)?;
    write_atomic(&directory.join(CONFIG_FILE), config.as_bytes())?;
    write_atomic(
        &directory.join(STEP_FILE),
        checkpoint.step.to_string().as_bytes(),
    )?;

    Ok(())
}

pub(crate) fn load(directory: &Path) -> Result<StoredCheckpoint, CheckpointError> {
    let config = fs::read_to_string(directory.join(CONFIG_FILE))?;
    let model_config = decode_config(&config)?;
    let step = fs::read_to_string(directory.join(STEP_FILE))?
        .trim()
        .parse()
        .map_err(|error: std::num::ParseIntError| {
            CheckpointError::InvalidMetadata(error.to_string())
        })?;
    let model = ModuleRecord::load(directory.join(MODEL_FILE))?;
    let optimizer = OptimizerRecord::load(directory.join(OPTIMIZER_FILE))?;

    Ok(StoredCheckpoint {
        model_config,
        model,
        optimizer,
        step,
    })
}

/// Restores only the model weights and architecture from a trainer checkpoint.
///
/// This is the inference-side entry point for checkpoints written by
/// [`LumaTrainer::save_checkpoint`](crate::LumaTrainer::save_checkpoint). The
/// returned network is placed directly on the supplied Burn device.
pub fn load_model(
    device: Device,
    directory: impl AsRef<Path>,
) -> Result<LumaResidualNetwork, CheckpointError> {
    let checkpoint = load(directory.as_ref())?;
    let model = LumaResidualNetwork::new(&device, checkpoint.model_config)?;

    model
        .try_load_record(checkpoint.model)
        .map_err(CheckpointError::from)
}

fn encode_config(config: &ModelConfig) -> String {
    format!(
        "version={CONFIG_VERSION}\nchannels={}\nblocks={}\nresidual_limit={}\n",
        config.channels, config.blocks, config.residual_limit
    )
}

fn decode_config(text: &str) -> Result<ModelConfig, CheckpointError> {
    let mut version = None;
    let mut channels = None;
    let mut blocks = None;
    let mut residual_limit = None;

    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            return Err(CheckpointError::InvalidMetadata(format!(
                "expected key=value, received {line:?}"
            )));
        };

        match key.trim() {
            "version" => version = Some(parse_field(value, "version")?),
            "channels" => channels = Some(parse_field(value, "channels")?),
            "blocks" => blocks = Some(parse_field(value, "blocks")?),
            "residual_limit" => residual_limit = Some(parse_field(value, "residual_limit")?),
            other => {
                return Err(CheckpointError::InvalidMetadata(format!(
                    "unknown model configuration field {other:?}"
                )));
            }
        }
    }

    let version: u32 = version.ok_or_else(|| {
        CheckpointError::InvalidMetadata("missing model configuration version".to_owned())
    })?;

    if version != CONFIG_VERSION {
        return Err(CheckpointError::InvalidMetadata(format!(
            "unsupported model configuration version {version}"
        )));
    }

    let config = ModelConfig {
        channels: channels.ok_or_else(|| missing("channels"))?,
        blocks: blocks.ok_or_else(|| missing("blocks"))?,
        residual_limit: residual_limit.ok_or_else(|| missing("residual_limit"))?,
    };

    config
        .validate()
        .map_err(|error| CheckpointError::InvalidMetadata(error.to_string()))?;

    Ok(config)
}

fn parse_field<T>(value: &str, name: &'static str) -> Result<T, CheckpointError>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    value.trim().parse().map_err(|error| {
        CheckpointError::InvalidMetadata(format!("invalid {name} value {value:?}: {error}"))
    })
}

fn missing(name: &'static str) -> CheckpointError {
    CheckpointError::InvalidMetadata(format!("missing model configuration field {name:?}"))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), io::Error> {
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::other("checkpoint file has no name"))?;
    let temp = path.with_file_name(format!("{}.tmp", file_name.to_string_lossy()));
    let mut file = File::create(&temp)?;

    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, path)
}
