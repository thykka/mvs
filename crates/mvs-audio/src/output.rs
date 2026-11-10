//! The audio device: cpal glue around [`Engine`]. Not unit tested (it's
//! device handling); all the logic it drives is in [`crate::engine`].
//!
//! The UI thread sends [`Command`]s over a channel; the callback applies them
//! and publishes the clock and play state through atomics, so reading the
//! clock never blocks.
//!
//! The stream can die under us: on Windows, WASAPI invalidates every
//! shared-mode stream when the device's engine restarts (another app opening
//! it in exclusive mode or changing its format, as OBS Studio can, the
//! default device changing, a driver reset). Either cpal reports the error
//! and its stream thread exits, or, when WASAPI just stops signalling the
//! buffer event, the thread waits forever without reporting anything. Both
//! ways the callback never runs again and the clock stops.
//! [`AudioOutput::recover`] notices (the error flag, or a callback count that
//! stops moving) and reopens the default device, carrying over the audio,
//! padding, playhead and play state.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, StreamConfig};

use crate::engine::{Command, Engine, LoopBuf, Source};
use crate::{AudioError, DecodedAudio};

/// How long to wait between attempts to reopen a lost device.
const RETRY: Duration = Duration::from_secs(1);
/// How long the callback may stay silent before the stream counts as dead.
/// Devices call back every few to few tens of milliseconds, always, since the
/// engine renders silence while paused.
const STALL: Duration = Duration::from_secs(1);
/// How often the app should call [`AudioOutput::recover`] while idle, so a
/// stall is caught before the user presses Play.
pub const WATCHDOG_INTERVAL: Duration = Duration::from_millis(500);

/// State the callback publishes for the UI thread.
struct Shared {
    clock: AtomicU64,
    playing: AtomicBool,
    /// Set by the error callback when the stream has stopped for good.
    failed: AtomicBool,
    /// Callbacks run so far: the watchdog's heartbeat.
    callbacks: AtomicU64,
}

/// One open stream on one device.
struct Device {
    _stream: cpal::Stream,
    tx: Sender<Command>,
    shared: Arc<Shared>,
    rate: u32,
    name: String,
}

/// What [`AudioOutput::recover`] did.
#[derive(Clone, Debug, PartialEq)]
pub enum Recovery {
    /// The stream had stopped; the default device is open again.
    Reopened { device: String },
    /// The stream had stopped and the device couldn't be reopened yet.
    /// Another attempt follows after a second.
    Lost(String),
}

/// The open output device, playing whatever audio was loaded last.
pub struct AudioOutput {
    device: Device,
    /// What to restore on a reopened device.
    audio: Option<Arc<DecodedAudio>>,
    padding: (f64, f64),
    /// Set while the device is lost: when to try again, and whether it was
    /// playing when lost.
    lost: Option<(Instant, bool)>,
    /// The callback count last seen and when it was first seen.
    heartbeat: Option<(u64, Instant)>,
}

impl AudioOutput {
    /// Opens the default output device at its default configuration.
    pub fn open_default() -> Result<Self, AudioError> {
        Ok(Self {
            device: Device::open_default()?,
            audio: None,
            padding: (0.0, 0.0),
            lost: None,
            heartbeat: None,
        })
    }

    pub fn device_rate(&self) -> u32 {
        self.device.rate
    }

    pub fn device_name(&self) -> &str {
        &self.device.name
    }

    /// Whether the device is lost and [`AudioOutput::recover`] is retrying.
    pub fn is_lost(&self) -> bool {
        self.lost.is_some()
    }

    /// Reopens the device if its stream has stopped. Call it once per UI
    /// frame, and at least every [`WATCHDOG_INTERVAL`] while idle; while
    /// the device is lost it retries every second, so keep repainting while
    /// [`AudioOutput::is_lost`]. Returns what happened, if anything.
    #[allow(clippy::disallowed_methods)] // Device retries, not render time.
    pub fn recover(&mut self) -> Option<Recovery> {
        let now = Instant::now();
        let dead = self.lost.is_none()
            && (self.device.shared.failed.load(Ordering::Acquire) || self.stalled(now));
        match self.lost {
            None if dead => {
                // Stop the frozen clock from reading as playing, so the UI
                // shows a paused playhead it can still move.
                let playing = self.device.shared.playing.swap(false, Ordering::AcqRel);
                self.lost = Some((now, playing));
            }
            Some((at, _)) if now >= at => {}
            _ => return None,
        }
        let (_, playing) = self.lost?;
        match Device::open_default() {
            Ok(device) => {
                let t = self.clock();
                let old = std::mem::replace(&mut self.device, device);
                // A stalled stream's thread may be stuck in the driver;
                // dropping it joins that thread, so don't do it here.
                std::thread::spawn(move || drop(old));
                self.lost = None;
                self.heartbeat = None;
                if let Some(audio) = self.audio.clone() {
                    self.load(audio);
                }
                self.set_padding(self.padding.0, self.padding.1);
                self.seek(t);
                if playing {
                    self.play();
                }
                Some(Recovery::Reopened {
                    device: self.device.name.clone(),
                })
            }
            Err(e) => {
                self.lost = Some((now + RETRY, playing));
                Some(Recovery::Lost(e.to_string()))
            }
        }
    }

    /// Whether the callback count hasn't moved for [`STALL`].
    fn stalled(&mut self, now: Instant) -> bool {
        let count = self.device.shared.callbacks.load(Ordering::Acquire);
        match self.heartbeat {
            Some((seen, since)) if seen == count => now.duration_since(since) >= STALL,
            _ => {
                self.heartbeat = Some((count, now));
                false
            }
        }
    }

    /// Replaces the audio; playback stops at project time 0.
    pub fn load(&mut self, audio: Arc<DecodedAudio>) {
        self.audio = Some(audio.clone());
        let source = Source::new(audio, self.device.rate);
        self.publish_paused(0.0);
        self.send(Command::Load(Box::new(source)));
    }

    pub fn set_padding(&mut self, head: f64, tail: f64) {
        self.padding = (head, tail);
        self.send(Command::SetPadding { head, tail });
    }

    pub fn play(&self) {
        self.send(Command::Play);
    }

    pub fn pause(&self) {
        self.send(Command::Pause);
    }

    /// Moves the playhead to project time `t`.
    pub fn seek(&self, t: f64) {
        self.publish_paused(t);
        self.send(Command::Seek(t));
    }

    /// Moves the playhead to `t` and, while paused, plays a short snippet.
    /// Call it each time a dragged playhead reaches a new frame.
    pub fn scrub(&self, t: f64) {
        self.publish_paused(t);
        self.send(Command::Scrub(t));
    }

    /// Moves the playhead to `t` and, while paused, repeats `buf` (the
    /// audio there, see [`LoopBuf::new`]) until [`AudioOutput::stop_loop`].
    pub fn loop_snippet(&self, t: f64, buf: LoopBuf) {
        self.publish_paused(t);
        self.send(Command::Loop {
            t,
            buf: Box::new(buf),
        });
    }

    /// Fades out the looping snippet.
    pub fn stop_loop(&self) {
        self.send(Command::StopLoop);
    }

    /// The audio clock in project seconds (see [`Engine::clock`]).
    pub fn clock(&self) -> f64 {
        f64::from_bits(self.device.shared.clock.load(Ordering::Acquire))
    }

    pub fn is_playing(&self) -> bool {
        self.device.shared.playing.load(Ordering::Acquire)
    }

    /// While paused, a seek shows at once instead of on the next callback.
    /// Also while the device is lost, so the playhead can still be moved.
    fn publish_paused(&self, t: f64) {
        if !self.is_playing() {
            self.device
                .shared
                .clock
                .store(t.max(0.0).to_bits(), Ordering::Release);
        }
    }

    fn send(&self, cmd: Command) {
        // The receiver lives in the stream callback. A failed send means the
        // stream is gone; `recover` restores the state that matters.
        let _ = self.device.tx.send(cmd);
    }
}

impl Device {
    fn open_default() -> Result<Self, AudioError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| AudioError::new("no audio output device"))?;
        let name = device
            .description()
            .map(|d| d.to_string())
            .unwrap_or_else(|_| "default output".into());
        let config = device
            .default_output_config()
            .map_err(|e| AudioError::new(format!("audio output config: {e}")))?;
        let format = config.sample_format();
        let config: StreamConfig = config.into();
        let rate = config.sample_rate;

        let shared = Arc::new(Shared {
            clock: AtomicU64::new(0f64.to_bits()),
            playing: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            callbacks: AtomicU64::new(0),
        });
        let (tx, rx) = mpsc::channel();
        let engine = Engine::new(rate);
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, &config, engine, rx, shared.clone()),
            SampleFormat::I16 => build::<i16>(&device, &config, engine, rx, shared.clone()),
            SampleFormat::U16 => build::<u16>(&device, &config, engine, rx, shared.clone()),
            SampleFormat::I32 => build::<i32>(&device, &config, engine, rx, shared.clone()),
            SampleFormat::F64 => build::<f64>(&device, &config, engine, rx, shared.clone()),
            other => {
                return Err(AudioError::new(format!(
                    "unsupported output sample format {other}"
                )));
            }
        }?;
        stream
            .play()
            .map_err(|e| AudioError::new(format!("starting audio output: {e}")))?;
        Ok(Self {
            _stream: stream,
            tx,
            shared,
            rate,
            name,
        })
    }
}

/// Whether a stream error leaves the stream running. cpal's WASAPI backend
/// ends the stream thread on any other error from rendering, and reports a
/// default-device change without following it, so everything else is treated
/// as needing a reopen.
fn is_transient(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
    )
}

fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut engine: Engine,
    rx: mpsc::Receiver<Command>,
    shared: Arc<Shared>,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    // Grown once to the device's buffer size, then reused.
    let mut scratch: Vec<f32> = Vec::new();
    let on_error = {
        let shared = shared.clone();
        move |err: cpal::Error| {
            eprintln!("audio output: {err}");
            if !is_transient(err.kind()) {
                shared.failed.store(true, Ordering::Release);
            }
        }
    };
    device
        .build_output_stream(
            *config,
            move |data: &mut [T], info: &OutputCallbackInfo| {
                let ts = info.timestamp();
                let latency = ts.playback.duration_since(ts.callback).as_secs_f64();
                while let Ok(cmd) = rx.try_recv() {
                    engine.apply(cmd);
                }
                if scratch.len() < data.len() {
                    scratch.resize(data.len(), 0.0);
                }
                let buf = &mut scratch[..data.len()];
                engine.render(buf, channels, latency);
                for (d, s) in data.iter_mut().zip(buf.iter()) {
                    *d = T::from_sample(*s);
                }
                shared
                    .clock
                    .store(engine.clock().to_bits(), Ordering::Release);
                shared.playing.store(engine.is_playing(), Ordering::Release);
                shared.callbacks.fetch_add(1, Ordering::Release);
            },
            on_error,
            None,
        )
        .map_err(|e| AudioError::new(format!("opening audio output: {e}")))
}
