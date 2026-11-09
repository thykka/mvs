# Modulation

_Roadmap: Phase 1 / `modulation` (sources, chain)_

## Goal

Any numeric parameter can follow the audio or the tempo through a shapeable signal chain. Parameters without modulation cost nothing.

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
| `lfo` | `shape` (sine, triangle, saw, square, pulse), `rate` in beats (for example 0.25, 1 or 4), `phase` 0…1, `width` for square, `decay` for pulse. The phase comes from `beat(t) / rate` (`project-model.md`). |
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
