//! Video clips (`features/video-layer.md`): probing a source with ffprobe,
//! decoding its frames through ffmpeg, and the proxies the preview scrubs.
//!
//! - [`probe`]: a source's size, color tags and frame timestamps.
//! - [`decoder`]: the original decoder, an ffmpeg process piping RGBA frames.
//! - [`proxy`]: the proxy frame store (JPEG frames with an index), how it's
//!   made, and reading frames from it.
//! - [`cache`]: where proxies live, their keys, and the size cap.
//!
//! Both decoders hand out [`VideoFrame`]s through [`VideoSource`], so their
//! users don't know which one they get. The frame math (source times, frame
//! lookup, clamping) is pure and lives in [`mvs_core::video`].

pub mod cache;
pub mod decoder;
pub mod probe;
pub mod process;
pub mod proxy;

use std::sync::Arc;

pub use probe::VideoInfo;

/// A decoded source frame: sRGB-encoded RGBA8, opaque.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoFrame {
    /// The frame's index in the source's timestamp list.
    pub index: usize,
    pub size: [u32; 2],
    /// `size[0] × size[1] × 4` bytes, rows top to bottom.
    pub pixels: Arc<Vec<u8>>,
}

/// Where a clip's frames come from: the original file or its proxy.
pub trait VideoSource: Send {
    /// The frame at `index` in the source's timestamp list.
    fn frame(&mut self, index: usize) -> Result<VideoFrame, String>;
}
