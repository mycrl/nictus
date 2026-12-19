//! Normalized inbound WebRTC statistics.

use std::time::Instant;

use parking_lot::Mutex;
use serde_json::Value;
use thiserror::Error;

/// Inbound video and transport metrics for one receiver session.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReceiverStats {
    /// Estimated network and jitter-buffer latency in milliseconds.
    pub latency_ms: f64,
    /// Selected candidate-pair round-trip time in milliseconds.
    pub round_trip_ms: f64,
    /// Recent video payload bitrate in kilobits per second.
    pub bitrate_kbps: f64,
    /// Recent decoded frame rate.
    pub frames_per_second: f64,
    /// RTP jitter in milliseconds.
    pub jitter_ms: f64,
    /// Inbound packet-loss percentage.
    pub packet_loss_percent: f64,
    /// Cumulative decoded frames.
    pub frames_decoded: u64,
    /// Cumulative frames dropped before decoding.
    pub frames_dropped: u64,
    /// Average decode time per frame in milliseconds.
    pub decode_ms: f64,
    /// Average time spent in WebRTC's jitter buffer.
    pub jitter_buffer_ms: f64,
    /// Requested minimum playout delay.
    pub minimum_playout_delay_ms: u32,
}

/// A WebRTC statistics report could not be parsed.
#[derive(Debug, Error)]
pub enum ReceiverStatsError {
    /// The native report was not valid JSON.
    #[error("invalid WebRTC statistics JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The JSON did not contain a statistics collection.
    #[error("WebRTC statistics report has no entries")]
    MissingReport,
}

#[derive(Clone, Copy)]
struct Counters {
    timestamp: Instant,
    bytes: u64,
    frames: u64,
}

pub(crate) struct ReceiverStatsReader {
    previous: Mutex<Option<Counters>>,
    rates: Mutex<(f64, f64)>,
    minimum_playout_delay_ms: u32,
}

impl ReceiverStatsReader {
    pub(crate) fn new(minimum_playout_delay_ms: u32) -> Self {
        Self {
            previous: Mutex::new(None),
            rates: Mutex::new((0.0, 0.0)),
            minimum_playout_delay_ms,
        }
    }

    pub(crate) fn read(&self, json: &str) -> Result<ReceiverStats, ReceiverStatsError> {
        let value: Value = serde_json::from_str(json)?;
        let entries = value
            .get("stats")
            .and_then(Value::as_array)
            .or_else(|| value.as_array())
            .ok_or(ReceiverStatsError::MissingReport)?;

        let mut video = None;
        let mut transport = None;
        let mut pairs = Vec::new();
        for entry in entries {
            match entry.get("type").and_then(Value::as_str) {
                Some("inbound-rtp")
                    if entry
                        .get("kind")
                        .or_else(|| entry.get("mediaType"))
                        .and_then(Value::as_str)
                        .is_none_or(|kind| kind == "video") =>
                {
                    video = Some(entry);
                }
                Some("transport") => transport = Some(entry),
                Some("candidate-pair") => pairs.push(entry),
                _ => {}
            }
        }

        let video = video.cloned().unwrap_or(Value::Null);
        let transport = transport.cloned().unwrap_or(Value::Null);
        let pair = select_pair(&transport, &pairs);

        let bytes_received = number(&video, "bytesReceived").unwrap_or(0.0) as u64;
        let retransmitted = number(&video, "retransmittedBytesReceived").unwrap_or(0.0) as u64;
        let bytes = bytes_received.saturating_sub(retransmitted);
        let frames = number(&video, "framesDecoded")
            .or_else(|| number(&video, "framesReceived"))
            .unwrap_or(0.0) as u64;
        let now = Instant::now();

        let mut previous = self.previous.lock();
        if let Some(old) = *previous {
            let elapsed_ms = now.duration_since(old.timestamp).as_secs_f64() * 1000.0;
            if elapsed_ms >= 500.0 {
                let bitrate = bytes.saturating_sub(old.bytes) as f64 * 8.0 / elapsed_ms;
                let fps = frames.saturating_sub(old.frames) as f64 * 1000.0 / elapsed_ms;
                *self.rates.lock() = (bitrate, fps);
                *previous = Some(Counters {
                    timestamp: now,
                    bytes,
                    frames,
                });
            }
        } else {
            *previous = Some(Counters {
                timestamp: now,
                bytes,
                frames,
            });
        }

        let (bitrate_kbps, frames_per_second) = *self.rates.lock();
        let round_trip_ms = number(pair.unwrap_or(&Value::Null), "currentRoundTripTime")
            .map(|seconds| seconds * 1000.0)
            .unwrap_or(0.0);
        let emitted = number(&video, "jitterBufferEmittedCount").unwrap_or(0.0);
        let jitter_buffer_ms = if emitted > 0.0 {
            number(&video, "jitterBufferDelay").unwrap_or(0.0) / emitted * 1000.0
        } else {
            0.0
        };
        let packets_lost = number(&video, "packetsLost").unwrap_or(0.0).max(0.0);
        let packets_received = number(&video, "packetsReceived").unwrap_or(0.0).max(0.0);
        let packet_total = packets_lost + packets_received;
        let frames_decoded = frames;
        let decode_ms = if frames_decoded > 0 {
            number(&video, "totalDecodeTime").unwrap_or(0.0) / frames_decoded as f64 * 1000.0
        } else {
            0.0
        };

        Ok(ReceiverStats {
            latency_ms: if round_trip_ms > 0.0 || jitter_buffer_ms > 0.0 {
                round_trip_ms / 2.0 + jitter_buffer_ms
            } else {
                0.0
            },
            round_trip_ms,
            bitrate_kbps,
            frames_per_second,
            jitter_ms: number(&video, "jitter").unwrap_or(0.0) * 1000.0,
            packet_loss_percent: if packet_total > 0.0 {
                packets_lost / packet_total * 100.0
            } else {
                0.0
            },
            frames_decoded,
            frames_dropped: number(&video, "framesDropped").unwrap_or(0.0) as u64,
            decode_ms,
            jitter_buffer_ms,
            minimum_playout_delay_ms: self.minimum_playout_delay_ms,
        })
    }
}

fn number(value: &Value, field: &str) -> Option<f64> {
    value
        .get(field)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
}

fn select_pair<'a>(transport: &Value, pairs: &'a [&'a Value]) -> Option<&'a Value> {
    let selected_id = transport
        .get("selectedCandidatePairId")
        .and_then(Value::as_str);

    selected_id
        .and_then(|id| {
            pairs
                .iter()
                .copied()
                .find(|pair| pair.get("id").and_then(Value::as_str) == Some(id))
        })
        .or_else(|| {
            pairs.iter().copied().find(|pair| {
                number(pair, "currentRoundTripTime").unwrap_or(0.0) > 0.0
                    && pair
                        .get("selected")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
            })
        })
        .or_else(|| {
            pairs
                .iter()
                .copied()
                .filter(|pair| {
                    pair.get("state").and_then(Value::as_str) == Some("succeeded")
                        || pair
                            .get("nominated")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                })
                .max_by(|left, right| {
                    number(left, "bytesReceived")
                        .unwrap_or(0.0)
                        .total_cmp(&number(right, "bytesReceived").unwrap_or(0.0))
                })
        })
}
