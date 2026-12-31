//! Video-file adapters shared by the Nictus training and validation binaries.
//!
//! The application owns source demuxing, D3D11VA decode, NVENC AV1 compression,
//! and the second D3D11VA decode. The reusable training library remains
//! independent of video files, codecs, and command-line interfaces.

pub mod cli;
pub mod video;

pub use cli::VideoInputArgs;
pub use video::{RoundTripFrame, VideoRoundTrip, VideoRoundTripOptions, VideoRunSummary};
