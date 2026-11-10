//! [`AudioData`]: everything a render reads of the song, shareable across
//! threads. Modulation reads the stored features through
//! [`AudioFeatures`]; script workers also compute the on-demand data
//! (waveform, raw spectrum, bands) from the samples
//! (`features/script-runtime.md` → Globals).

use std::sync::Arc;

use mvs_core::modulation::{AudioFeature, AudioFeatures};

use crate::DecodedAudio;
use crate::analysis::{AnalysisTrack, Analyzer, FrameFeatures, RAW_BINS, WAVEFORM_LEN, band};

/// The analysis track and the decoded samples. Either may be missing (no
/// song, or still decoding or analyzing); everything then reads silence.
/// Cheap to clone.
#[derive(Clone, Debug, Default)]
pub struct AudioData {
    pub track: Option<Arc<AnalysisTrack>>,
    pub decoded: Option<Arc<DecodedAudio>>,
}

impl AudioData {
    /// No audio: every feature reads 0.
    pub fn silent() -> Self {
        Self::default()
    }

    /// The stored features of frame `n`.
    pub fn levels(&self, n: u64) -> FrameFeatures {
        self.track.as_ref().map(|t| t.get(n)).unwrap_or_default()
    }

    /// The track and samples, when both are there and agree.
    fn source(&self) -> Option<(&AnalysisTrack, &DecodedAudio)> {
        let (track, decoded) = (self.track.as_deref()?, self.decoded.as_deref()?);
        Some((track, decoded))
    }

    /// [`WAVEFORM_LEN`] mono samples centered on frame `n`.
    pub fn waveform(&self, n: u64) -> Vec<f32> {
        match self.source() {
            Some((track, decoded)) => {
                let analyzer = Analyzer::new(decoded.sample_rate);
                analyzer.waveform(decoded, &track.params, n)
            }
            None => vec![0.0; WAVEFORM_LEN],
        }
    }

    /// [`RAW_BINS`] linear FFT magnitudes for frame `n`. `analyzer` is the
    /// caller's reusable one (created on first use).
    pub fn spectrum_raw(&self, analyzer: &mut Option<Analyzer>, n: u64) -> Vec<f32> {
        let Some((track, decoded)) = self.source() else {
            return vec![0.0; RAW_BINS];
        };
        let a = match analyzer {
            Some(a) if a.sample_rate() == decoded.sample_rate => a,
            _ => analyzer.insert(Analyzer::new(decoded.sample_rate)),
        };
        a.spectrum_raw(decoded, &track.params, n).to_vec()
    }

    /// The sample rate of the raw spectrum's bins; `None` without samples.
    pub fn sample_rate(&self) -> Option<u32> {
        self.source().map(|(_, d)| d.sample_rate)
    }

    /// The level of `lo_hz…hi_hz` in a raw spectrum from
    /// [`AudioData::spectrum_raw`], mapped to 0…1 like the spectrum.
    pub fn band(&self, spectrum_raw: &[f32], lo_hz: f64, hi_hz: f64) -> f32 {
        match self.sample_rate() {
            Some(rate) if spectrum_raw.len() == RAW_BINS && lo_hz < hi_hz => {
                band(spectrum_raw, rate, lo_hz, hi_hz)
            }
            _ => 0.0,
        }
    }
}

impl AudioFeatures for AudioData {
    fn feature(&self, n: u64, feature: &AudioFeature) -> f64 {
        match &self.track {
            Some(track) => track.feature(n, feature),
            None => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{AnalysisParams, SPECTRUM_BANDS};
    use mvs_core::project::Project;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    fn sine_data() -> AudioData {
        let rate = 48_000;
        let samples: Vec<f32> = (0..rate)
            .map(|i| (std::f64::consts::TAU * 1000.0 * i as f64 / f64::from(rate)).sin() as f32)
            .collect();
        let decoded = DecodedAudio::new(rate, samples.clone(), samples);
        let params = AnalysisParams::for_project(&Project::default(), decoded.duration());
        let track = AnalysisTrack::compute(
            &decoded,
            &params,
            1,
            &AtomicBool::new(false),
            &AtomicU64::new(0),
        )
        .unwrap();
        AudioData {
            track: Some(Arc::new(track)),
            decoded: Some(Arc::new(decoded)),
        }
    }

    #[test]
    fn silence_without_audio() {
        let a = AudioData::silent();
        assert_eq!(a.levels(3), FrameFeatures::default());
        assert_eq!(a.waveform(3), vec![0.0; WAVEFORM_LEN]);
        let raw = a.spectrum_raw(&mut None, 3);
        assert_eq!(raw, vec![0.0; RAW_BINS]);
        assert_eq!(a.band(&raw, 20.0, 200.0), 0.0);
        assert_eq!(a.feature(3, &AudioFeature::Bass), 0.0);
        assert_eq!(a.levels(0).spectrum.len(), SPECTRUM_BANDS);
    }

    #[test]
    fn a_sine_shows_in_its_band_only() {
        let a = sine_data();
        let mut analyzer = None;
        let raw = a.spectrum_raw(&mut analyzer, 15);
        assert!(a.band(&raw, 900.0, 1100.0) > 0.95);
        assert!(a.band(&raw, 50.0, 200.0) < 0.5);
        assert!(a.waveform(15).iter().any(|&s| s.abs() > 0.9));
        assert!(a.levels(15).rms > 0.9);
    }
}
