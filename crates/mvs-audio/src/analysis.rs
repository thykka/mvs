//! Frame-exact audio analysis (`features/audio.md` → Analysis).
//!
//! Analysis for frame `n` uses a [`FFT_SIZE`]-sample window of the mono mix,
//! centered on audio time `t_n - padding.head` and zero-padded past either end
//! of the audio. Everything here is a pure function of the samples and the
//! [`AnalysisParams`], so preview and export get bit-identical results.
//!
//! - [`AnalysisTrack`] holds the stored per-frame [`FrameFeatures`]
//!   (`spectrum`, `rms`, `bass`, `mid`, `treble`). [`AnalysisJob`] computes
//!   it on background threads.
//! - [`Analyzer`] computes a single frame, plus the on-demand data that isn't
//!   stored: [`Analyzer::waveform`], [`Analyzer::spectrum_raw`] and [`band`].
//!
//! Analysis is stateless: smoothing over time belongs to the modulation chain
//! or the script.
//!
//! ## Levels
//!
//! FFT magnitudes are normalized so a full-scale sine reads 1.0 (0 dB) at its
//! bin. A band's level is the power sum of the bins whose center frequency
//! lies in `[lo, hi)`, divided by the Hann window's noise bandwidth (1.5 bins)
//! so a full-scale sine inside the band still reads 0 dB. A band too narrow to
//! hold a bin center (the low end of the log spectrum) reads the magnitude
//! interpolated linearly at its geometric center frequency.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use mvs_core::modulation::{AudioFeature, AudioFeatures};
use mvs_core::project::{Analysis as Crossovers, Project};
use mvs_core::time::{frame_count, frame_time};
use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

use crate::{AudioError, DecodedAudio};

/// FFT window length in samples.
pub const FFT_SIZE: usize = 2048;
/// Linear-magnitude bins in [`Analyzer::spectrum_raw`] (the Nyquist bin is dropped).
pub const RAW_BINS: usize = FFT_SIZE / 2;
/// Log-spaced bands in [`FrameFeatures::spectrum`].
pub const SPECTRUM_BANDS: usize = 128;
/// Mono samples in [`Analyzer::waveform`].
pub const WAVEFORM_LEN: usize = 1024;
/// Lowest and highest frequency of the log spectrum and the outer bands.
pub const MIN_HZ: f64 = 20.0;
pub const MAX_HZ: f64 = 20_000.0;
/// Spectrum and band levels map −80…0 dB to 0…1.
pub const SPECTRUM_FLOOR_DB: f32 = -80.0;
/// RMS maps −60…0 dBFS to 0…1.
pub const RMS_FLOOR_DB: f32 = -60.0;

/// Equivalent noise bandwidth of the Hann window, in bins.
const HANN_ENBW: f64 = 1.5;

/// The stored analysis of one frame. All values are 0…1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameFeatures {
    pub spectrum: [f32; SPECTRUM_BANDS],
    pub rms: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
}

impl Default for FrameFeatures {
    fn default() -> Self {
        Self {
            spectrum: [0.0; SPECTRUM_BANDS],
            rms: 0.0,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
        }
    }
}

impl FrameFeatures {
    /// Appends the exact bits of every value, for determinism hashing.
    pub fn write_bytes(&self, out: &mut Vec<u8>) {
        for v in self
            .spectrum
            .iter()
            .chain([&self.rms, &self.bass, &self.mid, &self.treble])
        {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// What an analysis track depends on besides the samples. When any of it
/// changes, the track is recomputed.
#[derive(Clone, Debug, PartialEq)]
pub struct AnalysisParams {
    pub fps: u32,
    /// Head padding in seconds: frame `n` analyzes audio time `n / fps - head`.
    pub head: f64,
    /// Number of frames in the project.
    pub frames: u64,
    pub crossovers: Crossovers,
}

impl AnalysisParams {
    /// The parameters for `project` with audio `audio_len` seconds long.
    pub fn for_project(project: &Project, audio_len: f64) -> Self {
        let fps = project.output.fps;
        Self {
            fps,
            head: project.padding.head,
            frames: frame_count(project.duration(audio_len), fps),
            crossovers: project.analysis.clone(),
        }
    }

    /// The sample the window of frame `n` is centered on. Negative or past the
    /// end during padding.
    pub fn center_sample(&self, n: u64, sample_rate: u32) -> i64 {
        let t = frame_time(n, self.fps) - self.head;
        (t * f64::from(sample_rate)).round() as i64
    }
}

/// Which bins make up a band at a given sample rate.
#[derive(Clone, Copy, Debug, PartialEq)]
enum BandBins {
    /// Power sum over bins `start..end`.
    Sum { start: usize, end: usize },
    /// No bin center in the band: magnitude interpolated between bins `i`
    /// and `i + 1`.
    Interp { i: usize, frac: f32 },
    /// Entirely above the highest bin.
    Empty,
}

impl BandBins {
    fn new(lo_hz: f64, hi_hz: f64, sample_rate: u32) -> Self {
        let bin_hz = f64::from(sample_rate) / FFT_SIZE as f64;
        let lo = lo_hz.max(0.0);
        let hi = hi_hz.max(lo);
        // Bin k is in the band when lo <= k * bin_hz < hi.
        let start = ((lo / bin_hz).ceil() as usize).min(RAW_BINS);
        let end = ((hi / bin_hz).ceil() as usize).min(RAW_BINS);
        if start < end {
            return Self::Sum { start, end };
        }
        let x = (lo * hi).sqrt() / bin_hz;
        let i = x.floor() as usize;
        if i + 1 < RAW_BINS {
            Self::Interp {
                i,
                frac: (x - i as f64) as f32,
            }
        } else {
            Self::Empty
        }
    }

    /// Linear level (1.0 = full-scale sine) from [`Analyzer::spectrum_raw`] magnitudes.
    fn level(self, mags: &[f32]) -> f32 {
        match self {
            Self::Sum { start, end } => {
                let power: f64 = mags[start..end]
                    .iter()
                    .map(|&m| f64::from(m) * f64::from(m))
                    .sum();
                (power / HANN_ENBW).sqrt() as f32
            }
            Self::Interp { i, frac } => mags[i] + (mags[i + 1] - mags[i]) * frac,
            Self::Empty => 0.0,
        }
    }
}

/// Maps a linear level to 0…1 over `floor_db`…0 dB. Zero maps to 0.
pub fn level_to_unit(level: f32, floor_db: f32) -> f32 {
    if level <= 0.0 {
        return 0.0;
    }
    let db = 20.0 * level.log10();
    ((db - floor_db) / -floor_db).clamp(0.0, 1.0)
}

/// Level of the band `lo_hz…hi_hz`, mapped like the spectrum, from the
/// magnitudes [`Analyzer::spectrum_raw`] returns.
pub fn band(spectrum_raw: &[f32], sample_rate: u32, lo_hz: f64, hi_hz: f64) -> f32 {
    assert_eq!(spectrum_raw.len(), RAW_BINS, "expects spectrum_raw output");
    let level = BandBins::new(lo_hz, hi_hz, sample_rate).level(spectrum_raw);
    level_to_unit(level, SPECTRUM_FLOOR_DB)
}

/// Lower edge of log spectrum band `i` (`i == SPECTRUM_BANDS` gives the top edge).
pub fn spectrum_band_edge(i: usize) -> f64 {
    MIN_HZ * (MAX_HZ / MIN_HZ).powf(i as f64 / SPECTRUM_BANDS as f64)
}

/// Computes the analysis of single frames. Holds the FFT plan and scratch
/// buffers, so reuse one per thread.
pub struct Analyzer {
    sample_rate: u32,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// Hann-windowed input, overwritten by the FFT.
    input: Vec<f32>,
    output: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    mono: Vec<f32>,
    mags: Vec<f32>,
    spectrum_bands: Vec<BandBins>,
}

impl Analyzer {
    pub fn new(sample_rate: u32) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        Self::with_fft(sample_rate, fft)
    }

    fn with_fft(sample_rate: u32, fft: Arc<dyn RealToComplex<f32>>) -> Self {
        // Periodic Hann window.
        let window = (0..FFT_SIZE)
            .map(|i| {
                let x = std::f64::consts::TAU * i as f64 / FFT_SIZE as f64;
                (0.5 - 0.5 * x.cos()) as f32
            })
            .collect();
        let spectrum_bands = (0..SPECTRUM_BANDS)
            .map(|i| {
                BandBins::new(
                    spectrum_band_edge(i),
                    spectrum_band_edge(i + 1),
                    sample_rate,
                )
            })
            .collect();
        Self {
            sample_rate,
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            window,
            mono: vec![0.0; FFT_SIZE],
            mags: vec![0.0; RAW_BINS],
            spectrum_bands,
        }
    }

    /// The stored features of frame `n`. [`AnalysisTrack`] calls exactly this.
    pub fn features(
        &mut self,
        audio: &DecodedAudio,
        params: &AnalysisParams,
        n: u64,
    ) -> FrameFeatures {
        self.check_rate(audio);
        let center = params.center_sample(n, self.sample_rate);
        fill_mono(audio, center - (FFT_SIZE / 2) as i64, &mut self.mono);

        let power: f64 = self.mono.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
        let rms = (power / FFT_SIZE as f64).sqrt() as f32;

        self.transform();
        let mut spectrum = [0.0; SPECTRUM_BANDS];
        for (out, bins) in spectrum.iter_mut().zip(&self.spectrum_bands) {
            *out = level_to_unit(bins.level(&self.mags), SPECTRUM_FLOOR_DB);
        }
        let c = &params.crossovers;
        let rate = self.sample_rate;
        FrameFeatures {
            spectrum,
            rms: level_to_unit(rms, RMS_FLOOR_DB),
            bass: band(&self.mags, rate, MIN_HZ, c.bass_mid_hz),
            mid: band(&self.mags, rate, c.bass_mid_hz, c.mid_treble_hz),
            treble: band(&self.mags, rate, c.mid_treble_hz, MAX_HZ),
        }
    }

    /// [`RAW_BINS`] linear FFT magnitudes for frame `n` (bin `k` is at
    /// `k * sample_rate / FFT_SIZE` Hz; a full-scale sine reads 1.0).
    pub fn spectrum_raw(
        &mut self,
        audio: &DecodedAudio,
        params: &AnalysisParams,
        n: u64,
    ) -> &[f32] {
        self.check_rate(audio);
        let center = params.center_sample(n, self.sample_rate);
        fill_mono(audio, center - (FFT_SIZE / 2) as i64, &mut self.mono);
        self.transform();
        &self.mags
    }

    /// [`WAVEFORM_LEN`] mono samples centered on frame `n`.
    pub fn waveform(&self, audio: &DecodedAudio, params: &AnalysisParams, n: u64) -> Vec<f32> {
        let center = params.center_sample(n, audio.sample_rate);
        let mut out = vec![0.0; WAVEFORM_LEN];
        fill_mono(audio, center - (WAVEFORM_LEN / 2) as i64, &mut out);
        out
    }

    /// The sample rate this analyzer was built for.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn check_rate(&self, audio: &DecodedAudio) {
        assert_eq!(
            audio.sample_rate, self.sample_rate,
            "analyzer built for another sample rate"
        );
    }

    /// Windows `self.mono`, runs the FFT and fills `self.mags`.
    fn transform(&mut self) {
        for ((dst, &s), &w) in self.input.iter_mut().zip(&self.mono).zip(&self.window) {
            *dst = s * w;
        }
        // Lengths come from the plan, so this can't fail.
        let result =
            self.fft
                .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch);
        debug_assert!(result.is_ok());
        // Hann's coherent gain is 0.5, and a real sine splits its amplitude
        // over ± frequencies, so a full-scale sine peaks at FFT_SIZE / 4.
        let norm = 4.0 / FFT_SIZE as f32;
        for (m, c) in self.mags.iter_mut().zip(&self.output) {
            *m = c.norm() * norm;
        }
    }
}

/// Fills `out` with the mono mix starting at sample `start`, zero outside the audio.
fn fill_mono(audio: &DecodedAudio, start: i64, out: &mut [f32]) {
    let frames = audio.frames() as i64;
    for (i, dst) in out.iter_mut().enumerate() {
        let s = start + i as i64;
        *dst = if (0..frames).contains(&s) {
            let s = s as usize;
            0.5 * (audio.left[s] + audio.right[s])
        } else {
            0.0
        };
    }
}

/// The stored analysis of every frame of a project.
#[derive(Clone, Debug, PartialEq)]
pub struct AnalysisTrack {
    pub params: AnalysisParams,
    pub frames: Vec<FrameFeatures>,
}

impl AnalysisTrack {
    /// Computes every frame on `threads` threads (at least one). The result
    /// doesn't depend on the thread count. Returns `None` when `cancel` is set.
    pub fn compute(
        audio: &DecodedAudio,
        params: &AnalysisParams,
        threads: usize,
        cancel: &AtomicBool,
        done: &AtomicU64,
    ) -> Option<Self> {
        let total = usize::try_from(params.frames).expect("frame count fits in memory");
        let mut frames = vec![FrameFeatures::default(); total];
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT_SIZE);
        let chunk = total.div_ceil(threads.max(1)).max(1);
        thread::scope(|s| {
            for (c, out) in frames.chunks_mut(chunk).enumerate() {
                let fft = fft.clone();
                s.spawn(move || {
                    let mut analyzer = Analyzer::with_fft(audio.sample_rate, fft);
                    let first = c * chunk;
                    for (i, f) in out.iter_mut().enumerate() {
                        if i % 256 == 0 && cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        *f = analyzer.features(audio, params, (first + i) as u64);
                        done.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
        });
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        Some(Self {
            params: params.clone(),
            frames,
        })
    }

    /// Features of frame `n`, or silence past the end.
    pub fn get(&self, n: u64) -> FrameFeatures {
        usize::try_from(n)
            .ok()
            .and_then(|n| self.frames.get(n))
            .copied()
            .unwrap_or_default()
    }
}

impl AudioFeatures for AnalysisTrack {
    fn feature(&self, n: u64, feature: &AudioFeature) -> f64 {
        let f = self.get(n);
        f64::from(match *feature {
            AudioFeature::Rms => f.rms,
            AudioFeature::Bass => f.bass,
            AudioFeature::Mid => f.mid,
            AudioFeature::Treble => f.treble,
            AudioFeature::Band { lo_hz, hi_hz } => spectrum_mean(&f.spectrum, lo_hz, hi_hz),
        })
    }
}

/// The mean of the log-spectrum bands that overlap `lo_hz…hi_hz`; 0 when
/// none does.
pub fn spectrum_mean(spectrum: &[f32; SPECTRUM_BANDS], lo_hz: f64, hi_hz: f64) -> f32 {
    let (sum, count) = (0..SPECTRUM_BANDS)
        .filter(|&i| spectrum_band_edge(i) < hi_hz && spectrum_band_edge(i + 1) > lo_hz)
        .fold((0.0, 0), |(s, c), i| (s + spectrum[i], c + 1));
    if count == 0 { 0.0 } else { sum / count as f32 }
}

/// An analysis running on background threads. Poll it from the UI. Dropping
/// the job cancels it. Start a new job whenever the audio or the
/// [`AnalysisParams`] change.
pub struct AnalysisJob {
    params: AnalysisParams,
    done: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Option<AnalysisTrack>>,
}

impl AnalysisJob {
    pub fn spawn(audio: Arc<DecodedAudio>, params: AnalysisParams) -> Self {
        let done = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (d, c, p) = (done.clone(), cancel.clone(), params.clone());
        thread::spawn(move || {
            let threads = thread::available_parallelism().map_or(1, |n| n.get());
            let track = AnalysisTrack::compute(&audio, &p, threads, &c, &d);
            // The receiver is gone if the job was dropped; nothing to do.
            let _ = tx.send(track);
        });
        Self {
            params,
            done,
            cancel,
            rx,
        }
    }

    /// The parameters this job computes for.
    pub fn params(&self) -> &AnalysisParams {
        &self.params
    }

    /// Fraction done so far, 0…1.
    pub fn progress(&self) -> f32 {
        let done = self.done.load(Ordering::Relaxed);
        if self.params.frames == 0 {
            1.0
        } else {
            (done as f64 / self.params.frames as f64).min(1.0) as f32
        }
    }

    /// The track, once it's finished.
    pub fn poll(&self) -> Option<Result<AnalysisTrack, AudioError>> {
        match self.rx.try_recv() {
            Ok(Some(track)) => Some(Ok(track)),
            Ok(None) => Some(Err(AudioError::new("analysis cancelled"))),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(AudioError::new("the analysis thread stopped")))
            }
        }
    }
}

impl Drop for AnalysisJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn params(frames: u64) -> AnalysisParams {
        AnalysisParams {
            fps: 30,
            head: 0.0,
            frames,
            crossovers: Crossovers::default(),
        }
    }

    fn mono(samples: Vec<f32>) -> DecodedAudio {
        DecodedAudio::new(RATE, samples.clone(), samples)
    }

    fn sine(hz: f64, amp: f32, secs: f64) -> DecodedAudio {
        let n = (secs * f64::from(RATE)) as usize;
        mono(
            (0..n)
                .map(|i| {
                    amp * (std::f64::consts::TAU * hz * i as f64 / f64::from(RATE)).sin() as f32
                })
                .collect(),
        )
    }

    fn features_at(audio: &DecodedAudio, n: u64) -> FrameFeatures {
        Analyzer::new(audio.sample_rate).features(audio, &params(n + 1), n)
    }

    #[test]
    fn low_sine_reads_bass_not_treble() {
        let f = features_at(&sine(100.0, 1.0, 1.0), 15);
        assert!(f.bass > 0.95, "bass {}", f.bass);
        assert!(f.treble < 0.05, "treble {}", f.treble);
        assert!(f.mid < 0.5, "mid {}", f.mid);
    }

    #[test]
    fn sine_lands_in_its_log_band() {
        let hz = 1000.0;
        let f = features_at(&sine(hz, 1.0, 1.0), 15);
        let band = (0..SPECTRUM_BANDS)
            .find(|&i| spectrum_band_edge(i) <= hz && hz < spectrum_band_edge(i + 1))
            .unwrap();
        let loudest = (0..SPECTRUM_BANDS)
            .max_by(|&a, &b| f.spectrum[a].total_cmp(&f.spectrum[b]))
            .unwrap();
        assert!(
            loudest.abs_diff(band) <= 1,
            "loudest {loudest}, expected {band}"
        );
        assert!(f.spectrum[loudest] > 0.95);
        assert!(f.spectrum[band + 20] < 0.2, "far bands stay low");
        assert!(f.mid > 0.95 && f.bass < 0.2 && f.treble < 0.2);
    }

    #[test]
    fn full_scale_sine_peaks_at_one_in_spectrum_raw() {
        // Exactly on bin 40.
        let hz = 40.0 * f64::from(RATE) / FFT_SIZE as f64;
        let audio = sine(hz, 1.0, 1.0);
        let raw = Analyzer::new(RATE)
            .spectrum_raw(&audio, &params(16), 15)
            .to_vec();
        assert_eq!(raw.len(), RAW_BINS);
        assert!((raw[40] - 1.0).abs() < 1e-3, "bin 40 is {}", raw[40]);
        assert!(band(&raw, RATE, 900.0, 1000.0) > 0.99);
        assert!(band(&raw, RATE, 5000.0, 6000.0) < 0.1);
    }

    #[test]
    fn silence_reads_zero_everywhere() {
        let f = features_at(&mono(vec![0.0; RATE as usize]), 15);
        assert_eq!(f, FrameFeatures::default());
    }

    #[test]
    fn full_scale_square_has_unit_rms() {
        let samples = (0..RATE as usize)
            .map(|i| if (i / 50) % 2 == 0 { 1.0 } else { -1.0 })
            .collect();
        let f = features_at(&mono(samples), 15);
        assert!((f.rms - 1.0).abs() < 1e-6, "rms {}", f.rms);
    }

    #[test]
    fn windows_are_centered_and_zero_padded() {
        // A single click at sample 4800 (0.1 s).
        let mut samples = vec![0.0; RATE as usize];
        samples[4800] = 1.0;
        let audio = mono(samples);
        let p = params(30);
        let analyzer = Analyzer::new(RATE);
        let wave = analyzer.waveform(&audio, &p, 3);
        assert_eq!(wave.len(), WAVEFORM_LEN);
        assert_eq!(wave[WAVEFORM_LEN / 2], 1.0, "frame 3 is centered on 0.1 s");

        // With 0.1 s of head padding, frame 3 is audio time 0: the window's
        // first half is zero padding.
        let padded = AnalysisParams { head: 0.1, ..p };
        assert_eq!(padded.center_sample(3, RATE), 0);
        let ramp = mono((1..=10).map(|i| i as f32).collect());
        let wave = analyzer.waveform(&ramp, &padded, 3);
        assert!(wave[..WAVEFORM_LEN / 2].iter().all(|&s| s == 0.0));
        assert_eq!(wave[WAVEFORM_LEN / 2..][..3], [1.0, 2.0, 3.0]);

        // The mono mix averages the channels, so opposite channels cancel.
        let right = ramp.left.iter().map(|s| -s).collect();
        let cancel = DecodedAudio::new(RATE, ramp.left, right);
        let wave = analyzer.waveform(&cancel, &padded, 3);
        assert!(wave.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn crossovers_move_energy_between_bands() {
        let audio = sine(1000.0, 1.0, 1.0);
        let mut p = params(16);
        let mut analyzer = Analyzer::new(RATE);
        assert!(analyzer.features(&audio, &p, 15).mid > 0.95);
        p.crossovers.bass_mid_hz = 2000.0;
        p.crossovers.mid_treble_hz = 8000.0;
        let f = analyzer.features(&audio, &p, 15);
        assert!(f.bass > 0.95 && f.mid < 0.2, "{f:?}");
    }

    #[test]
    fn tiny_bands_interpolate_instead_of_reading_zero() {
        let f = features_at(&sine(25.0, 1.0, 1.0), 15);
        assert!(f.spectrum[3] > 0.5, "{:?}", &f.spectrum[..8]);
    }

    #[test]
    fn cancel_stops_the_track() {
        let audio = mono(vec![0.0; 100]);
        let track = AnalysisTrack::compute(
            &audio,
            &params(1000),
            2,
            &AtomicBool::new(true),
            &AtomicU64::new(0),
        );
        assert!(track.is_none());
    }

    #[test]
    fn params_follow_the_project() {
        let mut project = Project::default();
        project.padding.head = 1.0;
        project.padding.tail = 0.5;
        let p = AnalysisParams::for_project(&project, 2.0);
        assert_eq!((p.fps, p.head, p.frames), (30, 1.0, 105));
    }

    #[test]
    fn band_feature_is_the_mean_of_overlapping_log_bands() {
        let mut spectrum = [0.0; SPECTRUM_BANDS];
        spectrum[10] = 0.6;
        spectrum[11] = 0.2;
        // Exactly bands 10 and 11.
        let (lo, hi) = (spectrum_band_edge(10), spectrum_band_edge(12));
        assert!((spectrum_mean(&spectrum, lo, hi) - 0.4).abs() < 1e-6);
        // A range inside band 10 overlaps only it.
        let mid = (spectrum_band_edge(10) + spectrum_band_edge(11)) / 2.0;
        assert_eq!(spectrum_mean(&spectrum, mid, mid + 0.01), 0.6);
        assert_eq!(spectrum_mean(&spectrum, 30_000.0, 40_000.0), 0.0);

        let track = AnalysisTrack {
            params: params(1),
            frames: vec![FrameFeatures {
                spectrum,
                bass: 0.25,
                ..FrameFeatures::default()
            }],
        };
        assert_eq!(track.feature(0, &AudioFeature::Bass), 0.25);
        let band = AudioFeature::Band {
            lo_hz: lo,
            hi_hz: hi,
        };
        assert!((track.feature(0, &band) - 0.4).abs() < 1e-6);
        assert_eq!(
            track.feature(5, &AudioFeature::Bass),
            0.0,
            "silence past the end"
        );
    }
}
