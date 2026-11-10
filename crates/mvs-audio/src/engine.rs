//! The playback engine that runs inside the audio callback
//! (`features/audio.md` → Playback and clock). It's device-free: the cpal glue
//! in [`crate::output`] hands it output buffers and the device latency, so
//! everything here is unit tested by rendering into plain slices.
//!
//! - The position counts source frames on the project timeline (see
//!   [`crate::clock`]). Head and tail padding play as silence.
//! - When the device rate differs from the file's, a [`rubato`] FFT resampler
//!   converts on the fly. Its delay is skipped after every jump, so device
//!   frame `k` of a run always plays source position `start + k * src / dev`.
//! - Starts, seeks and snippets fade in over 5 ms. Anything that interrupts
//!   sound (pause, seek while playing, a new snippet) fades out over 5 ms
//!   first, so there are no clicks.
//! - A looping snippet ([`LoopBuf`]) repeats one stretch of audio until it's
//!   released. The UI thread builds it at the device rate with its seam
//!   crossfaded, so the callback only reads it round and round.
//!
//! The engine never allocates while rendering. Building it (and its
//! resampler) does, so that happens on the UI thread; see [`Source`].

use std::sync::Arc;

use rubato::audioadapter_buffers::direct::SequentialSliceOfVecs;
use rubato::{Fft, FixedSync, Resampler};

use crate::DecodedAudio;
use crate::clock::{audible_time, run_position, secs_to_device_frames, secs_to_frames};

/// Fade in/out length for starts, stops, seeks and snippets.
pub const FADE_SECS: f64 = 0.005;
/// Length of one scrub snippet.
pub const SNIPPET_SECS: f64 = 0.060;
/// Minimum time between the starts of two scrub snippets.
pub const SNIPPET_INTERVAL_SECS: f64 = 0.030;
/// Resampler input chunk, in source frames.
const RESAMPLE_CHUNK: usize = 1024;

/// A request from the UI thread, applied at the start of the next callback.
pub enum Command {
    /// Replaces the audio. Stops playback and rewinds to 0.
    Load(Box<Source>),
    /// Head and tail padding in seconds.
    SetPadding {
        head: f64,
        tail: f64,
    },
    Play,
    Pause,
    /// Moves the playhead to a project time.
    Seek(f64),
    /// Moves the playhead and, while paused, plays a short snippet there.
    Scrub(f64),
    /// Moves the playhead to `t` and, while paused, repeats `buf` until
    /// [`Command::StopLoop`]. While playing it acts as a seek.
    Loop {
        t: f64,
        buf: Box<LoopBuf>,
    },
    /// Fades out the looping snippet.
    StopLoop,
}

/// One stretch of audio at the device rate, made to repeat without a gap or
/// a click: its first few milliseconds are crossfaded (equal power) with the
/// audio just after its end, so the last frame leads straight into the first.
/// Built on the UI thread, because it allocates.
#[derive(Clone, Debug, PartialEq)]
pub struct LoopBuf {
    left: Vec<f32>,
    right: Vec<f32>,
}

impl LoopBuf {
    /// The `len` seconds of `audio` from audio time `start` (silence outside
    /// the audio), resampled to `device_rate` by linear interpolation, which
    /// is plenty for a preview loop a few milliseconds long. The crossfade is
    /// [`FADE_SECS`] long, or half the loop if that's shorter.
    pub fn new(audio: &DecodedAudio, start: f64, len: f64, device_rate: u32) -> Self {
        let n = secs_to_device_frames(len, device_rate) as usize;
        let xfade = (secs_to_device_frames(FADE_SECS, device_rate) as usize).min(n / 2);
        let step = f64::from(audio.sample_rate) / f64::from(device_rate);
        let first = start * f64::from(audio.sample_rate);
        let at = |ch: &[f32], i: usize| -> f32 {
            let pos = first + i as f64 * step;
            let i0 = pos.floor();
            let frac = (pos - i0) as f32;
            let get = |k: f64| {
                usize::try_from(k as i64)
                    .ok()
                    .and_then(|k| ch.get(k))
                    .copied()
                    .unwrap_or(0.0)
            };
            get(i0) * (1.0 - frac) + get(i0 + 1.0) * frac
        };
        let build = |ch: &[f32]| -> Vec<f32> {
            (0..n)
                .map(|i| {
                    if i < xfade {
                        let a = (i as f64 + 0.5) / xfade as f64 * std::f64::consts::FRAC_PI_2;
                        at(ch, i) * a.sin() as f32 + at(ch, n + i) * a.cos() as f32
                    } else {
                        at(ch, i)
                    }
                })
                .collect()
        };
        Self {
            left: build(&audio.left),
            right: build(&audio.right),
        }
    }

    /// Length in device frames.
    pub fn len(&self) -> usize {
        self.left.len()
    }

    pub fn is_empty(&self) -> bool {
        self.left.is_empty()
    }
}

/// Decoded audio plus the resampler that converts it to the device rate.
/// Built on the UI thread, because creating a resampler allocates.
pub struct Source {
    audio: Arc<DecodedAudio>,
    resampler: Option<Box<Fft<f32>>>,
    in_buf: Vec<Vec<f32>>,
    out_buf: Vec<Vec<f32>>,
}

impl Source {
    pub fn new(audio: Arc<DecodedAudio>, device_rate: u32) -> Self {
        let (resampler, in_buf, out_buf) = if audio.sample_rate == device_rate {
            (None, Vec::new(), Vec::new())
        } else {
            let r = Fft::<f32>::new(
                audio.sample_rate as usize,
                device_rate as usize,
                RESAMPLE_CHUNK,
                2,
                FixedSync::Input,
            )
            .unwrap_or_else(|e| panic!("resampler for a valid rate pair: {e}"));
            let ins = vec![vec![0.0; r.input_frames_max()]; 2];
            let outs = vec![vec![0.0; r.output_frames_max()]; 2];
            (Some(Box::new(r)), ins, outs)
        };
        Self {
            audio,
            resampler,
            in_buf,
            out_buf,
        }
    }

    pub fn audio(&self) -> &Arc<DecodedAudio> {
        &self.audio
    }
}

/// Reads source frames at a cursor, through the resampler if there is one.
struct Stream {
    src: Source,
    /// Timeline frame of audio sample 0 (the head padding).
    head: i64,
    /// Next timeline frame to read (before resampling).
    cursor: i64,
    out_len: usize,
    out_idx: usize,
    /// Resampler output frames still to drop after a reset (its delay).
    skip: usize,
}

impl Stream {
    fn new(src: Source) -> Self {
        Self {
            src,
            head: 0,
            cursor: 0,
            out_len: 0,
            out_idx: 0,
            skip: 0,
        }
    }

    fn reset(&mut self, pos: i64) {
        self.cursor = pos;
        self.out_len = 0;
        self.out_idx = 0;
        if let Some(r) = &mut self.src.resampler {
            r.reset();
            self.skip = r.output_delay();
        }
    }

    /// The source frame at timeline frame `pos`: silence outside the audio.
    fn read(audio: &DecodedAudio, head: i64, pos: i64) -> (f32, f32) {
        match usize::try_from(pos - head) {
            Ok(i) if i < audio.frames() => (audio.left[i], audio.right[i]),
            _ => (0.0, 0.0),
        }
    }

    fn next(&mut self) -> (f32, f32) {
        if self.src.resampler.is_none() {
            let s = Self::read(&self.src.audio, self.head, self.cursor);
            self.cursor += 1;
            return s;
        }
        loop {
            if self.out_idx < self.out_len {
                let i = self.out_idx;
                self.out_idx += 1;
                if self.skip > 0 {
                    self.skip -= 1;
                    continue;
                }
                return (self.src.out_buf[0][i], self.src.out_buf[1][i]);
            }
            self.refill();
        }
    }

    fn refill(&mut self) {
        let Source {
            audio,
            resampler: Some(r),
            in_buf,
            out_buf,
        } = &mut self.src
        else {
            return;
        };
        let n = r.input_frames_next();
        let [left, right] = &mut in_buf[..] else {
            return;
        };
        for (k, (l, rr)) in left.iter_mut().zip(right.iter_mut()).take(n).enumerate() {
            (*l, *rr) = Self::read(audio, self.head, self.cursor + k as i64);
        }
        self.cursor += n as i64;
        let out_frames = out_buf[0].len();
        let (Ok(input), Ok(mut output)) = (
            SequentialSliceOfVecs::new(&in_buf[..], 2, n),
            SequentialSliceOfVecs::new_mut(&mut out_buf[..], 2, out_frames),
        ) else {
            self.out_len = 0;
            return;
        };
        self.out_len = match r.process_into_buffer(&input, &mut output, None) {
            Ok((_, written)) => written,
            // Buffers are sized from the resampler itself, so this can't
            // happen; play silence rather than panic in the audio thread.
            Err(_) => {
                out_buf.iter_mut().for_each(|c| c.fill(0.0));
                n
            }
        };
        self.out_idx = 0;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    /// Silent.
    Idle,
    /// Playing the timeline; the position advances.
    Play,
    /// Playing a scrub snippet; the playhead stays put.
    Snippet { remaining: u32 },
    /// Repeating [`Engine::loop_buf`]; `idx` is the next frame to play.
    Loop { idx: usize },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Stop,
    Start {
        pos: i64,
        snippet: bool,
    },
    /// Starts repeating [`Engine::loop_next`].
    Loop,
}

/// The playback state machine. See the module docs.
pub struct Engine {
    device_rate: u32,
    stream: Option<Stream>,
    head_secs: f64,
    tail_secs: f64,
    /// Project length in timeline frames.
    total: i64,

    mode: Mode,
    /// Whether the user wants playback (false while a pause fades out).
    playing: bool,
    /// Where the current run started, and device frames emitted since.
    run_start: i64,
    emitted: u64,
    /// Project time the clock never reads below during the current run.
    floor: f64,
    /// The playhead while not playing.
    paused_pos: i64,

    /// Fade level in device frames, 0..=fade_len; the gain is level / fade_len.
    /// Integer, so fades end exactly on time.
    gain: u32,
    target: u32,
    fade_len: u32,
    pending: Option<Action>,

    snippet_len: u32,
    snippet_interval: u32,
    /// Device frames until the next snippet may start.
    cooldown: u32,
    queued_scrub: Option<i64>,
    /// The looping snippet sounding now, and the one waiting for it to fade
    /// out. Replacing one drops the old buffer in the callback, as
    /// [`Command::Load`] does with the audio.
    loop_buf: Option<Box<LoopBuf>>,
    loop_next: Option<Box<LoopBuf>>,

    /// Callback-to-playback latency of the current callback, in seconds.
    latency: f64,
    /// Time from the current position until it's heard.
    lag: f64,
}

impl Engine {
    pub fn new(device_rate: u32) -> Self {
        let fade = secs_to_device_frames(FADE_SECS, device_rate);
        Self {
            device_rate,
            stream: None,
            head_secs: 0.0,
            tail_secs: 0.0,
            total: 0,
            mode: Mode::Idle,
            playing: false,
            run_start: 0,
            emitted: 0,
            floor: 0.0,
            paused_pos: 0,
            gain: 0,
            target: 0,
            fade_len: fade,
            pending: None,
            snippet_len: secs_to_device_frames(SNIPPET_SECS, device_rate),
            snippet_interval: secs_to_device_frames(SNIPPET_INTERVAL_SECS, device_rate),
            cooldown: 0,
            queued_scrub: None,
            loop_buf: None,
            loop_next: None,
            latency: 0.0,
            lag: 0.0,
        }
    }

    pub fn device_rate(&self) -> u32 {
        self.device_rate
    }

    /// Whether playback is on (the user pressed play and it hasn't ended).
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// The audio clock in project seconds: the time being heard while
    /// playing, the playhead while paused.
    pub fn clock(&self) -> f64 {
        let Some(rate) = self.source_rate() else {
            return 0.0;
        };
        if self.playing && self.mode == Mode::Play {
            audible_time(self.position(), rate, self.lag, self.floor)
        } else {
            self.paused_pos as f64 / f64::from(rate)
        }
    }

    fn source_rate(&self) -> Option<u32> {
        self.stream.as_ref().map(|s| s.src.audio.sample_rate)
    }

    /// The next timeline frame to be written, while playing.
    fn position(&self) -> f64 {
        let rate = self.source_rate().unwrap_or(self.device_rate);
        run_position(self.run_start, self.emitted, rate, self.device_rate)
    }

    fn to_frames(&self, t: f64) -> i64 {
        let rate = self.source_rate().unwrap_or(self.device_rate);
        secs_to_frames(t, rate).clamp(0, self.total)
    }

    fn update_layout(&mut self) {
        let Some(stream) = &mut self.stream else {
            self.total = 0;
            return;
        };
        let rate = stream.src.audio.sample_rate;
        let head = secs_to_frames(self.head_secs, rate);
        stream.head = head;
        self.total = head + stream.src.audio.frames() as i64 + secs_to_frames(self.tail_secs, rate);
    }

    pub fn apply(&mut self, cmd: Command) {
        match cmd {
            Command::Load(src) => {
                self.stream = Some(Stream::new(*src));
                self.update_layout();
                self.mode = Mode::Idle;
                self.playing = false;
                self.pending = None;
                self.queued_scrub = None;
                self.loop_buf = None;
                self.loop_next = None;
                self.gain = 0;
                self.target = 0;
                self.paused_pos = 0;
            }
            Command::SetPadding { head, tail } => {
                // Keep the playhead at the same project time.
                let t = self.clock();
                self.head_secs = head.max(0.0);
                self.tail_secs = tail.max(0.0);
                self.update_layout();
                if let Some(s) = &mut self.stream {
                    s.reset(s.cursor);
                }
                self.paused_pos = self.to_frames(t);
                if self.playing {
                    let pos = self.paused_pos;
                    self.begin(pos, false);
                }
            }
            Command::Play => {
                if self.stream.is_some() && !self.playing && self.paused_pos < self.total {
                    self.playing = true;
                    let pos = self.paused_pos;
                    self.begin(pos, false);
                }
            }
            Command::Pause => {
                if self.playing {
                    let rate = self.source_rate().unwrap_or(self.device_rate);
                    // Resume where the listener was, not where we've written to.
                    let heard = self.position() - self.latency * f64::from(rate);
                    self.paused_pos = (heard.round() as i64).clamp(self.run_start, self.total);
                    self.playing = false;
                    self.queued_scrub = None;
                    self.stop();
                }
            }
            Command::Seek(t) => {
                let pos = self.to_frames(t);
                self.paused_pos = pos;
                if self.playing {
                    self.begin(pos, false);
                }
            }
            Command::Scrub(t) => {
                let pos = self.to_frames(t);
                self.paused_pos = pos;
                if self.playing {
                    self.begin(pos, false);
                } else if self.stream.is_some() {
                    self.queued_scrub = Some(pos);
                }
            }
            Command::Loop { t, buf } => {
                let pos = self.to_frames(t);
                self.paused_pos = pos;
                if self.playing {
                    self.begin(pos, false);
                } else if self.stream.is_some() && !buf.is_empty() {
                    self.queued_scrub = None;
                    self.loop_next = Some(buf);
                    if self.mode == Mode::Idle || self.gain == 0 {
                        self.run(Action::Loop);
                    } else {
                        self.target = 0;
                        self.pending = Some(Action::Loop);
                    }
                }
            }
            Command::StopLoop => {
                self.loop_next = None;
                let looping = matches!(self.mode, Mode::Loop { .. });
                if self.pending == Some(Action::Loop) {
                    self.pending = None;
                    if looping {
                        self.stop();
                    } else {
                        // Whatever was fading out for the loop just stops.
                        self.target = 0;
                        self.pending = Some(Action::Stop);
                    }
                } else if looping && !self.playing {
                    self.stop();
                }
            }
        }
    }

    /// Starts playing (or a snippet) at `pos`, fading out what's sounding first.
    fn begin(&mut self, pos: i64, snippet: bool) {
        let action = Action::Start { pos, snippet };
        if self.mode == Mode::Idle || self.gain == 0 {
            self.run(action);
        } else {
            self.target = 0;
            self.pending = Some(action);
        }
    }

    /// Fades out, then goes silent.
    fn stop(&mut self) {
        if self.mode != Mode::Idle {
            self.target = 0;
            self.pending = Some(Action::Stop);
        }
    }

    fn run(&mut self, action: Action) {
        self.pending = None;
        match action {
            Action::Stop => {
                self.mode = Mode::Idle;
                self.gain = 0;
                self.target = 0;
            }
            Action::Loop => {
                let Some(buf) = self.loop_next.take() else {
                    self.run(Action::Stop);
                    return;
                };
                self.loop_buf = Some(buf);
                self.gain = 0;
                self.target = self.fade_len;
                self.mode = Mode::Loop { idx: 0 };
            }
            Action::Start { pos, snippet } => {
                if let Some(s) = &mut self.stream {
                    s.reset(pos);
                }
                self.gain = 0;
                self.target = self.fade_len;
                if snippet {
                    self.mode = Mode::Snippet {
                        remaining: self.snippet_len,
                    };
                    self.cooldown = self.snippet_interval;
                } else {
                    self.mode = Mode::Play;
                    self.run_start = pos;
                    self.emitted = 0;
                    let rate = self.source_rate().unwrap_or(self.device_rate);
                    self.floor = pos as f64 / f64::from(rate);
                }
            }
        }
    }

    /// Fills `out` (interleaved, `channels` per frame) and advances the clock.
    /// `latency` is the time from this callback until its first frame is
    /// heard, as the device reports it.
    pub fn render(&mut self, out: &mut [f32], channels: usize, latency: f64) {
        self.latency = latency.max(0.0);
        let channels = channels.max(1);
        let frames = out.len() / channels;
        for frame in out.chunks_exact_mut(channels) {
            let (l, r) = self.next_frame();
            match frame {
                [mono] => *mono = 0.5 * (l + r),
                [a, b, rest @ ..] => {
                    *a = l;
                    *b = r;
                    rest.fill(0.0);
                }
                [] => {}
            }
        }
        self.lag = self.latency + frames as f64 / f64::from(self.device_rate);
    }

    fn next_frame(&mut self) -> (f32, f32) {
        if self.cooldown > 0 {
            self.cooldown -= 1;
        }
        if self.cooldown == 0
            && !self.playing
            && let Some(pos) = self.queued_scrub.take()
        {
            self.begin(pos, true);
        }

        if self.mode == Mode::Play && self.position() >= self.total as f64 {
            // The end of the project: stop there, paused.
            self.paused_pos = self.total;
            self.playing = false;
            self.run(Action::Stop);
        }
        let Some(stream) = &mut self.stream else {
            return (0.0, 0.0);
        };
        let (l, r) = match &mut self.mode {
            Mode::Idle => return (0.0, 0.0),
            Mode::Loop { idx } => match &self.loop_buf {
                Some(buf) if !buf.is_empty() => {
                    let i = *idx % buf.len();
                    *idx = (i + 1) % buf.len();
                    (buf.left[i], buf.right[i])
                }
                _ => (0.0, 0.0),
            },
            Mode::Play | Mode::Snippet { .. } => stream.next(),
        };
        let g = self.gain as f32 / self.fade_len as f32;
        if self.gain < self.target {
            self.gain += 1;
        } else if self.gain > self.target {
            self.gain -= 1;
        }

        match &mut self.mode {
            Mode::Play => self.emitted += 1,
            Mode::Snippet { remaining } => {
                *remaining = remaining.saturating_sub(1);
                if *remaining <= self.fade_len && self.pending.is_none() {
                    self.target = 0;
                    self.pending = Some(Action::Stop);
                }
            }
            Mode::Idle | Mode::Loop { .. } => {}
        }
        if self.gain == 0
            && self.target == 0
            && let Some(action) = self.pending
        {
            self.run(action);
        }
        (l * g, r * g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// A ramp, so every sample says where it came from: sample `i` is
    /// `(i + 1) / 1e6` on the left and its negative on the right.
    fn ramp(rate: u32, frames: usize) -> Arc<DecodedAudio> {
        let left: Vec<f32> = (0..frames).map(|i| (i + 1) as f32 / 1e6).collect();
        let right = left.iter().map(|s| -s).collect();
        Arc::new(DecodedAudio::new(rate, left, right))
    }

    fn sine(rate: u32, hz: f64, secs: f64) -> Arc<DecodedAudio> {
        let n = (f64::from(rate) * secs) as usize;
        let s: Vec<f32> = (0..n)
            .map(|i| (std::f64::consts::TAU * hz * i as f64 / f64::from(rate)).sin() as f32 * 0.5)
            .collect();
        Arc::new(DecodedAudio::new(rate, s.clone(), s))
    }

    fn engine_with(audio: Arc<DecodedAudio>, device_rate: u32) -> Engine {
        let mut e = Engine::new(device_rate);
        e.apply(Command::Load(Box::new(Source::new(audio, device_rate))));
        e
    }

    /// Renders `frames` stereo frames with the given latency; returns the left channel.
    fn render(e: &mut Engine, frames: usize, latency: f64) -> Vec<f32> {
        let mut buf = vec![0.0; frames * 2];
        e.render(&mut buf, 2, latency);
        buf.chunks(2).map(|f| f[0]).collect()
    }

    fn fade_frames(rate: u32) -> usize {
        secs_to_device_frames(FADE_SECS, rate) as usize
    }

    #[test]
    fn plays_samples_after_head_padding_with_fade_in() {
        let mut e = engine_with(ramp(RATE, 1000), RATE);
        e.apply(Command::SetPadding {
            head: 0.01,
            tail: 0.0,
        });
        e.apply(Command::Play);
        let out = render(&mut e, 1000, 0.0);
        let head = 480;
        let fade = fade_frames(RATE);
        assert!(out[..head].iter().all(|&s| s == 0.0), "padding is silent");
        // After the fade-in, the output is the audio, sample for sample.
        for (k, &s) in out.iter().enumerate().skip(fade).skip(head - fade) {
            assert_eq!(s, (k - head + 1) as f32 / 1e6, "frame {k}");
        }
        // The fade-in ramps the gain up from 0.
        assert_eq!(e.gain, e.fade_len);
    }

    #[test]
    fn stereo_and_extra_channels() {
        let mut e = engine_with(ramp(RATE, 2000), RATE);
        e.apply(Command::Play);
        let mut buf = vec![9.0; 1000 * 4];
        e.render(&mut buf, 4, 0.0);
        let last = &buf[buf.len() - 4..];
        assert_eq!(last, &[1000.0 / 1e6, -1000.0 / 1e6, 0.0, 0.0]);
        // Mono devices get the mix: the ramp's sides cancel.
        let mut mono = vec![9.0; 10];
        e.render(&mut mono, 1, 0.0);
        assert!(mono.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn clock_subtracts_latency_and_buffer() {
        let mut e = engine_with(ramp(RATE, RATE as usize * 4), RATE);
        e.apply(Command::Play);
        assert_eq!(e.clock(), 0.0);
        for _ in 0..100 {
            render(&mut e, 480, 0.02);
        }
        // 1 s written; the last buffer started at 0.99 s and its first frame
        // is heard 20 ms after the callback.
        assert!((e.clock() - 0.97).abs() < 1e-9, "{}", e.clock());
        assert!(e.is_playing());
    }

    #[test]
    fn clock_does_not_drift_with_resampling() {
        let mut e = engine_with(ramp(44_100, 44_100 * 3), RATE);
        e.apply(Command::Play);
        for _ in 0..200 {
            render(&mut e, 480, 0.0);
        }
        // 2 s of device frames is exactly 2 s of source frames.
        assert_eq!(e.position(), 88_200.0);
        assert!((e.clock() - (2.0 - 0.01)).abs() < 1e-9);
    }

    #[test]
    fn resampled_output_is_aligned_with_the_clock() {
        // A 440 Hz sine at 44.1 kHz, played on a 48 kHz device: output frame
        // k must be the sine at time k / 48000, so the resampler's delay is
        // compensated and the clock tells the truth.
        let mut e = engine_with(sine(44_100, 440.0, 1.0), RATE);
        e.apply(Command::Play);
        let out = render(&mut e, 24_000, 0.0);
        let mut worst: f64 = 0.0;
        for (k, &s) in out.iter().enumerate().skip(1000) {
            let want = (std::f64::consts::TAU * 440.0 * k as f64 / 48_000.0).sin() * 0.5;
            worst = worst.max((f64::from(s) - want).abs());
        }
        assert!(worst < 1e-2, "worst error {worst}");
    }

    #[test]
    fn pause_resumes_where_the_listener_was() {
        let mut e = engine_with(ramp(RATE, RATE as usize * 2), RATE);
        e.apply(Command::Play);
        render(&mut e, 48_000, 0.0);
        // 1 s written; 100 ms of it is still in the device.
        e.latency = 0.1;
        e.apply(Command::Pause);
        assert!(!e.is_playing());
        assert!((e.clock() - 0.9).abs() < 1e-9);
        // The output fades out instead of cutting off.
        let out = render(&mut e, 1000, 0.1);
        let fade = fade_frames(RATE);
        assert!(out[0] != 0.0 && out[fade / 2] != 0.0);
        assert!(out[fade + 1..].iter().all(|&s| s == 0.0));
        assert!((e.clock() - 0.9).abs() < 1e-9, "paused clock stays put");
        // Play picks up at 0.9 s.
        e.apply(Command::Play);
        render(&mut e, 480, 0.0);
        assert!((e.position() - (43_200.0 + 480.0)).abs() < 1e-9);
    }

    #[test]
    fn seek_while_playing_fades_out_then_in_without_clicks() {
        let mut e = engine_with(sine(RATE, 200.0, 4.0), RATE);
        e.apply(Command::Play);
        render(&mut e, 4800, 0.0);
        e.apply(Command::Seek(2.0));
        let out = render(&mut e, 4800, 0.0);
        // A 200 Hz sine at amplitude 0.5 moves at most ~0.013 per sample;
        // a click would be a jump far above that.
        let max_step = out
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(max_step < 0.02, "max step {max_step}");
        // After the 5 ms fade-out, playback restarted at 2 s.
        let fade = fade_frames(RATE) as f64;
        assert!((e.position() - (96_000.0 + 4800.0 - fade)).abs() < 1.5);
        assert!(e.clock() >= 2.0);
    }

    #[test]
    fn seek_while_paused_moves_the_playhead_silently() {
        let mut e = engine_with(ramp(RATE, RATE as usize * 4), RATE);
        e.apply(Command::SetPadding {
            head: 1.0,
            tail: 0.0,
        });
        e.apply(Command::Seek(2.5));
        assert_eq!(e.clock(), 2.5);
        assert!(render(&mut e, 480, 0.0).iter().all(|&s| s == 0.0));
        // Seeks clamp to the project.
        e.apply(Command::Seek(-1.0));
        assert_eq!(e.clock(), 0.0);
        e.apply(Command::Seek(99.0));
        assert_eq!(e.clock(), 5.0);
    }

    #[test]
    fn scrub_plays_a_short_faded_snippet() {
        let mut e = engine_with(sine(RATE, 200.0, 4.0), RATE);
        e.apply(Command::Scrub(1.0));
        assert_eq!(e.clock(), 1.0, "the playhead moves right away");
        let out = render(&mut e, 4800, 0.0);
        let snippet = secs_to_device_frames(SNIPPET_SECS, RATE) as usize;
        assert!(out[..snippet].iter().any(|&s| s.abs() > 0.4), "audible");
        let loud: Vec<_> = out
            .iter()
            .enumerate()
            .skip(snippet)
            .filter(|(_, s)| **s != 0.0)
            .take(3)
            .collect();
        assert!(loud.is_empty(), "then silent: {loud:?} {snippet}");
        assert_eq!(out[0], 0.0, "fades in");
        assert!(out[snippet - 1].abs() < 0.01, "fades out");
        assert_eq!(e.clock(), 1.0, "snippets don't move the playhead");
        assert!(!e.is_playing());
    }

    #[test]
    fn scrubs_are_rate_limited_to_the_latest_position() {
        let mut e = engine_with(ramp(RATE, RATE as usize * 4), RATE);
        e.apply(Command::Scrub(1.0));
        render(&mut e, 480, 0.0); // 10 ms: snippet 1 is sounding.
        e.apply(Command::Scrub(2.0));
        e.apply(Command::Scrub(3.0));
        render(&mut e, 480, 0.0); // 20 ms: still inside the 30 ms interval.
        assert_eq!(e.queued_scrub, Some(144_000), "only the latest is kept");
        let out = render(&mut e, 1440, 0.0); // 30 ms: snippet 2 starts at 3 s.
        assert!(e.queued_scrub.is_none());
        // Snippet 1 fades out first, then 3.0 s plays (ramp values above
        // 0.144); 2.0 s is skipped.
        assert!(out.iter().any(|&s| s > 0.144));
        let cursor = e.stream.as_ref().map_or(0, |s| s.cursor);
        assert!((144_000..144_000 + 1440).contains(&cursor), "{cursor}");
    }

    /// Starts a loop of `len` seconds at project time `t` (no padding).
    fn start_loop(e: &mut Engine, audio: &DecodedAudio, t: f64, len: f64) -> usize {
        let buf = LoopBuf::new(audio, t, len, e.device_rate());
        let n = buf.len();
        e.apply(Command::Loop {
            t,
            buf: Box::new(buf),
        });
        n
    }

    #[test]
    fn loop_repeats_the_same_samples() {
        let audio = sine(RATE, 200.0, 2.0);
        let mut e = engine_with(audio.clone(), RATE);
        let n = start_loop(&mut e, &audio, 1.0, 1.0 / 30.0);
        assert_eq!(n, 1600);
        assert_eq!(e.clock(), 1.0, "the playhead moves to the loop");
        let out = render(&mut e, n * 5, 0.0);
        // After the fade-in, every pass plays the same frames.
        let fade = fade_frames(RATE);
        for k in n + fade..out.len() {
            assert_eq!(out[k], out[k - n], "frame {k}");
        }
        // Outside the crossfade, the loop is the audio at 1 s.
        for k in fade..n {
            assert_eq!(out[n + k], audio.left[RATE as usize + k], "frame {k}");
        }
        assert_eq!(e.clock(), 1.0, "looping doesn't move the playhead");
        assert!(!e.is_playing());
    }

    #[test]
    fn loop_seam_has_no_discontinuity() {
        // 1 frame at 60 fps, on a sine whose period doesn't divide it, so a
        // plain cut would jump. 44.1 kHz audio on a 48 kHz device, too.
        let audio = sine(44_100, 437.0, 1.0);
        let mut e = engine_with(audio.clone(), RATE);
        let n = start_loop(&mut e, &audio, 0.3, 1.0 / 60.0);
        let out = render(&mut e, n * 6, 0.0);
        // A 437 Hz sine at amplitude 0.5 moves at most ~0.029 per sample at
        // 48 kHz; the crossfade's sum stays below 1.5 times that.
        let max_step = out
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(max_step < 0.045, "max step {max_step}");
        // The seam itself: the last frame of a pass and the first of the next.
        for pass in 1..6 {
            let step = (out[pass * n] - out[pass * n - 1]).abs();
            assert!(step < 0.045, "seam {pass}: {step}");
        }
    }

    #[test]
    fn loop_stops_cleanly_on_release() {
        let audio = sine(RATE, 200.0, 2.0);
        let mut e = engine_with(audio.clone(), RATE);
        let n = start_loop(&mut e, &audio, 0.5, 1.0 / 30.0);
        render(&mut e, n * 2, 0.0);
        e.apply(Command::StopLoop);
        let out = render(&mut e, 2000, 0.0);
        let fade = fade_frames(RATE);
        let max_step = out
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(max_step < 0.02, "fades out without a click: {max_step}");
        assert!(out[fade + 1..].iter().all(|&s| s == 0.0), "then silent");
        assert_eq!(e.mode, Mode::Idle);
        assert_eq!(e.clock(), 0.5, "the playhead stays at the loop");
    }

    #[test]
    fn a_new_loop_replaces_the_old_after_a_fade() {
        let audio = ramp(RATE, RATE as usize * 2);
        let mut e = engine_with(audio.clone(), RATE);
        let n = start_loop(&mut e, &audio, 0.5, 0.02);
        render(&mut e, n, 0.0);
        start_loop(&mut e, &audio, 1.0, 0.02);
        assert_eq!(e.clock(), 1.0);
        let out = render(&mut e, n * 2, 0.0);
        let fade = fade_frames(RATE);
        // The old loop (ramp values near 0.024) fades out, then the new one
        // (near 0.048) plays.
        assert!(out[..fade].iter().all(|&s| s < 0.03));
        assert!(out[n..].iter().all(|&s| s > 0.04));
        // Released while the old one fades out: nothing more plays.
        start_loop(&mut e, &audio, 0.5, 0.02);
        e.apply(Command::StopLoop);
        render(&mut e, n, 0.0);
        assert_eq!(e.mode, Mode::Idle);
    }

    #[test]
    fn loop_while_playing_is_a_seek() {
        let audio = ramp(RATE, RATE as usize * 4);
        let mut e = engine_with(audio.clone(), RATE);
        e.apply(Command::Play);
        render(&mut e, 480, 0.0);
        start_loop(&mut e, &audio, 2.0, 0.02);
        render(&mut e, 4800, 0.0);
        assert!(e.is_playing());
        assert_eq!(e.mode, Mode::Play);
        assert!(e.clock() >= 2.0);
        e.apply(Command::StopLoop);
        assert!(e.is_playing(), "release doesn't stop playback");
    }

    #[test]
    fn playback_stops_at_the_end_of_the_tail() {
        let mut e = engine_with(ramp(RATE, 480), RATE);
        e.apply(Command::SetPadding {
            head: 0.0,
            tail: 0.01,
        });
        e.apply(Command::Play);
        let out = render(&mut e, 2000, 0.0);
        assert!(!e.is_playing());
        assert_eq!(e.clock(), 0.02, "paused at the project end");
        assert!(out[480..].iter().all(|&s| s == 0.0), "tail is silent");
        // Play at the end does nothing; seek back and it plays again.
        e.apply(Command::Play);
        assert!(!e.is_playing());
        e.apply(Command::Seek(0.0));
        e.apply(Command::Play);
        assert!(e.is_playing());
    }

    #[test]
    fn padding_change_keeps_the_project_time() {
        let mut e = engine_with(ramp(RATE, RATE as usize), RATE);
        e.apply(Command::Seek(0.5));
        e.apply(Command::SetPadding {
            head: 2.0,
            tail: 0.0,
        });
        assert_eq!(e.clock(), 0.5);
        assert_eq!(e.total, 3 * i64::from(RATE));
    }

    #[test]
    fn nothing_loaded_is_silent() {
        let mut e = Engine::new(RATE);
        e.apply(Command::Play);
        e.apply(Command::Scrub(1.0));
        assert!(!e.is_playing());
        let mut buf = vec![1.0; 64];
        e.render(&mut buf, 2, 0.0);
        assert!(buf.iter().all(|&s| s == 0.0));
        assert_eq!(e.clock(), 0.0);
    }
}
