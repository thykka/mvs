# Audio: decoding, playback and analysis

_Roadmap: Phase 1 / `audio` (decoding, playback, clock) and `audio` (frame-exact analysis)_

## Goal

Load an MP3 or FLAC file, play it in sync with the preview, and give every layer and modulator analysis data that is identical in preview and export.

## Behavior

### Decoding

- symphonia decodes the whole file into memory on a background thread, with progress in the UI.
- Samples are stored as planar `f32` at the file's native sample rate. Mono becomes stereo, and more than two channels are downmixed to stereo.
- Gapless trimming is enabled, so MP3 encoder delay and padding are removed. (symphonia 0.6 always applies it, from each packet's trim fields.)
- Memory is about 23 MB per stereo minute at 48 kHz, so a 2-hour DJ mix is about 2.8 GB, which is fine with 64 GB of RAM.
- A **peak overview** (min/max per 256 samples, over both channels so out-of-phase content still shows) is built at load time for the timeline waveform strip.

### Playback and clock

- **cpal** opens the default output device. If its sample rate differs from the file's, playback is resampled with `rubato`. Analysis always uses the original samples.
- The audio callback advances an atomic **sample counter**. The **audio clock** is that counter minus the device's reported output latency, converted to project time.
- While playing, the preview always renders the frame at the audio clock. While paused, the playhead is the clock.
- During head and tail padding, the output is silence and the clock keeps running.
- The clock never reads earlier than the point playback last started or jumped from, so it doesn't run backwards while the device drains audio written before a seek. When the device rate differs from the file's, the resampler's delay is skipped after every jump, so the clock and the sound stay aligned.
- **Pausing** fades out over 5 ms and leaves the playhead where the listener was (the written position minus the output latency), so play resumes there.
- **Seeking** moves the playback position. While playing, the sound fades out over 5 ms, then starts at the new position with a 5 ms fade-in, so neither edge clicks.
- At the end of the tail padding, playback stops and stays paused at the project end.
- **Scrubbing** (dragging the playhead) plays a short snippet, about 60 ms, at the new position each time the playhead moves to a new frame. Snippets are rate-limited to one every 30 ms (counted in device frames; only the latest pending position plays) and fade in and out over 5 ms. Scrubbing while playing acts as a seek.

### Implementation

The `mvs-audio` crate: `decode` (symphonia, background `DecodeJob`, downmix), `peaks`, `clock` (pure clock math), `engine` (the device-free playback state machine that runs in the callback, unit tested by rendering into slices) and `output` (thin cpal glue). On Linux, cpal needs the ALSA headers (`libasound2-dev`); CI and the cloud environment install them.

- Decoding runs on a background thread with progress, downmixes to stereo and trims gapless padding. Playback resamples with rubato, pads head and tail, fades 5 ms on start, pause and seek, rate-limits scrub snippets, and corrects the clock for output latency.
- The timeline strip's looping scrub snippet is `engine::LoopBuf` with `Command::Loop`/`StopLoop` (`timeline-strip.md` → Implementation notes).
- Analysis (`mvs_audio::analysis`) runs as a multi-threaded `AnalysisJob`; the app shell starts it after decoding and whenever fps, head padding or a crossover changes. `cargo run --release -p mvs-audio --example analyze -- song.mp3` times it.
- Checked by the user on Windows with a 4-minute FLAC and a 1h20m MP3 mix: playback, scrubbing and the clock work, with no clicks.
- **Losing the device.** On Windows, WASAPI invalidates shared-mode streams when the device's audio engine restarts (another app opening it exclusively or changing its format, the default device changing, a driver reset). cpal 0.18 then calls the error callback and ends its stream thread, so the callback never runs again: the clock freezes, queued commands (Play) are never applied, and nothing reopens the device, so it stays broken after the other app closes. This was the "opening OBS Studio breaks playback" bug. Now the error callback flags any error but `Xrun`, `RealtimeDenied` and `DeviceChanged`, and `AudioOutput::recover` (called by the app every UI frame) reopens the default device and restores the audio, padding, playhead and play state, retrying every second while it can't. The app shows "Audio device reset; reopened …" or "Audio device lost, retrying: …". A default-device change is reported by cpal the same way (it never follows it), so playback now follows the new default device. Checked by the user on Windows (2026-11-10): opening OBS Studio no longer breaks playback, and FL Studio no longer reports its ASIO device as unavailable while mvs runs.
- **A stream that hangs instead.** Later the same day the bug came back on `script/vector-mode` (which has the fix) with no error reported: seeks moved the playhead, Play didn't. cpal's WASAPI thread waits for the buffer event with no timeout, so if WASAPI stops signalling it, the thread blocks forever and the error callback never fires. Now the callback also bumps a counter, and `recover` treats the stream as dead when the counter hasn't moved for 1 s. The app calls `recover` at least every 500 ms (`WATCHDOG_INTERVAL`) even while idle, so a stall is caught before Play is pressed. The old stream is dropped on a background thread, since dropping joins cpal's thread, which may be stuck in the driver.

### Analysis

**Frame-exact definition:** analysis for frame `n` uses a window centered on audio time `t_n - padding.head`. Windows that extend past either end of the audio are zero-padded. Preview and export call the same pure function with the same samples, so they get the same results.

**Analysis track:** after decoding, and whenever fps or a crossover changes, a background job precomputes per frame:

| Field | Definition |
|---|---|
| `spectrum` | 128 log-spaced bands from 20 Hz to 20 kHz, magnitude in dB mapped from −80…0 dB to 0…1 |
| `rms` | RMS of the mono mix over the 2048-sample window, mapped from −60…0 dBFS to 0…1 |
| `bass`, `mid`, `treble` | Band energy over 20 Hz–`bass_mid_hz`, `bass_mid_hz`–`mid_treble_hz` and `mid_treble_hz`–20 kHz, mapped like `spectrum`. The crossovers are project settings (`project-model.md`), defaulting to 250 Hz and 4 kHz, and are edited in the project settings panel. |

- **FFT:** 2048 samples, Hann window, using `realfft`.
- **Cost:** a 5-minute track at 60 fps is 18k frames and takes well under a second to compute. Storage is about 0.5 KB per frame, so even a 2-hour mix at 60 fps is about 220 MB.
- **On demand** (not stored), for the current frame only:
  - `waveform`: 1024 mono samples centered on `t`
  - `spectrum_raw`: 1024 linear-magnitude FFT bins
  - `band(lo_hz, hi_hz)`: computed from `spectrum_raw`

**Analysis is stateless.** Smoothing over time is the job of the modulation chain or the script, not of the analysis, so seeking stays trivial.

**Levels and implementation** (`mvs_audio::analysis`):

- The window is the mono mix `(L + R) / 2`. Frame `n`'s window is centered on sample `round((n / fps - padding.head) * sample_rate)`.
- FFT magnitudes are normalized so a full-scale sine reads 1.0 (0 dB) at its bin; that's what `spectrum_raw` returns.
- A band's level is the power sum of the bins whose center lies in `[lo, hi)`, divided by the Hann window's noise bandwidth (1.5 bins), so a full-scale sine inside a band also reads 0 dB. The same rule serves `spectrum`, `bass`/`mid`/`treble` and `band(lo, hi)`.
- A band too narrow to hold a bin center (the low end of the 128-band spectrum, where bins are ~23 Hz apart) reads the magnitude interpolated linearly at its geometric center, so it isn't stuck at 0.
- `AnalysisParams` (fps, head padding, frame count, crossovers) is what the stored track depends on besides the samples. `AnalysisJob` recomputes the whole track on all cores when it changes: a 5-minute track at 60 fps takes under 0.1 s, a 2-hour mix about 1.6 s (4 cores). The result doesn't depend on the thread count.
- `Analyzer::features` is the one pure per-frame function; `AnalysisTrack` stores its output, and `Analyzer::waveform`, `Analyzer::spectrum_raw` and `analysis::band` give the on-demand data.

## Acceptance criteria

- MP3 and FLAC files at 44.1 and 48 kHz play correctly, with no drift against the preview over a 10-minute track.
- A 100 Hz sine reads high `bass` and near-zero `treble`; silence reads 0 everywhere.
- Analysis for frame `n` is bit-identical whether it's computed during preview or export.
- The waveform strip appears within a second of decoding finishing.
- Dragging the playhead plays short, click-free snippets of the audio under it.
- Changing a crossover frequency updates `bass`, `mid` and `treble` within a second.

## Guardrails and tests

- **Unit tests on synthetic signals:**
  - a sine at a known frequency lands in the expected band and log-spectrum band
  - silence gives zeros
  - a full-scale square wave gives `rms ≈ 1`
- **Determinism:** two analysis tracks computed from the same samples hash identically, with any thread count, and match single-frame computation (part of #5; `crates/mvs-audio/tests/determinism.rs`).
- **Clock math:** samples to project time, with latency and padding.
- **Peak overview:** correct min/max for a known signal.
- Not tested: symphonia's decoding, cpal's device handling, rubato's resampling.
