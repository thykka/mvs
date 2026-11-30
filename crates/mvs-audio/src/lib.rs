//! Audio for mvs (`features/audio.md`): decoding MP3 and FLAC into memory,
//! the peak overview for the waveform strip, playback with the audio clock,
//! and frame-exact analysis.
//!
//! Everything except [`output`] is pure and device-free, so it's unit tested
//! with synthetic signals. [`output`] is the thin cpal glue around
//! [`engine::Engine`].

pub mod analysis;
pub mod clock;
pub mod data;
pub mod decode;
pub mod engine;
pub mod output;
pub mod peaks;

use std::fmt;

/// Decoded audio: planar stereo `f32` at the file's native sample rate.
/// Mono files are duplicated to both channels, and files with more than two
/// channels are downmixed (see [`decode::downmix_to_stereo`]).
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    /// The file's own channel count, before the downmix: shown in the
    /// Project view (`features/project-settings.md`). 2 unless set.
    pub source_channels: usize,
}

impl DecodedAudio {
    /// Builds stereo audio from two equally long channels.
    ///
    /// # Panics
    /// If the channels differ in length or the sample rate is 0.
    pub fn new(sample_rate: u32, left: Vec<f32>, right: Vec<f32>) -> Self {
        assert_eq!(left.len(), right.len(), "channels must be equally long");
        assert!(sample_rate > 0, "sample rate must be positive");
        Self {
            sample_rate,
            left,
            right,
            source_channels: 2,
        }
    }

    /// The same audio, noting how many channels the file had.
    pub fn with_source_channels(self, source_channels: usize) -> Self {
        Self {
            source_channels,
            ..self
        }
    }

    /// Number of sample frames (samples per channel).
    pub fn frames(&self) -> usize {
        self.left.len()
    }

    /// Length in seconds.
    pub fn duration(&self) -> f64 {
        clock::frames_to_secs(self.frames() as f64, self.sample_rate)
    }
}

/// An audio error, with a message meant for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioError(pub String);

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AudioError {}

impl AudioError {
    pub(crate) fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}
