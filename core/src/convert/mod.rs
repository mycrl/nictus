//! Audio and video conversion for the Nictus media pipeline.
//!
//! GPU video conversion uses `ID3D11VideoProcessor`. Software conversion turns
//! row-padded NV12 into FFmpeg I420 frames. Audio conversion uses FFmpeg
//! `libswresample` and emits fixed-size S16 chunks.

pub mod audio;
pub mod video;
