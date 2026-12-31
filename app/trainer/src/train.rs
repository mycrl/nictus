//! Command-line training entry for the Nictus luminance residual model.

use std::{sync::Arc, thread};

use anyhow::{Context, Result, anyhow, bail};
use burn::tensor::Device;
use clap::Parser;
use nictus_trainer::{
    LumaTrainer,
    config::TrainingConfig,
    frame::{DifferenceFrame, FrameKey, LumaFrame},
    ingress::TrainingIngress,
    model::ModelConfig,
    onnx::export_checkpoint_to_onnx,
};

use nictus_trainer_app::{VideoInputArgs, VideoRoundTrip, VideoRoundTripOptions};

const SOURCE_ID: u64 = 1;

#[derive(Debug, Parser)]
#[command(
    name = "nictus-trainer",
    about = "Train Nictus from a video using an AV1 NVENC/D3D11VA round trip"
)]
struct Args {
    #[command(flatten)]
    video: VideoInputArgs,

    /// Bounded complete-pair queue between video processing and training.
    #[arg(long, default_value_t = 64)]
    capacity: usize,

    /// Training batch size.
    #[arg(long, default_value_t = 16)]
    batch_size: usize,

    /// Supervised patch side length.
    #[arg(long, default_value_t = 256)]
    patch_size: usize,

    /// Context pixels retained around each supervised patch.
    #[arg(long, default_value_t = 8)]
    halo: usize,

    /// AdamW learning rate.
    #[arg(long, default_value_t = 1.0e-3)]
    learning_rate: f64,

    /// Directory where trainer checkpoint files are written.
    #[arg(long, default_value = "checkpoints/nictus-luma")]
    checkpoint: std::path::PathBuf,

    /// Output ONNX Runtime WebGPU model path.
    #[arg(long, default_value = "models/nictus-luma.onnx")]
    onnx: std::path::PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let training_config = TrainingConfig {
        batch_size: args.batch_size,
        patch_size: args.patch_size,
        halo: args.halo,
        learning_rate: args.learning_rate,
        ..TrainingConfig::default()
    };

    training_config.validate()?;

    let (ingress, receiver) = TrainingIngress::new(args.capacity.max(1));
    let producer = {
        let input = args.video.input.clone();
        let bitrate = args.video.bitrate;
        let fps = args.video.fps;

        thread::Builder::new()
            .name("nictus-video-source".to_owned())
            .spawn(move || -> Result<u64> {
                let mut round_trip = VideoRoundTrip::open(
                    &input,
                    VideoRoundTripOptions {
                        bitrate,
                        fps,
                        include_original: true,
                    },
                )?;

                let summary = round_trip.run(|frame| {
                    let key = FrameKey::new(SOURCE_ID, frame.frame_id);
                    let input =
                        LumaFrame::new(key, frame.width, frame.height, frame.compressed.clone())?;
                    let original = frame
                        .original
                        .ok_or_else(|| anyhow!("training round trip omitted source luminance"))?;
                    let difference: Arc<[f32]> = original
                        .iter()
                        .zip(frame.compressed.iter())
                        .map(|(original, compressed)| original - compressed)
                        .collect::<Vec<_>>()
                        .into();
                    let difference =
                        DifferenceFrame::new(key, frame.width, frame.height, difference)?;

                    ingress.push_pair(input, difference)?;

                    Ok(true)
                })?;

                Ok(summary.frames)
            })
            .context("failed to start video producer")?
    };

    let device = Device::wgpu(Default::default());
    let mut trainer = LumaTrainer::new(device, ModelConfig::default(), training_config)?;
    let mut last_step = 0;
    let training_result: Result<()> = loop {
        let Some(frames) = receiver.recv_batch(args.batch_size) else {
            break Ok(());
        };

        match trainer.train_batch(frames) {
            Ok(report) => {
                last_step = report.step;

                if report.step == 1 || report.step.is_multiple_of(25) {
                    eprintln!(
                        "step={} total={:.6} reconstruction={:.6} gradient={:.6} residual={:.6}",
                        report.step,
                        report.total,
                        report.reconstruction,
                        report.gradient,
                        report.residual
                    );
                }
            }
            Err(error) => break Err(error.into()),
        }
    };

    drop(receiver);

    let producer_result = producer
        .join()
        .map_err(|_| anyhow!("video producer thread panicked"))?;

    training_result?;

    let frame_count = producer_result?;
    if frame_count == 0 {
        bail!("input video produced no frames");
    }

    trainer.save_checkpoint(&args.checkpoint)?;
    
    drop(trainer);
    
    export_checkpoint_to_onnx(&args.checkpoint, &args.onnx)?;

    println!(
        "trained {last_step} steps from {frame_count} frames; checkpoint={}; onnx={}",
        args.checkpoint.display(),
        args.onnx.display()
    );

    Ok(())
}
