//! Decoding a whole MP3 or FLAC file into memory with symphonia, on a
//! background thread with progress (`features/audio.md` → Decoding).
//!
//! symphonia 0.6 always applies gapless trimming: MP3 encoder delay and
//! padding are removed by the decoder from each packet's trim fields.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::peaks::PeakOverview;
use crate::{AudioError, DecodedAudio};

/// Gain for center and surround channels in a downmix (−3 dB).
const SIDE_GAIN: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Turns any channel layout into stereo.
///
/// - 1 channel is copied to both sides.
/// - 2 channels pass through.
/// - More channels are taken in symphonia's canonical order (front left,
///   front right, front center, LFE, then left/right pairs): the center goes to
///   both sides at −3 dB, the LFE is dropped, and the remaining channels
///   alternate left and right at −3 dB. Each side is then normalized by its
///   total gain so a full-scale input stays within ±1.
pub fn downmix_to_stereo(planes: Vec<Vec<f32>>) -> (Vec<f32>, Vec<f32>) {
    let mut planes = planes;
    match planes.len() {
        0 => (Vec::new(), Vec::new()),
        1 => {
            let mono = planes.pop().unwrap_or_default();
            (mono.clone(), mono)
        }
        2 => {
            let right = planes.pop().unwrap_or_default();
            let left = planes.pop().unwrap_or_default();
            (left, right)
        }
        n => {
            // (left gain, right gain) per input channel.
            let gains: Vec<(f32, f32)> = (0..n)
                .map(|ch| match ch {
                    0 => (1.0, 0.0),
                    1 => (0.0, 1.0),
                    2 => (SIDE_GAIN, SIDE_GAIN),
                    3 => (0.0, 0.0),
                    c if c % 2 == 0 => (SIDE_GAIN, 0.0),
                    _ => (0.0, SIDE_GAIN),
                })
                .collect();
            let norm_l = 1.0 / gains.iter().map(|g| g.0).sum::<f32>();
            let norm_r = 1.0 / gains.iter().map(|g| g.1).sum::<f32>();
            let frames = planes.iter().map(Vec::len).min().unwrap_or(0);
            let mut left = vec![0.0; frames];
            let mut right = vec![0.0; frames];
            for (plane, &(gl, gr)) in planes.iter().zip(&gains) {
                for i in 0..frames {
                    left[i] += plane[i] * gl;
                    right[i] += plane[i] * gr;
                }
            }
            left.iter_mut().for_each(|s| *s *= norm_l);
            right.iter_mut().for_each(|s| *s *= norm_r);
            (left, right)
        }
    }
}

/// Decodes the whole file. `progress` gets the fraction done (0…1) now and
/// then, when the file states its length. Returns early with an error when
/// `cancel` is set.
pub fn decode_file(
    path: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(f32),
) -> Result<DecodedAudio, AudioError> {
    let fail = |what: &str, e: &dyn std::fmt::Display| {
        AudioError::new(format!("{}: {what}: {e}", path.display()))
    };
    let file = File::open(path).map_err(|e| fail("can't open", &e))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| fail("unsupported format", &e))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| fail("no audio track", &"none found"))?;
    let track_id = track.id;
    let total_frames = track.num_frames;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| fail("no audio codec parameters", &"missing"))?
        .clone();
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(|e| fail("unsupported codec", &e))?;

    let mut rate = params.sample_rate;
    let capacity = total_frames.unwrap_or(0) as usize;
    let mut planes: Vec<Vec<f32>> = Vec::new();
    let mut scratch: Vec<Vec<f32>> = Vec::new();
    let mut decoded: u64 = 0;
    let mut last_reported = 0.0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AudioError::new("decoding cancelled"));
        }
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(fail("read error", &e)),
        };
        if packet.track_id != track_id {
            continue;
        }
        let buf = match decoder.decode(&packet) {
            Ok(buf) => buf,
            // A corrupt packet is skipped, as players do.
            Err(SymError::DecodeError(_)) | Err(SymError::IoError(_)) => continue,
            Err(e) => return Err(fail("decode error", &e)),
        };
        rate = rate.or(Some(buf.spec().rate()));
        buf.copy_to_vecs_planar(&mut scratch);
        if planes.is_empty() {
            planes = (0..scratch.len())
                .map(|_| Vec::with_capacity(capacity))
                .collect();
        }
        if scratch.len() != planes.len() {
            return Err(fail("channel count changed mid-stream", &scratch.len()));
        }
        for (dst, src) in planes.iter_mut().zip(&scratch) {
            dst.extend_from_slice(src);
        }
        decoded += buf.frames() as u64;
        if let Some(total) = total_frames.filter(|&t| t > 0) {
            let f = (decoded as f64 / total as f64).min(1.0) as f32;
            if f - last_reported >= 0.01 {
                last_reported = f;
                progress(f);
            }
        }
    }
    progress(1.0);
    let rate = rate.ok_or_else(|| fail("unknown sample rate", &"missing"))?;
    if rate == 0 {
        return Err(fail("unknown sample rate", &0));
    }
    let channels = planes.len();
    let (left, right) = downmix_to_stereo(planes);
    Ok(DecodedAudio::new(rate, left, right).with_source_channels(channels))
}

/// Decoded audio with its peak overview, ready for playback and drawing.
#[derive(Clone, Debug)]
pub struct LoadedAudio {
    pub path: PathBuf,
    pub audio: Arc<DecodedAudio>,
    pub peaks: Arc<PeakOverview>,
}

/// A decode running on a background thread. Poll it from the UI.
/// Dropping the job cancels the decode.
pub struct DecodeJob {
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<LoadedAudio, AudioError>>,
}

impl DecodeJob {
    /// Starts decoding `path` and building its peak overview.
    pub fn spawn(path: PathBuf) -> Self {
        let progress = Arc::new(AtomicU32::new(0f32.to_bits()));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (p, c) = (progress.clone(), cancel.clone());
        thread::spawn(move || {
            let result =
                decode_file(&path, &c, |f| p.store(f.to_bits(), Ordering::Relaxed)).map(|audio| {
                    let peaks = PeakOverview::build(&audio);
                    LoadedAudio {
                        path,
                        audio: Arc::new(audio),
                        peaks: Arc::new(peaks),
                    }
                });
            // The receiver is gone if the job was dropped; nothing to do.
            let _ = tx.send(result);
        });
        Self {
            progress,
            cancel,
            rx,
        }
    }

    /// Fraction decoded so far, 0…1.
    pub fn progress(&self) -> f32 {
        f32::from_bits(self.progress.load(Ordering::Relaxed))
    }

    /// The result, once the decode has finished.
    pub fn poll(&self) -> Option<Result<LoadedAudio, AudioError>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(AudioError::new("the decoder thread stopped")))
            }
        }
    }
}

impl Drop for DecodeJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_is_copied_to_both_sides() {
        let (l, r) = downmix_to_stereo(vec![vec![0.1, -0.2]]);
        assert_eq!(l, vec![0.1, -0.2]);
        assert_eq!(r, l);
    }

    #[test]
    fn stereo_passes_through() {
        let (l, r) = downmix_to_stereo(vec![vec![0.1], vec![0.2]]);
        assert_eq!((l, r), (vec![0.1], vec![0.2]));
    }

    #[test]
    fn surround_downmix_keeps_sides_and_full_scale() {
        // 5.1: FL, FR, FC, LFE, RL, RR.
        let one = |v: f32| vec![v; 4];
        let (l, r) = downmix_to_stereo(vec![
            one(1.0),
            one(0.0),
            one(0.0),
            one(1.0),
            one(0.0),
            one(0.0),
        ]);
        assert!(l[0] > 0.4, "front left reaches the left side");
        assert_eq!(r[0], 0.0, "front left and LFE stay off the right side");

        // Every channel at full scale stays within ±1 after normalizing.
        let (l, r) = downmix_to_stereo(vec![one(1.0); 6]);
        assert!((l[0] - 1.0).abs() < 1e-6 && (r[0] - 1.0).abs() < 1e-6);

        // Center lands equally on both sides.
        let (l, r) = downmix_to_stereo(vec![one(0.0), one(0.0), one(1.0)]);
        assert!(l[0] > 0.0 && (l[0] - r[0]).abs() < 1e-7);
    }

    #[test]
    fn missing_file_is_an_error_naming_it() {
        let err = decode_file(
            Path::new("no/such/file.mp3"),
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap_err();
        assert!(err.0.contains("file.mp3"), "{err}");
    }
}
