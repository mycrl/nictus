//! Audio resampling and S16 chunking through FFmpeg `libswresample`.

use std::{
    collections::VecDeque,
    mem::MaybeUninit,
    ptr::{NonNull, null_mut},
};

use ffmpeg_sys_next::{
    AVChannelLayout, AVRounding, AVSampleFormat, SwrContext, av_channel_layout_default,
    av_channel_layout_uninit, av_rescale_rnd, swr_alloc_set_opts2, swr_convert, swr_free,
    swr_get_delay, swr_init,
};

/// Errors returned by [`AudioConverter`].
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    /// The converter could not be created.
    #[error("audio converter creation failed")]
    Create,

    /// FFmpeg failed while converting or queueing samples.
    #[error("audio conversion failed")]
    Process,
}

/// One fixed-size interleaved S16 output chunk.
pub struct AudioFrame<'a> {
    samples: &'a [i16],
    frames: u32,
    timestamp_us: i64,
}

impl AudioFrame<'_> {
    /// Interleaved output samples.
    ///
    /// The slice length is [`Self::frames`] multiplied by the configured
    /// output channel count.
    ///
    /// ```no_run
    /// use nictus_core::convert::audio::AudioConverter;
    ///
    /// let mut converter = AudioConverter::new(44_100, 2, 48_000, 2, 480)?;
    /// converter.process(&[0.0; 882], 0, |frame| {
    ///     assert_eq!(frame.samples().len(), frame.frames() as usize * 2);
    ///     true
    /// })?;
    ///
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn samples(&self) -> &[i16] {
        self.samples
    }

    /// Number of PCM frames in each channel.
    ///
    /// ```no_run
    /// use nictus_core::convert::audio::AudioConverter;
    ///
    /// let mut converter = AudioConverter::new(48_000, 2, 48_000, 2, 480)?;
    /// converter.process(&[0.0; 960], 0, |frame| {
    ///     assert_eq!(frame.frames(), 480);
    ///     true
    /// })?;
    ///
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// Timestamp reported for this chunk, in microseconds.
    ///
    /// Timestamps advance by the exact duration of one output chunk.
    ///
    /// ```no_run
    /// use nictus_core::convert::audio::AudioConverter;
    ///
    /// let mut converter = AudioConverter::new(48_000, 2, 48_000, 2, 480)?;
    /// converter.process(&[0.0; 960], 10_000, |frame| {
    ///     assert_eq!(frame.timestamp_us(), 0);
    ///     true
    /// })?;
    ///
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn timestamp_us(&self) -> i64 {
        self.timestamp_us
    }
}

/// Whether the callback wants to continue receiving chunks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessResult {
    /// The callback accepted every produced chunk.
    Continue,
    /// The callback returned `false`, or the converter rejected a chunk.
    Stopped,
}

/// Reusable interleaved-f32 to interleaved-S16 audio converter.
///
/// Input may use any positive sample rate and channel count supported by
/// FFmpeg. Output is resampled to the requested rate and channel count. The
/// callback receives exactly `frame_frames` PCM frames at a time.
///
/// The converter is movable across threads but must not be processed
/// concurrently.
///
/// ```
/// use nictus_core::convert::audio::AudioConverter;
///
/// let mut converter = AudioConverter::new(44_100, 2, 48_000, 2, 480)?;
///
/// converter.process(&[0.0; 882], 0, |frame| {
///     println!(
///         "{} samples at {} us",
///         frame.samples().len(),
///         frame.timestamp_us()
///     );
///     true
/// })?;
///
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct AudioConverter {
    resampler: Resampler,
    input_channels: usize,
    frame_frames: usize,
    timestamp_initialized: bool,
    next_timestamp_us: i64,
    pending: VecDeque<i16>,
    frame: Vec<i16>,
}

impl AudioConverter {
    /// Creates a converter from interleaved f32 audio to fixed S16 chunks.
    ///
    /// All rates and channel counts must be positive. `frame_frames` is the
    /// exact number of PCM frames delivered to each callback.
    ///
    /// ```no_run
    /// use nictus_core::convert::audio::AudioConverter;
    ///
    /// let converter = AudioConverter::new(44_100, 2, 48_000, 2, 480)?;
    ///
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn new(
        input_rate: u32,
        input_channels: u16,
        output_rate: u32,
        output_channels: u16,
        frame_frames: u32,
    ) -> Result<Self, AudioError> {
        let input_rate = i32::try_from(input_rate).map_err(|_| AudioError::Create)?;
        let output_rate = i32::try_from(output_rate).map_err(|_| AudioError::Create)?;
        let frame_frames = i32::try_from(frame_frames).map_err(|_| AudioError::Create)?;
        if input_rate <= 0
            || input_channels == 0
            || output_rate <= 0
            || output_channels == 0
            || frame_frames <= 0
        {
            return Err(AudioError::Create);
        }

        let resampler = Resampler::new(
            input_rate,
            i32::from(input_channels),
            output_rate,
            i32::from(output_channels),
        )?;

        let output_channels = usize::from(output_channels);
        let frame_frames = usize::try_from(frame_frames).map_err(|_| AudioError::Create)?;
        let frame_samples = frame_frames
            .checked_mul(output_channels)
            .ok_or(AudioError::Create)?;

        Ok(Self {
            resampler,
            input_channels: usize::from(input_channels),
            frame_frames,
            timestamp_initialized: false,
            next_timestamp_us: 0,
            pending: VecDeque::with_capacity(frame_samples * 4),
            frame: Vec::with_capacity(frame_samples),
        })
    }

    /// Converts one interleaved f32 input block.
    ///
    /// `timestamp_us` belongs to the end of the input block, matching the
    /// WASAPI capture callback. Every emitted chunk receives a monotonically
    /// increasing timestamp derived from the output duration.
    ///
    /// Returning `false` from the callback stops delivery for this block. It
    /// is reported as [`ProcessResult::Stopped`] and is not an error.
    ///
    /// ```no_run
    /// use nictus_core::convert::audio::{AudioConverter, ProcessResult};
    ///
    /// let mut converter = AudioConverter::new(44_100, 2, 48_000, 2, 480)?;
    /// let mut chunks = Vec::new();
    /// let result = converter.process(&[0.0; 882], 10_000, |frame| {
    ///     chunks.push((frame.samples().to_vec(), frame.timestamp_us()));
    ///     true
    /// })?;
    ///
    /// assert_eq!(result, ProcessResult::Continue);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn process<F>(
        &mut self,
        samples: &[f32],
        timestamp_us: i64,
        mut callback: F,
    ) -> Result<ProcessResult, AudioError>
    where
        F: FnMut(AudioFrame<'_>) -> bool,
    {
        if !samples.len().is_multiple_of(self.input_channels) {
            return Err(AudioError::Process);
        }

        if samples.is_empty() {
            return Ok(ProcessResult::Continue);
        }

        let input_frames = samples.len() / self.input_channels;
        let input_frames = i32::try_from(input_frames).map_err(|_| AudioError::Process)?;
        self.resampler
            .convert(samples, input_frames, &mut self.pending)?;

        if !self.timestamp_initialized {
            self.next_timestamp_us = timestamp_us.saturating_sub(frames_to_us(
                input_frames as usize,
                self.resampler.input_rate(),
            ));
            self.timestamp_initialized = true;
        }

        let output_channels = self.resampler.output_channels();
        let frame_duration_us = frames_to_us(self.frame_frames, self.resampler.output_rate());
        let frame_samples = self.frame_frames * output_channels;

        while self.pending.len() >= frame_samples {
            self.frame.clear();
            self.frame.extend(self.pending.drain(..frame_samples));

            let timestamp_us = self.next_timestamp_us;
            let frame = AudioFrame {
                samples: &self.frame,
                frames: self.frame_frames as u32,
                timestamp_us,
            };

            if !callback(frame) {
                return Ok(ProcessResult::Stopped);
            }

            self.next_timestamp_us = self.next_timestamp_us.saturating_add(frame_duration_us);
        }

        Ok(ProcessResult::Continue)
    }
}

fn frames_to_us(frames: usize, sample_rate: i32) -> i64 {
    let frames = i64::try_from(frames).unwrap_or(i64::MAX);
    let sample_rate = i64::from(sample_rate);
    (frames.saturating_mul(1_000_000) / sample_rate).max(0)
}

struct Resampler {
    raw: NonNull<SwrContext>,
    input_rate: i32,
    output_rate: i32,
    output_channels: usize,
    converted: Vec<i16>,
}

impl Resampler {
    fn new(
        input_rate: i32,
        input_channels: i32,
        output_rate: i32,
        output_channels: i32,
    ) -> Result<Self, AudioError> {
        let mut input_layout = unsafe { MaybeUninit::<AVChannelLayout>::zeroed().assume_init() };
        let mut output_layout = unsafe { MaybeUninit::<AVChannelLayout>::zeroed().assume_init() };

        unsafe {
            av_channel_layout_default(&mut input_layout, input_channels);
            av_channel_layout_default(&mut output_layout, output_channels);
        }

        let mut raw = null_mut();
        let status = unsafe {
            swr_alloc_set_opts2(
                &mut raw,
                &output_layout,
                AVSampleFormat::AV_SAMPLE_FMT_S16,
                output_rate,
                &input_layout,
                AVSampleFormat::AV_SAMPLE_FMT_FLT,
                input_rate,
                0,
                null_mut(),
            )
        };

        unsafe {
            av_channel_layout_uninit(&mut input_layout);
            av_channel_layout_uninit(&mut output_layout);
        }

        if status < 0 || raw.is_null() {
            if !raw.is_null() {
                unsafe {
                    swr_free(&mut raw);
                }
            }

            return Err(AudioError::Create);
        }

        if unsafe { swr_init(raw) } < 0 {
            unsafe {
                swr_free(&mut raw);
            }

            return Err(AudioError::Create);
        }

        let output_channels = usize::try_from(output_channels).map_err(|_| AudioError::Create)?;

        Ok(Self {
            raw: NonNull::new(raw).ok_or(AudioError::Create)?,
            input_rate,
            output_rate,
            output_channels,
            converted: Vec::new(),
        })
    }

    fn convert(
        &mut self,
        samples: &[f32],
        input_frames: i32,
        output: &mut VecDeque<i16>,
    ) -> Result<(), AudioError> {
        let delay = unsafe { swr_get_delay(self.raw.as_ptr(), i64::from(self.input_rate)) };
        let max_output_frames = unsafe {
            av_rescale_rnd(
                delay.saturating_add(i64::from(input_frames)),
                i64::from(self.output_rate),
                i64::from(self.input_rate),
                AVRounding::AV_ROUND_UP,
            )
        };

        let max_output_frames =
            i32::try_from(max_output_frames).map_err(|_| AudioError::Process)?;
        if max_output_frames <= 0 {
            return Err(AudioError::Process);
        }

        let max_samples = usize::try_from(max_output_frames)
            .ok()
            .and_then(|frames| frames.checked_mul(self.output_channels))
            .ok_or(AudioError::Process)?;
        self.converted.resize(max_samples, 0);

        let input_planes = [samples.as_ptr().cast::<u8>()];
        let mut output_planes = [self.converted.as_mut_ptr().cast::<u8>()];
        let output_frames = unsafe {
            swr_convert(
                self.raw.as_ptr(),
                output_planes.as_mut_ptr(),
                max_output_frames,
                input_planes.as_ptr(),
                input_frames,
            )
        };

        if output_frames < 0 {
            return Err(AudioError::Process);
        }

        let output_frames = usize::try_from(output_frames).map_err(|_| AudioError::Process)?;
        let output_samples = output_frames
            .checked_mul(self.output_channels)
            .ok_or(AudioError::Process)?;

        self.converted.truncate(output_samples);

        output.extend(self.converted.iter().copied());

        Ok(())
    }

    fn input_rate(&self) -> i32 {
        self.input_rate
    }

    fn output_rate(&self) -> i32 {
        self.output_rate
    }

    fn output_channels(&self) -> usize {
        self.output_channels
    }
}

impl Drop for Resampler {
    fn drop(&mut self) {
        let mut raw = self.raw.as_ptr();
        unsafe {
            swr_free(&mut raw);
        }
    }
}

unsafe impl Send for Resampler {}

#[cfg(test)]
mod tests {
    use crate::convert::audio::*;

    #[test]
    fn resamples_to_fixed_s16_chunks() {
        let mut converter = AudioConverter::new(44_100, 2, 48_000, 2, 480).unwrap();
        let mut chunks = Vec::<(Vec<i16>, i64)>::new();
        let mut samples = vec![0.0_f32; 441 * 2];

        for block in 0..110 {
            for frame in 0..441 {
                let value = ((frame + block) as f32 * 0.01).sin() * 0.25;
                samples[frame * 2] = value;
                samples[frame * 2 + 1] = value;
            }

            let result = converter
                .process(&samples, block as i64 * 10_000, |frame| {
                    chunks.push((frame.samples().to_vec(), frame.timestamp_us()));
                    true
                })
                .unwrap();

            assert_eq!(result, ProcessResult::Continue);
        }

        assert!(chunks.len() >= 100);
        assert!(chunks.iter().all(|(samples, _)| samples.len() == 480 * 2));
        assert!(
            chunks
                .iter()
                .flat_map(|(samples, _)| samples)
                .any(|sample| *sample != 0)
        );
        assert!(
            chunks
                .windows(2)
                .all(|pair| pair[1].1 - pair[0].1 == 10_000)
        );
    }
}
