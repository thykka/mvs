# Modulation

_Roadmap: Phase 1 / `modulation` (sources, chain)_

## Goal

Any numeric parameter can follow the audio or the tempo through a shapeable signal chain. Parameters without modulation cost nothing.

Keyframes (`keyframes.md`) can animate a modulator's `amount`, and the `rate` of LFO and random sources. A keyed rate changes how the phase is computed (`keyframes.md` → Evaluation).

## Behavior

### Data model

A layer's `modulation` maps a parameter path to a `Modulator`:

```json
"compositing.opacity": {
  "source": { "type": "audio", "feature": "bass" },
  "slew": { "attack": 0.01, "release": 0.25 },
  "average": { "window": 0.0 },
  "curve": { "in_min": 0.0, "in_max": 1.0, "easing": "quad_out", "invert": false },
  "bipolar": false,
  "amount": 0.5
}
```

**Effective value:**
- Unipolar: `base + amount × shaped`, so modulation pushes one way from the base.
- Bipolar: `base + amount × (2 × shaped − 1)`, so modulation swings around the base.

The result is clamped to the parameter's range. Integer parameters are rounded after clamping. Only scalar parameters (numbers and integers) are modulatable in the MVP.

**`bipolar` defaults by source** when a modulator is created: `false` for audio sources, and `true` for LFO and random sources. It can be toggled at any time.

### Sources

All sources produce values in 0…1:

| Source | Definition |
|---|---|
| `audio`: `rms`, `bass`, `mid`, `treble` | From the analysis track (`audio.md`) |
| `audio`: `band` with `lo_hz`, `hi_hz` | Mean of the log-spectrum bands that overlap the range |
| `lfo` | `shape` (sine, triangle, saw, reverse_saw, square, pulse), `rate` in beats (for example 0.25, 1 or 4), `phase` 0…1, `width` for square, `decay` for pulse. The phase comes from `beat(t) / rate` (`project-model.md`). |
| `random` | `rate` in beats, `seed`, `smooth`. Step `k = floor(beat(t) / rate)`, and the value is `hash(seed, k)` mapped to 0…1. Smooth uses cosine interpolation between steps `k` and `k+1`. |

- The `pulse` shape is a decaying envelope: 1 at each period start, falling as `exp(−phase × decay)`.
- **LFO and random sources are stateless functions of `t`.** A new random modulator gets a seed derived from the layer seed and the parameter path, so two layers with the same settings don't move in lockstep unless the seeds are set equal.

### The chain

Each stage is skipped when it's set to neutral.
1. **Slew:** a one-pole filter with separate attack and release time constants in seconds, stepped once per frame with `dt = 1/fps`. Neutral when both are 0.
2. **Average:** the mean of the slewed values over the last `window` seconds (a ring buffer of per-frame values). Neutral when `window` is 0.
3. **Curve:**
   1. Map `in_min…in_max` to 0…1 and clamp.
   2. Apply the easing.
   3. Invert if set.

   Neutral with the default range, `linear` and no invert.
4. **Polarity and amount:** see "Effective value" above.

**Easings:** `linear`, plus the families `sine`, `quad`, `cubic`, `quart`, `quint`, `expo`, `circ`, `back`, `elastic` and `bounce`, each as `_in`, `_out` or `_in_out` (for example `cubic_in_out`). That's 31 easings in total, using the standard Penner definitions.

`back` and `elastic` overshoot 0…1 on purpose. Their output isn't clamped before the amount is applied; only the final parameter value is clamped to its range.

### Evaluation and state

- Once per frame, before any layer renders, all modulators are evaluated in a fixed order (layer ID, then parameter path, both sorted) to produce the frame's effective parameters.
- **Script parameters** receive their effective values through `params`.
- Slew and average hold state, so they're stepped per frame like scripts (`preview-playback.md`).
- **Seeking:** stateful stages **warm up** by simulating frames from `t − warmup` to `t`, where `warmup = 5 × max(attack, release) + window`, capped at 30 s. The result matches a continuous run to within float tolerance. Export always runs from frame 0, so it's exact.
- A parameter without a modulator is read directly. Nothing is evaluated for it, so it costs nothing.

### UI

- Every numeric parameter in the inspector has a modulation button.
- The button opens an inline editor with:
  - a source picker
  - the chain stages, collapsed when neutral
  - an easing dropdown with a small curve preview
  - a bipolar toggle
  - the amount
- A small live meter shows the shaped signal and the effective value.

## Acceptance criteria

- Opacity follows the bass with a snappy attack and slow release, as tuned in the inspector.
- A pulse LFO at rate 1 hits exactly on the beat grid.
- A bipolar sine LFO on rotation, with base 0° and amount 30°, swings between −30° and +30°.
- Random at rate 1 changes value once per beat. Smooth mode glides, and the same seed reproduces the same pattern.
- Seeking mid-track shows the same modulated values (within tolerance) as playing up to that point.
- A project with no modulators shows no per-frame modulation cost.

## Guardrails and tests

Implement these before the feature code:
- **#16 Seek equivalence:** a modulator with slew and average, warmed up after a seek to frame N, matches a continuous run from frame 0 to within ε. Reused for script re-simulate in `script-runtime.md`.
- **Unit tests:**
  - slew step response (attack and release times)
  - moving average
  - input range and invert
  - every easing hits its endpoints, `f(0) = 0` and `f(1) = 1`
  - unipolar and bipolar mapping
  - LFO phase against beats and first-beat offset
  - random determinism, and changes exactly at step boundaries
  - clamping and integer rounding
- **Determinism:** a fixed evaluation order (sorted keys), with no hash maps (guardrail #3).

## Implementation notes

Decided while building it (`crates/mvs-core/src/modulation`; the analysis side in `mvs-audio::analysis`; the pipeline in `mvs-render::pipeline`; the editor in `crates/mvs-app/src/inspector/modulation.rs`):
- **Data model.** `Modulator` serializes in the spec's field order, with every field defaulting (a missing `bipolar` is `false`, whatever the source). The source is tagged by `type`, and an audio source by `feature`. The v1 fixture was rewritten in that order (same schema, still v1) and now holds an audio, a band, an LFO and a random modulator. Loading and `SetModulation` refuse a path that isn't modulatable for the layer's content, and values the evaluation can't use: a rate below 1/64 beat, negative slew times, a window over 30 s, `in_min == in_max`, a band with `lo_hz ≥ hi_hz`.
- **Modulatable parameters** (`modulation::params`): the transform and opacity of every layer, an image's `blur` and `dim`, and a text layer's size, line height, offsets, outline width and shadow offset and blur. Each has the range its effective value is clamped to and a default amount for new modulators. The inspector takes its field ranges from the same table. Text weight stays an unmodulatable integer field, as the inspector core decided; integer rounding applies to scripts' integer params. Script params are modulatable through `content.params.<name>`, with the range the script declares (`script-runtime.md` → Implementation notes).
- **Shapes.** Sine is `0.5 + 0.5 sin(2πp)` (starts at the middle, rising), triangle is 0 at the period start and 1 halfway, saw rises from 0, reverse saw falls from 1, square is 1 for the first `width` of the period. Defaults: rate 1 beat, phase 0, width 0.5, decay 5. Random step `k`'s value is SplitMix64 of `SplitMix64(k) ^ seed`.
- **Band source:** the mean of the stored log-spectrum bands that overlap the range (`analysis::spectrum_mean`), so it costs no FFT. 0 when no band overlaps.
- **State.** `ModulationState` holds one filter per stateful modulator (slew or average not neutral), keyed by layer ID and path, iterated in that order. A step continues a filter from its last frame when the gap is within its warm-up, stepping the skipped frames too (they're cheap), so preview frame skipping doesn't make modulation drift. Otherwise, and whenever the source, slew, average, fps, tempo or head padding changed, the filter warms up fresh from `n − warmup`. The slew starts at the first input it sees. The average's ring buffer is summed when read, not kept as a running sum, so it has no rounding drift.
- **Drawing.** `FramePipeline::draw` asks `ModulationState::effective` for the frame's project: borrowed unchanged when no layer has a modulator, otherwise a clone with each modulated parameter at its effective value. A stateless modulator is evaluated at draw time, so editing it while paused shows at once; a stateful one uses its filter when it was stepped to that frame with the same settings, and warms up a temporary filter otherwise.
- **Seek tolerance.** Five time constants leave `e⁻⁵ ≈ 0.7 %` of a slew's starting error, so "within float tolerance" is really within 1 % of the amount. The #16 tests (`crates/mvs-core/tests/modulation.rs`) check the shaped share of each value to ε = 0.01. When the warm-up reaches back to frame 0, a seek is exact; the pipeline and export determinism tests rely on that.
- **Audio in preview and export.** `Scene` carries the analysis track (since the script runtime, as part of `mvs_audio::data::AudioData`; silent until it's computed: audio modulators read silence). The app resets the pipeline when the track arrives or is dropped, so filters warm up on the new data, and a draw after a reset is never skipped as unchanged. `ExportRequest` carries the track, and the export dialog waits for it while any modulator reads the audio. The export example computes it.
- **Editor.** The **mod** button sits at the right of each number field, highlighted while modulated, and opens rows under the field: source (with **remove**), the source's settings (band edges; LFO shape, rate with bar presets, phase, width for square, decay for pulse; random rate, seed with Randomize, smooth), the chain (one **shape…** button while slew, average and curve are all neutral), easing with a curve preview, invert, bipolar, amount in the parameter's units, and a meter with the shaped signal and effective value at the frame on screen. Drags are one undo step (`Document` merges repeated `SetModulation` on one path in a gesture). A new modulator gets the parameter's default amount, the source's default polarity and, for random, a seed derived from the layer seed and the path. Modulator seeds stay below 2²⁴, so the field stays narrow.
- **Rate field.** It goes from 1/64 beat to 128 bars (asked for by the user, 2026-11-13; the core has no maximum), with presets from 1/16 bar to 32 bars. A drag changes the rate by 1 % of itself per pixel, at least 0.01 beat, so both ends are in reach.
- Checked by eye under Xvfb (2026-11-10): a bass modulator's editor and meter, an LFO on rotation reading 29.8° at frame 7 (beat 0.47 of a 2-beat sine) with the text rotated to match, creating a random modulator on X, and undo.
