use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use cpal::{
    SampleFormat,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use parking_lot::Mutex;
use thiserror::Error;

use crate::codec::AudioFrame;

/// Current availability of receiver-side decoded audio playback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioPlaybackState {
    /// A playback device is available and playback is disabled.
    #[default]
    Disabled,
    /// Decoded audio is being played through the default output device.
    Active,
    /// No usable audio output device or supported stream format is available.
    Unavailable,
}

#[derive(Debug, Error)]
pub enum AudioPlaybackError {
    /// Windows exposed no default playback endpoint.
    #[error("no audio output device is available")]
    NoOutputDevice,
    /// The default endpoint configuration could not be queried.
    #[error("failed to query default audio output: {0}")]
    Query(String),
    /// The default endpoint uses a sample format this playback path does not write.
    #[error("unsupported audio output sample format: {0:?}")]
    UnsupportedFormat(SampleFormat),
    /// The output stream could not be created.
    #[error("failed to open audio output stream: {0}")]
    Open(String),
    /// The output stream could not be started.
    #[error("failed to start audio output stream: {0}")]
    Start(String),
}

/// Decoded audio output backed by the default Windows playback endpoint.
pub struct AudioPlayback {
    _stream: cpal::Stream,
    queue: Arc<Mutex<VecDeque<f32>>>,
    enabled: Arc<AtomicBool>,
    output_rate: u32,
    output_channels: usize,
}

impl AudioPlayback {
    /// Opens the default output device at its preferred format and starts
    /// streaming silence until decoded frames arrive.
    pub fn new() -> Result<Self, AudioPlaybackError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or(AudioPlaybackError::NoOutputDevice)?;
        let supported = device
            .default_output_config()
            .map_err(|error| AudioPlaybackError::Query(error.to_string()))?;
        let sample_format = supported.sample_format();

        if !matches!(
            sample_format,
            SampleFormat::F32
                | SampleFormat::I16
                | SampleFormat::U16
                | SampleFormat::I32
                | SampleFormat::F64
        ) {
            return Err(AudioPlaybackError::UnsupportedFormat(sample_format));
        }

        let config: cpal::StreamConfig = supported.into();
        let output_rate = config.sample_rate;
        let output_channels = usize::from(config.channels);
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let enabled = Arc::new(AtomicBool::new(true));
        let callback_queue = Arc::clone(&queue);
        let callback_enabled = Arc::clone(&enabled);
        let stream = device
            .build_output_stream_raw(
                config,
                sample_format,
                move |data, _| {
                    let bytes = data.bytes_mut();
                    let sample_size = sample_format.sample_size();
                    let sample_count = bytes.len() / sample_size;
                    let active = callback_enabled.load(Ordering::Acquire);
                    let mut queue = callback_queue.lock();

                    for index in 0..sample_count {
                        let sample = if active {
                            queue.pop_front().unwrap_or(0.0)
                        } else {
                            0.0
                        };
                        let range = index * sample_size..(index + 1) * sample_size;
                        write_sample(&mut bytes[range], sample_format, sample);
                    }
                },
                |error| tracing::warn!(target: "receiver.audio", %error, "audio output stream failed"),
                None,
            )
            .map_err(|error| AudioPlaybackError::Open(error.to_string()))?;
        stream
            .play()
            .map_err(|error| AudioPlaybackError::Start(error.to_string()))?;

        Ok(Self {
            _stream: stream,
            queue,
            enabled,
            output_rate,
            output_channels,
        })
    }

    /// Returns a cloneable sink suitable for the receiver audio callback.
    pub fn handle(&self) -> AudioHandle {
        AudioHandle {
            queue: Arc::clone(&self.queue),
            enabled: Arc::clone(&self.enabled),
            output_rate: self.output_rate,
            output_channels: self.output_channels,
        }
    }

    /// Enables or mutes playback and drops buffered audio when muting.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);

        if !enabled {
            self.queue.lock().clear();
        }
    }
}

/// Cloneable PCM sink fed by the core audio decoder thread.
#[derive(Clone)]
pub struct AudioHandle {
    queue: Arc<Mutex<VecDeque<f32>>>,
    enabled: Arc<AtomicBool>,
    output_rate: u32,
    output_channels: usize,
}

impl AudioHandle {
    /// Converts and enqueues one decoded PCM frame, keeping the queue below
    /// roughly 500 milliseconds of output audio.
    pub fn push(&self, frame: &AudioFrame) {
        if !self.enabled.load(Ordering::Acquire)
            || frame.frames == 0
            || frame.channels == 0
            || frame.sample_rate <= 0
        {
            return;
        }

        let input_channels = frame.channels;
        let input_frames = frame.frames.min(frame.samples.len() / input_channels);
        if input_frames == 0 {
            return;
        }

        let input_rate = frame.sample_rate as u32;
        let output_frames = ((input_frames as u64 * u64::from(self.output_rate))
            / u64::from(input_rate))
        .max(1) as usize;
        let mut queue = self.queue.lock();

        if input_rate == self.output_rate && input_channels == self.output_channels {
            queue.reserve(input_frames * input_channels);

            for &sample in &frame.samples[..input_frames * input_channels] {
                queue.push_back(f32::from(sample) / 32_768.0);
            }
        } else {
            for output_index in 0..output_frames {
                let input_index = ((output_index as u64 * u64::from(input_rate))
                    / u64::from(self.output_rate)) as usize;
                let input_index = input_index.min(input_frames - 1);

                for channel in 0..self.output_channels {
                    let sample = if self.output_channels == 1 && input_channels > 1 {
                        let start = input_index * input_channels;
                        let sum: i32 = frame.samples[start..start + input_channels]
                            .iter()
                            .map(|&value| i32::from(value))
                            .sum();
                        sum / input_channels as i32
                    } else {
                        let source_channel = if input_channels == 1 {
                            0
                        } else {
                            channel.min(input_channels - 1)
                        };
                        i32::from(frame.samples[input_index * input_channels + source_channel])
                    };
                    queue.push_back(sample as f32 / 32_768.0);
                }
            }
        }

        let max_samples =
            (self.output_rate as usize * self.output_channels / 2).max(self.output_channels);
        while queue.len() > max_samples {
            queue.pop_front();
        }
    }
}

fn write_sample(bytes: &mut [u8], format: SampleFormat, sample: f32) {
    let sample = sample.clamp(-1.0, 1.0);

    match format {
        SampleFormat::F32 => bytes.copy_from_slice(&sample.to_ne_bytes()),
        SampleFormat::F64 => bytes.copy_from_slice(&f64::from(sample).to_ne_bytes()),
        SampleFormat::I16 => {
            let value = (sample * f32::from(i16::MAX)) as i16;
            bytes.copy_from_slice(&value.to_ne_bytes());
        }
        SampleFormat::U16 => {
            let value = ((sample * 0.5 + 0.5) * f32::from(u16::MAX)) as u16;
            bytes.copy_from_slice(&value.to_ne_bytes());
        }
        SampleFormat::I32 => {
            let value = (sample * i32::MAX as f32) as i32;
            bytes.copy_from_slice(&value.to_ne_bytes());
        }
        _ => bytes.fill(0),
    }
}
