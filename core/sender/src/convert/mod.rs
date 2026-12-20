//! Audio and video conversion for the Nictus media pipeline.
//!
//! GPU video conversion uses the Windows D3D11 Video Processor. Software
//! conversion turns row-padded NV12 into FFmpeg I420 frames. Audio conversion
//! uses FFmpeg `libswresample` and emits fixed-size S16 chunks.

pub mod audio;
pub mod video;
