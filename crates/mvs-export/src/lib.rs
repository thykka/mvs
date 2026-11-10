//! Export (`features/export.md`): renders the whole project offline, frame
//! by frame, and pipes the frames to ffmpeg.
//!
//! - [`ffmpeg`]: the command line (the pure [`ffmpeg::ffmpeg_args`]),
//!   detecting ffmpeg and its encoders, and the ffmpeg process.
//! - [`render`]: the deterministic render loop, writing into a
//!   [`render::FrameSink`], so tests can check frames without ffmpeg.
//! - [`job`]: an export on a background thread, with progress and cancel.

pub mod ffmpeg;
pub mod job;
pub mod render;
