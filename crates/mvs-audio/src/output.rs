//! The audio device: cpal glue around [`Engine`]. Not unit tested (it's
//! device handling); all the logic it drives is in [`crate::engine`].
//!
//! The UI thread sends [`Command`]s over a channel; the callback applies them
//! and publishes the clock and play state through atomics, so reading the
//! clock never blocks.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, OutputCallbackInfo, SampleFormat, SizedSample, StreamConfig};

use crate::engine::{Command, Engine, LoopBuf, Source};
use crate::{AudioError, DecodedAudio};

/// State the callback publishes for the UI thread.
struct Shared {
    clock: AtomicU64,
    playing: AtomicBool,
}

/// The open output device, playing whatever audio was loaded last.
pub struct AudioOutput {
    _stream: cpal::Stream,
    tx: Sender<Command>,
    shared: Arc<Shared>,
    device_rate: u32,
    device_name: String,
}

impl AudioOutput {
    /// Opens the default output device at its default configuration.
    pub fn open_default() -> Result<Self, AudioError> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| AudioError::new("no audio output device"))?;
        let device_name = device
            .description()
            .map(|d| d.to_string())
            .unwrap_or_else(|_| "default output".into());
        let config = device
            .default_output_config()
            .map_err(|e| AudioError::new(format!("audio output config: {e}")))?;
        let format = config.sample_format();
        let config: StreamConfig = config.into();
        let device_rate = config.sample_rate;

        let shared = Arc::new(Shared {
            clock: AtomicU64::new(0f64.to_bits()),
            playing: AtomicBool::new(false),
        });
        let (tx, rx) = mpsc::channel();
        let engine = Engine::new(device_rate);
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
            device_rate,
            device_name,
        })
    }

    pub fn device_rate(&self) -> u32 {
        self.device_rate
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// Replaces the audio; playback stops at project time 0.
    pub fn load(&self, audio: Arc<DecodedAudio>) {
        let source = Source::new(audio, self.device_rate);
        self.publish_paused(0.0);
        self.send(Command::Load(Box::new(source)));
    }

    pub fn set_padding(&self, head: f64, tail: f64) {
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
        f64::from_bits(self.shared.clock.load(Ordering::Acquire))
    }

    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Acquire)
    }

    /// While paused, a seek shows at once instead of on the next callback.
    fn publish_paused(&self, t: f64) {
        if !self.is_playing() {
            self.shared
                .clock
                .store(t.max(0.0).to_bits(), Ordering::Release);
        }
    }

    fn send(&self, cmd: Command) {
        // The receiver lives in the stream callback, which lives as long as
        // `self`; a failed send means the stream is gone and nothing plays.
        let _ = self.tx.send(cmd);
    }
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
            },
            |err| eprintln!("audio output: {err}"),
            None,
        )
        .map_err(|e| AudioError::new(format!("opening audio output: {e}")))
}
