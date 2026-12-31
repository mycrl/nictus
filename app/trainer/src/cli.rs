//! Command-line arguments shared by both trainer executables.

use std::path::PathBuf;

use anyhow::Result;
use clap::Args;

/// Source video and temporary AV1 round-trip settings.
#[derive(Debug, Clone, Args)]
pub struct VideoInputArgs {
    /// Source video file.
    #[arg(long, short)]
    pub input: PathBuf,

    /// Temporary AV1 bitrate, for example 2500000, 2500K, or 2.5M.
    #[arg(long, value_parser = parse_bitrate)]
    pub bitrate: u32,

    /// Overrides the frame rate detected from the source stream.
    ///
    /// Use this when the container has no reliable frame-rate metadata.
    #[arg(long, value_parser = parse_fps)]
    pub fps: Option<u8>,
}

fn parse_bitrate(value: &str) -> Result<u32, String> {
    let normalized = value.trim().to_ascii_lowercase();
    let normalized = normalized.strip_suffix("bps").unwrap_or(&normalized);
    let (number, multiplier) = match normalized.as_bytes().last().copied() {
        Some(b'k') => (&normalized[..normalized.len() - 1], 1_000_f64),
        Some(b'm') => (&normalized[..normalized.len() - 1], 1_000_000_f64),
        Some(b'g') => (&normalized[..normalized.len() - 1], 1_000_000_000_f64),
        _ => (normalized, 1_f64),
    };
    let bits = number
        .trim()
        .parse::<f64>()
        .map_err(|error| format!("invalid bitrate {value:?}: {error}"))?;

    if !bits.is_finite() || bits <= 0.0 {
        return Err(format!("bitrate must be positive, received {value:?}"));
    }

    let bitrate = (bits * multiplier).round();
    if bitrate > i64::from(i32::MAX) as f64 {
        return Err(format!("bitrate {value:?} exceeds FFmpeg's i32 limit"));
    }

    Ok(bitrate as u32)
}

fn parse_fps(value: &str) -> Result<u8, String> {
    let fps = value
        .trim()
        .parse::<u8>()
        .map_err(|error| format!("invalid frame rate {value:?}: {error}"))?;

    if !(1..=240).contains(&fps) {
        return Err(format!(
            "frame rate must be between 1 and 240, received {value:?}"
        ));
    }

    Ok(fps)
}
