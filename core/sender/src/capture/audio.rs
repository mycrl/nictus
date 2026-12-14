//! Low-latency Windows output-loopback capture.

use std::{
    io,
    mem::size_of,
    slice,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel},
    },
    thread::{Builder, JoinHandle},
    time::{Duration, Instant},
};

use crate::convert::audio::{AudioConverter, ProcessResult};

use cpal::{
    SampleFormat, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

const DEFAULT_SAMPLE_RATE: u32 = 48_000;
const DEFAULT_CHANNELS: u16 = 2;
const DEFAULT_FRAME_DURATION_MS: u32 = 10;
const AUDIO_BLOCK_QUEUE_CAPACITY: usize = 4;
const AUDIO_BUFFER_POOL_CAPACITY: usize = AUDIO_BLOCK_QUEUE_CAPACITY + 2;
const AUDIO_BUFFER_POOL_DURATION_MS: u32 = 100;
const AUDIO_WORKER_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Errors returned by system-audio capture.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AudioCaptureError {
    /// No Windows audio output device is available.
    #[error("no audio output device is available")]
    NoOutputDevice,

    /// The configured output device was not found.
    #[error("audio output device not found: {0}")]
    DeviceNotFound(String),

    /// CPAL failed to query or configure the output device.
    #[error("audio device operation failed: {0}")]
    Device(String),

    /// The requested output format is invalid.
    #[error("invalid audio capture options: {0}")]
    InvalidOptions(&'static str),

    /// The output device reported a sample format that cannot be converted.
    #[error("unsupported audio sample format: {0}")]
    UnsupportedSampleFormat(String),

    /// FFmpeg could not create or run the audio converter.
    #[error("audio conversion failed: {0}")]
    ConversionFailed(#[from] crate::convert::audio::AudioError),

    /// The dedicated audio processing worker could not be started.
    #[error("audio processing worker failed: {0}")]
    Worker(#[source] io::Error),
}

/// Format and chunking settings for loopback capture.
///
/// Audio is converted with FFmpeg's `libswresample` to interleaved signed
/// 16-bit PCM. Every [`AudioSink`] callback receives exactly one chunk of
/// `sample_rate * frame_duration_ms / 1000` frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioCaptureOptions {
    /// Output endpoint name, or `None` for the default endpoint.
    pub device: Option<String>,
    /// Output sample rate in hertz.
    pub sample_rate: u32,
    /// Output channels. WebRTC normally uses mono or stereo.
    pub channels: u16,
    /// Duration of each emitted chunk in milliseconds.
    pub frame_duration_ms: u32,
}

impl Default for AudioCaptureOptions {
    fn default() -> Self {
        Self {
            device: None,
            sample_rate: DEFAULT_SAMPLE_RATE,
            channels: DEFAULT_CHANNELS,
            frame_duration_ms: DEFAULT_FRAME_DURATION_MS,
        }
    }
}

impl AudioCaptureOptions {
    /// Validates the output sample rate, channel count, and chunk duration.
    pub fn validate(&self) -> Result<(), AudioCaptureError> {
        if self.sample_rate == 0 {
            return Err(AudioCaptureError::InvalidOptions(
                "sample_rate must be positive",
            ));
        }

        if self.channels == 0 {
            return Err(AudioCaptureError::InvalidOptions(
                "channels must be positive",
            ));
        }

        if self.frame_duration_ms == 0 {
            return Err(AudioCaptureError::InvalidOptions(
                "frame_duration_ms must be positive",
            ));
        }

        Ok(())
    }

    /// Returns the number of PCM frames in one output chunk.
    pub fn chunk_frames(&self) -> Result<u32, AudioCaptureError> {
        self.validate()?;

        let frames = u64::from(self.sample_rate)
            .checked_mul(u64::from(self.frame_duration_ms))
            .ok_or(AudioCaptureError::InvalidOptions("chunk is too large"))?
            / 1000;

        if frames == 0 {
            return Err(AudioCaptureError::InvalidOptions(
                "frame duration contains no PCM frames",
            ));
        }

        u32::try_from(frames).map_err(|_| AudioCaptureError::InvalidOptions("chunk is too large"))
    }
}

/// Metadata for one output endpoint that can be captured as loopback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    /// Device name used by [`AudioCapture::new`].
    pub name: String,
    /// Whether this is the default output device.
    pub default: bool,
}

/// One borrowed block of interleaved signed 16-bit PCM.
pub struct AudioFrame<'a> {
    sample_rate: u32,
    channels: u16,
    frames: u32,
    timestamp: Duration,
    samples: &'a [i16],
}

impl AudioFrame<'_> {
    /// Sample rate in hertz.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Number of interleaved channels.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Number of PCM frames in each channel.
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// Time since the loopback stream started.
    pub fn timestamp(&self) -> Duration {
        self.timestamp
    }

    /// Interleaved PCM samples. The length is `frames * channels`.
    pub fn samples(&self) -> &[i16] {
        self.samples
    }
}

/// Receives fixed-size output chunks on the dedicated audio processing thread.
pub trait AudioSink: Send + Sync + 'static {
    /// Handles one chunk synchronously.
    fn on_audio(&self, frame: &AudioFrame<'_>);
}

impl<T> AudioSink for Arc<T>
where
    T: AudioSink + ?Sized,
{
    fn on_audio(&self, frame: &AudioFrame<'_>) {
        (**self).on_audio(frame);
    }
}

/// Captures the Windows output mix through WASAPI loopback.
pub struct AudioCapture {
    stream: Option<Stream>,
    processor: AudioProcessor,
    running: bool,
}

impl AudioCapture {
    /// Opens the selected output endpoint using stereo 48 kHz, 10 ms chunks.
    ///
    /// `device_name` is matched against the names returned by
    /// [`list_audio_devices`]. `None` uses the default output endpoint.
    pub fn new<S>(device_name: Option<&str>, sink: S) -> Result<Self, AudioCaptureError>
    where
        S: AudioSink,
    {
        Self::new_with_options(
            AudioCaptureOptions {
                device: device_name.map(ToOwned::to_owned),
                ..AudioCaptureOptions::default()
            },
            sink,
        )
    }

    /// Opens the selected output endpoint with explicit output settings.
    pub fn new_with_options<S>(
        options: AudioCaptureOptions,
        sink: S,
    ) -> Result<Self, AudioCaptureError>
    where
        S: AudioSink,
    {
        let host = cpal::default_host();
        let device = match options.device.as_deref() {
            Some(name) => host
                .output_devices()
                .map_err(|error| AudioCaptureError::Device(error.to_string()))?
                .find(|device| device.to_string() == name)
                .ok_or_else(|| AudioCaptureError::DeviceNotFound(name.to_owned()))?,
            None => host
                .default_output_device()
                .ok_or(AudioCaptureError::NoOutputDevice)?,
        };

        let supported = device
            .default_output_config()
            .map_err(|error| AudioCaptureError::Device(error.to_string()))?;

        let sample_format = supported.sample_format();
        if !supports_sample_format(sample_format) {
            return Err(AudioCaptureError::UnsupportedSampleFormat(format!(
                "{sample_format:?}"
            )));
        }

        let config: StreamConfig = supported.into();
        let input_rate = config.sample_rate;
        let input_channels = config.channels;
        let frame_frames = options.chunk_frames()?;
        let converter = AudioConverter::new(
            input_rate,
            input_channels,
            options.sample_rate,
            options.channels,
            frame_frames,
        )?;

        let buffer_bytes = u64::from(input_rate)
            .saturating_mul(u64::from(input_channels))
            .saturating_mul(u64::try_from(sample_format.sample_size()).unwrap_or(u64::MAX))
            .saturating_mul(u64::from(AUDIO_BUFFER_POOL_DURATION_MS))
            / 1000;

        let buffer_words = usize::try_from(buffer_bytes)
            .unwrap_or(usize::MAX)
            .div_ceil(size_of::<u64>())
            .max(1);

        let (block_sender, block_receiver) = sync_channel(AUDIO_BLOCK_QUEUE_CAPACITY);
        let (free_sender, free_receiver) = sync_channel(AUDIO_BUFFER_POOL_CAPACITY);

        for _ in 0..AUDIO_BUFFER_POOL_CAPACITY {
            free_sender.send(vec![0_u64; buffer_words]).map_err(|_| {
                AudioCaptureError::Worker(io::Error::other(
                    "audio buffer pool initialization failed",
                ))
            })?;
        }

        let sink: Arc<dyn AudioSink> = Arc::new(sink);
        let active = Arc::new(AtomicBool::new(true));
        let dropped = Arc::new(AtomicU64::new(0));
        let processor = AudioProcessor::spawn(AudioProcessorStartup {
            receiver: block_receiver,
            free_sender: free_sender.clone(),
            converter,
            sink: sink.clone(),
            sample_format,
            input_channels,
            options: options.clone(),
            active: active.clone(),
            dropped: dropped.clone(),
        })?;

        let started = Instant::now();
        let callback_free_sender = free_sender;
        let callback_active = active.clone();
        let stream_error_active = active.clone();
        let callback_dropped = dropped.clone();

        let stream = device
            .build_input_stream_raw(
                config,
                sample_format,
                move |data, _| {
                    if !callback_active.load(Ordering::Acquire) {
                        return;
                    }

                    let timestamp_us =
                        i64::try_from(started.elapsed().as_micros()).unwrap_or(i64::MAX);

                    let storage = match free_receiver.try_recv() {
                        Ok(storage) => storage,
                        Err(TryRecvError::Empty) => {
                            callback_dropped.fetch_add(1, Ordering::Relaxed);

                            return;
                        }
                        Err(TryRecvError::Disconnected) => {
                            callback_active.store(false, Ordering::Release);

                            return;
                        }
                    };

                    let bytes = data.bytes();
                    if bytes.is_empty() {
                        let _ = callback_free_sender.try_send(storage);

                        return;
                    }

                    let block = AudioBlock::new(bytes, timestamp_us, storage);
                    match block_sender.try_send(block) {
                        Ok(()) => {}
                        Err(TrySendError::Full(block)) => {
                            callback_dropped.fetch_add(1, Ordering::Relaxed);
                            let _ = callback_free_sender.try_send(block.into_storage());
                        }
                        Err(TrySendError::Disconnected(_)) => {
                            callback_active.store(false, Ordering::Release);
                        }
                    }
                },
                move |error| {
                    tracing::warn!(%error, "WASAPI loopback stream failed");

                    stream_error_active.store(false, Ordering::Release);
                },
                None,
            )
            .map_err(|error| AudioCaptureError::Device(error.to_string()))?;

        tracing::info!(
            target: "capture",
            device = %device,
            options = ?options,
            input_rate,
            input_channels,
            chunk_frames = frame_frames,
            "system audio capture configured"
        );

        Ok(Self {
            stream: Some(stream),
            processor,
            running: false,
        })
    }

    /// Starts loopback capture.
    pub fn start(&mut self) -> Result<(), AudioCaptureError> {
        if self.running {
            return Ok(());
        }

        self.stream
            .as_ref()
            .ok_or_else(|| AudioCaptureError::Device("audio stream is closed".to_owned()))?
            .play()
            .map_err(|error| AudioCaptureError::Device(error.to_string()))?;

        self.running = true;

        tracing::info!(target: "capture", "system audio capture started");

        Ok(())
    }

    /// Pauses loopback capture.
    pub fn stop(&mut self) -> Result<(), AudioCaptureError> {
        if !self.running {
            return Ok(());
        }

        self.stream
            .as_ref()
            .ok_or_else(|| AudioCaptureError::Device("audio stream is closed".to_owned()))?
            .pause()
            .map_err(|error| AudioCaptureError::Device(error.to_string()))?;

        self.running = false;

        tracing::info!(target: "capture", "system audio capture stopped");

        Ok(())
    }

    /// Returns the currently installed sink.
    pub fn sink(&self) -> &Arc<dyn AudioSink> {
        self.processor.sink()
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        let _ = self.stop();
        self.stream.take();
        self.processor.close();
    }
}

struct AudioProcessorStartup {
    receiver: Receiver<AudioBlock>,
    free_sender: SyncSender<Vec<u64>>,
    converter: AudioConverter,
    sink: Arc<dyn AudioSink>,
    sample_format: SampleFormat,
    input_channels: u16,
    options: AudioCaptureOptions,
    active: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
}

struct AudioProcessor {
    worker: Option<JoinHandle<()>>,
    active: Arc<AtomicBool>,
    sink: Arc<dyn AudioSink>,
}

impl AudioProcessor {
    fn spawn(startup: AudioProcessorStartup) -> Result<Self, AudioCaptureError> {
        let active = startup.active.clone();
        let sink = startup.sink.clone();
        let worker = Builder::new()
            .name("nictus-audio-processor".to_owned())
            .spawn(move || AudioProcessorWorker::new(startup).run())
            .map_err(AudioCaptureError::Worker)?;

        Ok(Self {
            worker: Some(worker),
            active,
            sink,
        })
    }

    fn sink(&self) -> &Arc<dyn AudioSink> {
        &self.sink
    }

    fn close(&mut self) {
        self.active.store(false, Ordering::Release);
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!(target: "capture", "audio processing worker panicked");
        }
    }
}

impl Drop for AudioProcessor {
    fn drop(&mut self) {
        self.close();
    }
}

struct AudioProcessorWorker {
    receiver: Receiver<AudioBlock>,
    free_sender: SyncSender<Vec<u64>>,
    converter: AudioConverter,
    sink: Arc<dyn AudioSink>,
    sample_format: SampleFormat,
    input_channels: usize,
    options: AudioCaptureOptions,
    active: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    scratch: Vec<f32>,
}

impl AudioProcessorWorker {
    fn new(startup: AudioProcessorStartup) -> Self {
        Self {
            receiver: startup.receiver,
            free_sender: startup.free_sender,
            converter: startup.converter,
            sink: startup.sink,
            sample_format: startup.sample_format,
            input_channels: usize::from(startup.input_channels),
            options: startup.options,
            active: startup.active,
            dropped: startup.dropped,
            scratch: Vec::new(),
        }
    }

    fn run(mut self) {
        loop {
            self.report_dropped();
            match self.receiver.recv_timeout(AUDIO_WORKER_POLL_INTERVAL) {
                Ok(block) => {
                    let keep_running = self.process(&block);
                    let mut storage = block.into_storage();

                    storage.clear();

                    if self.free_sender.send(storage).is_err() {
                        break;
                    }

                    if !keep_running {
                        break;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        self.active.store(false, Ordering::Release);
        self.report_dropped();
    }

    fn process(&mut self, block: &AudioBlock) -> bool {
        if !write_f32_samples(block.bytes(), self.sample_format, &mut self.scratch) {
            tracing::error!(
                target: "capture",
                format = ?self.sample_format,
                bytes = block.byte_len(),
                "unsupported or misaligned WASAPI audio block"
            );

            return false;
        }

        if self.scratch.is_empty() || !self.scratch.len().is_multiple_of(self.input_channels) {
            return true;
        }

        let result = self
            .converter
            .process(&self.scratch, block.timestamp_us(), |frame| {
                self.sink.on_audio(&AudioFrame {
                    sample_rate: self.options.sample_rate,
                    channels: self.options.channels,
                    frames: frame.frames(),
                    timestamp: Duration::from_micros(
                        u64::try_from(frame.timestamp_us().max(0)).unwrap_or(0),
                    ),
                    samples: frame.samples(),
                });

                true
            });

        match result {
            Ok(ProcessResult::Continue) => true,
            Ok(ProcessResult::Stopped) => false,
            Err(error) => {
                tracing::error!(target: "capture", %error, "FFmpeg audio conversion failed");

                false
            }
        }
    }

    fn report_dropped(&self) {
        let dropped = self.dropped.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            tracing::warn!(
                target: "capture",
                blocks = dropped,
                "audio processing is not keeping up; dropped captured blocks"
            );
        }
    }
}

struct AudioBlock {
    storage: Vec<u64>,
    byte_len: usize,
    timestamp_us: i64,
}

impl AudioBlock {
    fn new(bytes: &[u8], timestamp_us: i64, mut storage: Vec<u64>) -> Self {
        let words = bytes.len().div_ceil(size_of::<u64>());
        if storage.capacity() < words {
            storage.reserve(words.saturating_sub(storage.len()));
        }

        storage.resize(words, 0);

        // The resized u64 storage reserves at least `bytes.len()` bytes and its
        // alignment satisfies every supported CPAL scalar type.
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                storage.as_mut_ptr().cast::<u8>(),
                bytes.len(),
            );
        }

        Self {
            storage,
            byte_len: bytes.len(),
            timestamp_us,
        }
    }

    fn bytes(&self) -> &[u8] {
        // `byte_len` never exceeds the byte capacity of `storage`; `new`
        // computes it from the same source slice that initializes the bytes.
        unsafe { slice::from_raw_parts(self.storage.as_ptr().cast::<u8>(), self.byte_len) }
    }

    fn byte_len(&self) -> usize {
        self.byte_len
    }

    fn timestamp_us(&self) -> i64 {
        self.timestamp_us
    }

    fn into_storage(self) -> Vec<u64> {
        self.storage
    }
}

/// Lists output endpoints that can be captured as loopback.
pub fn list_audio_devices() -> Result<Vec<AudioDeviceInfo>, AudioCaptureError> {
    let host = cpal::default_host();
    let default = host
        .default_output_device()
        .map(|device| device.to_string());

    let devices = host
        .output_devices()
        .map_err(|error| AudioCaptureError::Device(error.to_string()))?;

    devices
        .map(|device| {
            let name = device.to_string();
            Ok(AudioDeviceInfo {
                default: default.as_deref() == Some(name.as_str()),
                name,
            })
        })
        .collect()
}

fn supports_sample_format(format: SampleFormat) -> bool {
    matches!(
        format,
        SampleFormat::I8
            | SampleFormat::I16
            | SampleFormat::I24
            | SampleFormat::I32
            | SampleFormat::I64
            | SampleFormat::U8
            | SampleFormat::U16
            | SampleFormat::U24
            | SampleFormat::U32
            | SampleFormat::U64
            | SampleFormat::F32
            | SampleFormat::F64
    )
}

fn write_f32_samples(bytes: &[u8], format: SampleFormat, output: &mut Vec<f32>) -> bool {
    output.clear();

    let converted = match format {
        SampleFormat::I8 => extend_samples(bytes, output, |value: i8| {
            f32::from(value) / f32::from(i8::MAX)
        }),
        SampleFormat::U8 => extend_samples(bytes, output, |value: u8| {
            (f32::from(value) - 128.0) / 128.0
        }),
        SampleFormat::I16 => extend_samples(bytes, output, |value: i16| {
            f32::from(value) / f32::from(i16::MAX)
        }),
        SampleFormat::U16 => extend_samples(bytes, output, |value: u16| {
            (f32::from(value) - 32768.0) / 32768.0
        }),
        SampleFormat::I24 => extend_samples(bytes, output, |value: i32| value as f32 / 8_388_608.0),
        SampleFormat::U24 => extend_samples(bytes, output, |value: i32| {
            (value as f32 - 8_388_608.0) / 8_388_608.0
        }),
        SampleFormat::I32 => {
            extend_samples(bytes, output, |value: i32| value as f32 / i32::MAX as f32)
        }
        SampleFormat::U32 => extend_samples(bytes, output, |value: u32| {
            (value as f32 - 2_147_483_648.0) / 2_147_483_648.0
        }),
        SampleFormat::I64 => extend_samples(bytes, output, |value: i64| {
            (value as f64 / i64::MAX as f64) as f32
        }),
        SampleFormat::U64 => extend_samples(bytes, output, |value: u64| {
            ((value as f64 - 9_223_372_036_854_775_808.0) / 9_223_372_036_854_775_808.0) as f32
        }),
        SampleFormat::F32 => {
            let Some(samples) = cast_samples::<f32>(bytes) else {
                return false;
            };

            output.extend_from_slice(samples);

            true
        }
        SampleFormat::F64 => extend_samples(bytes, output, |value: f64| value as f32),
        SampleFormat::DsdU8 | SampleFormat::DsdU16 | SampleFormat::DsdU32 | _ => false,
    };

    if !converted {
        output.clear();
    }

    converted
}

fn extend_samples<T>(bytes: &[u8], output: &mut Vec<f32>, convert: impl Fn(T) -> f32) -> bool
where
    T: Copy + cpal::SizedSample,
{
    let Some(samples) = cast_samples::<T>(bytes) else {
        return false;
    };

    output.extend(samples.iter().copied().map(convert));

    true
}

fn cast_samples<T>(bytes: &[u8]) -> Option<&[T]>
where
    T: Copy,
{
    if !bytes.len().is_multiple_of(size_of::<T>()) {
        return None;
    }

    // AudioBlock stores raw bytes in u64-aligned storage, so all supported
    // CPAL scalar types satisfy the alignment requirement.
    Some(unsafe { slice::from_raw_parts(bytes.as_ptr().cast::<T>(), bytes.len() / size_of::<T>()) })
}
