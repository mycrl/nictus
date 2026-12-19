use std::time::Duration;

use anyhow::{Context, Result};
use image::{
    ExtendedColorType, RgbImage,
    codecs::jpeg::JpegEncoder,
    imageops::{self, FilterType},
};

use nictus_core::sender::capture::{
    snapshot as capture_snapshot,
    video::{MonitorInfo, list_monitors},
};

use nictus_gateway::agent::AgentClient;
use tokio::{task::spawn_blocking, time::sleep};

use crate::Args;

/// Finds the configured display with a deterministic fallback order.
pub struct MonitorCatalog;

impl MonitorCatalog {
    /// Resolves a configured device or friendly name to one active display.
    pub fn find(wanted: Option<&str>) -> Result<MonitorInfo> {
        let monitors = list_monitors().context("failed to enumerate displays")?;

        if let Some(wanted) = wanted
            && !monitors
                .iter()
                .any(|monitor| monitor.device_name == wanted || monitor.name == wanted)
        {
            tracing::warn!(%wanted, "configured monitor is unavailable; using a fallback");
        }

        wanted
            .and_then(|wanted| {
                monitors
                    .iter()
                    .find(|monitor| monitor.device_name == wanted || monitor.name == wanted)
            })
            .or_else(|| monitors.iter().find(|monitor| monitor.primary))
            .or_else(|| monitors.first())
            .cloned()
            .context("no active display is available")
    }
}

pub struct SnapshotMonitor;

impl SnapshotMonitor {
    pub const PREVIEW_MAX_WIDTH: u32 = 480;
    pub const PREVIEW_MAX_HEIGHT: u32 = 300;
    pub const PREVIEW_JPEG_QUALITY: u8 = 80;

    /// Periodically captures and uploads one console preview.
    pub async fn run(client: AgentClient, args: Args) -> Result<()> {
        let monitor = MonitorCatalog::find(args.capture_monitor.as_deref())?;

        loop {
            match Self::snapshot(monitor.clone()).await {
                Ok(snapshot) => {
                    if let Err(error) = client.upload_snapshot(snapshot).await {
                        tracing::warn!(
                            %error,
                            "snapshot upload failed"
                        );
                    }
                }
                Err(error) => tracing::warn!(
                    %error,
                    "snapshot capture failed"
                ),
            }

            sleep(Duration::from_secs(60)).await;
        }
    }

    pub async fn snapshot(monitor: MonitorInfo) -> Result<Vec<u8>> {
        spawn_blocking(move || {
            let image = capture_snapshot(monitor.id)
                .with_context(|| format!("failed to snapshot {}", monitor.name))?;

            let image = RgbImage::from_raw(
                image.width,
                image.height,
                image
                    .pixels_bgra
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
                    .collect::<Vec<u8>>(),
            )
            .context("failed to create snapshot RGB image")?;

            let (width, height) = {
                let (width, height) = (image.width(), image.height());
                let scale = (f64::from(Self::PREVIEW_MAX_WIDTH) / f64::from(width))
                    .min(f64::from(Self::PREVIEW_MAX_HEIGHT) / f64::from(height))
                    .min(1.0);

                (
                    ((f64::from(width) * scale).round() as u32).max(1),
                    ((f64::from(height) * scale).round() as u32).max(1),
                )
            };

            let preview = if width != image.width() || height != image.height() {
                imageops::resize(&image, width, height, FilterType::Triangle)
            } else {
                image
            };

            let mut jpeg = Vec::new();
            JpegEncoder::new_with_quality(&mut jpeg, Self::PREVIEW_JPEG_QUALITY)
                .encode(
                    preview.as_raw(),
                    preview.width(),
                    preview.height(),
                    ExtendedColorType::Rgb8,
                )
                .context("failed to encode snapshot as JPEG")?;

            Ok(jpeg)
        })
        .await?
    }
}
