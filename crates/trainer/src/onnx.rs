//! Export locally stored trainer checkpoints as browser-friendly ONNX models.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

use burn::{
    module::Module,
    tensor::{Device, Tensor},
};

use burn_onnx::export::{AxisSpec, InputSpec, OnnxExporter, Opset};
use onnx_ir::{Message, ModelProto};
use thiserror::Error;

use crate::{
    checkpoint::{self, StoredCheckpoint},
    model::{LumaResidualNetwork, ModelConfigError},
};

const INPUT_NAME: &str = "luma";
const OUTPUT_NAME: &str = "residual";

/// Converts one trainer checkpoint directory into an ONNX Runtime WebGPU model.
///
/// The checkpoint directory contains the files written by
/// [`LumaTrainer::save_checkpoint`](crate::LumaTrainer::save_checkpoint). The
/// exported graph has one input named `luma` and one output named `residual`,
/// both with shape `[batch, 1, height, width]`. Batch, height, and width are
/// dynamic axes; the channel dimension is fixed to one.
pub fn export_checkpoint_to_onnx(
    checkpoint_directory: impl AsRef<Path>,
    output_path: impl AsRef<Path>,
) -> Result<(), OnnxExportError> {
    let checkpoint = checkpoint::load(checkpoint_directory.as_ref())
        .map_err(|error| OnnxExportError::Checkpoint(error.to_string()))?;

    export_checkpoint(checkpoint, output_path.as_ref(), export_device())
}

/// ONNX export input, checkpoint, or output failed.
#[derive(Debug, Error)]
pub enum OnnxExportError {
    /// The trainer checkpoint directory could not be read.
    #[error("could not read trainer checkpoint: {0}")]
    Checkpoint(String),
    /// The model configuration from the checkpoint was invalid.
    #[error(transparent)]
    Model(#[from] ModelConfigError),
    /// Burn could not apply the saved model parameters.
    #[error("could not load checkpoint model weights: {0}")]
    ModelRecord(String),
    /// Burn could not capture or lower the inference graph.
    #[error(transparent)]
    Export(#[from] burn_onnx::export::ExportError),
    /// The exported ONNX protobuf could not be finalized.
    #[error("could not finalize ONNX model: {0}")]
    Finalize(String),
    /// The output file could not be written.
    #[error(transparent)]
    Io(#[from] io::Error),
}

fn export_checkpoint(
    checkpoint: StoredCheckpoint,
    output_path: &Path,
    device: Device,
) -> Result<(), OnnxExportError> {
    let model = LumaResidualNetwork::new(&device, checkpoint.model_config)?
        .try_load_record(checkpoint.model)
        .map_err(|error| OnnxExportError::ModelRecord(error.to_string()))?;

    let sample = Tensor::<4>::zeros([1, 1, 16, 16], &device);
    let validation = Tensor::<4>::zeros([2, 1, 24, 32], &device);
    let specs = [InputSpec::new([
        AxisSpec::dynamic("batch"),
        AxisSpec::Static,
        AxisSpec::dynamic("height"),
        AxisSpec::dynamic("width"),
    ])];

    let onnx = OnnxExporter::new().opset(Opset::V18).export_dynamic(
        &model,
        sample,
        validation,
        &specs,
        LumaResidualNetwork::forward_for_onnx_export,
    )?;

    write_atomic(output_path, &finalize_onnx(onnx.into_bytes())?)?;

    Ok(())
}

fn finalize_onnx(bytes: Vec<u8>) -> Result<Vec<u8>, OnnxExportError> {
    let mut model = ModelProto::parse_from_bytes(&bytes)
        .map_err(|error| OnnxExportError::Finalize(error.to_string()))?;

    let graph = model
        .graph
        .as_mut()
        .ok_or_else(|| OnnxExportError::Finalize("model has no graph".to_owned()))?;

    if graph.input.len() != 1 || graph.output.len() != 1 {
        return Err(OnnxExportError::Finalize(format!(
            "expected one input and one output, found {} and {}",
            graph.input.len(),
            graph.output.len()
        )));
    }

    let old_input = graph.input[0].name.clone();
    let old_output = graph.output[0].name.clone();

    if old_input == old_output {
        return Err(OnnxExportError::Finalize(
            "input and output share one tensor name".to_owned(),
        ));
    }

    for node in &mut graph.node {
        for name in &mut node.input {
            rename_boundary(name, &old_input, &old_output);
        }

        for name in &mut node.output {
            rename_boundary(name, &old_input, &old_output);
        }
    }

    graph.name = "nictus_luma_residual".to_owned();
    graph.input[0].name = INPUT_NAME.to_owned();
    graph.output[0].name = OUTPUT_NAME.to_owned();
    let shape = graph.output[0]
        .type_
        .as_mut()
        .ok_or_else(|| OnnxExportError::Finalize("output has no type".to_owned()))?
        .mut_tensor_type()
        .shape
        .mut_or_insert_default();

    if shape.dim.len() != 4 {
        return Err(OnnxExportError::Finalize(format!(
            "expected a rank-four output, found rank {}",
            shape.dim.len()
        )));
    }

    shape.dim[0].set_dim_param("batch".to_owned());
    shape.dim[2].set_dim_param("height".to_owned());
    shape.dim[3].set_dim_param("width".to_owned());
    model.producer_name = "nictus-trainer".to_owned();

    model
        .write_to_bytes()
        .map_err(|error| OnnxExportError::Finalize(error.to_string()))
}

fn rename_boundary(name: &mut String, old_input: &str, old_output: &str) {
    if name == old_input {
        *name = INPUT_NAME.to_owned();
    } else if name == old_output {
        *name = OUTPUT_NAME.to_owned();
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), io::Error> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }

    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::other("ONNX output path has no file name"))?;
    let temp = path.with_file_name(format!("{}.tmp", file_name.to_string_lossy()));
    let mut file = File::create(&temp)?;

    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, path)
}

fn export_device() -> Device {
    #[cfg(feature = "wgpu")]
    {
        Device::wgpu(Default::default())
    }

    #[cfg(all(not(feature = "wgpu"), feature = "flex"))]
    {
        Device::flex()
    }

    #[cfg(not(any(feature = "wgpu", feature = "flex")))]
    {
        compile_error!("enable the `wgpu` or `flex` feature to export ONNX models");
    }
}
