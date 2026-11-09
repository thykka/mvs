//! The peak overview drawn by the timeline waveform strip: min and max per
//! block of [`PEAK_BLOCK`] frames, over both channels.

use crate::DecodedAudio;

/// Frames per peak block.
pub const PEAK_BLOCK: usize = 256;

/// Min/max per block of [`PEAK_BLOCK`] frames. The extremes are taken over
/// both channels, so content that cancels in a mono mix still shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeakOverview {
    pub sample_rate: u32,
    pub min: Vec<f32>,
    pub max: Vec<f32>,
}

impl PeakOverview {
    pub fn build(audio: &DecodedAudio) -> Self {
        let blocks = audio.frames().div_ceil(PEAK_BLOCK);
        let mut min = Vec::with_capacity(blocks);
        let mut max = Vec::with_capacity(blocks);
        for (l, r) in audio
            .left
            .chunks(PEAK_BLOCK)
            .zip(audio.right.chunks(PEAK_BLOCK))
        {
            let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
            for &s in l.iter().chain(r) {
                lo = lo.min(s);
                hi = hi.max(s);
            }
            min.push(lo);
            max.push(hi);
        }
        Self {
            sample_rate: audio.sample_rate,
            min,
            max,
        }
    }

    /// Number of blocks.
    pub fn len(&self) -> usize {
        self.min.len()
    }

    pub fn is_empty(&self) -> bool {
        self.min.is_empty()
    }

    /// Min and max over the audio between `start` and `end` seconds (audio
    /// time, not project time), at block resolution. `None` if the range
    /// holds no audio. For drawing one pixel column at any zoom level.
    pub fn range(&self, start: f64, end: f64) -> Option<(f32, f32)> {
        let rate = f64::from(self.sample_rate) / PEAK_BLOCK as f64;
        let first = (start * rate).floor().max(0.0) as usize;
        // At least one block, so zoomed-in columns still show something.
        let last = ((end * rate).ceil() as usize)
            .max(first + 1)
            .min(self.len());
        if first >= last {
            return None;
        }
        let lo = self.min[first..last]
            .iter()
            .copied()
            .fold(f32::INFINITY, f32::min);
        let hi = self.max[first..last]
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        Some((lo, hi))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_max_per_block_over_both_channels() {
        // Block 0: a ramp on the left, a spike on the right.
        // Block 1: constant, and only 10 frames long (partial block).
        let n = PEAK_BLOCK + 10;
        let mut left = vec![0.0; n];
        let mut right = vec![0.0; n];
        for (i, s) in left.iter_mut().take(PEAK_BLOCK).enumerate() {
            *s = i as f32 / PEAK_BLOCK as f32 - 0.5;
        }
        right[17] = 0.9;
        for i in PEAK_BLOCK..n {
            left[i] = 0.25;
            right[i] = -0.25;
        }
        let p = PeakOverview::build(&DecodedAudio::new(48_000, left, right));
        assert_eq!(p.len(), 2);
        assert_eq!(p.min[0], -0.5);
        assert_eq!(p.max[0], 0.9);
        assert_eq!((p.min[1], p.max[1]), (-0.25, 0.25));
    }

    #[test]
    fn empty_audio_has_no_blocks() {
        let p = PeakOverview::build(&DecodedAudio::new(44_100, vec![], vec![]));
        assert!(p.is_empty());
        assert_eq!(p.range(0.0, 1.0), None);
    }

    #[test]
    fn range_covers_the_requested_seconds() {
        // 1 s at 25.6 kHz = 100 blocks; block i holds the value i/100.
        let rate = (PEAK_BLOCK * 100) as u32;
        let samples: Vec<f32> = (0..rate as usize)
            .map(|i| (i / PEAK_BLOCK) as f32 / 100.0)
            .collect();
        let p = PeakOverview::build(&DecodedAudio::new(rate, samples.clone(), samples));
        assert_eq!(p.range(0.0, 0.095), Some((0.0, 0.09)));
        assert_eq!(p.range(0.5, 0.595), Some((0.5, 0.59)));
        // A tiny range still returns its block.
        assert_eq!(p.range(0.505, 0.5051), Some((0.5, 0.5)));
        // Past the end and before the start.
        assert_eq!(p.range(2.0, 3.0), None);
        assert_eq!(p.range(-1.0, 0.01), Some((0.0, 0.0)));
    }
}
