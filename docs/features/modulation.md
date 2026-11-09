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
  "curve": { "in_min": 0.0, "in_max": 1.0, "power": 1.0, "invert": false },
  "amount": 0.5
}
```

**Effective value** = `base + amount × shaped`, clamped to the parameter's range. Integer parameters are rounded after clamping. Only scalar parameters (numbers and integers) are modulatable in the MVP.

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
3. **Curve:** map `in_min…in_max` to 0…1 and clamp, then apply `x^power`, then invert if set.
4. **Amount:** scale and add to the base value.

### Evaluation and state

- Once per frame, before any layer renders, all modulators are evaluated in a fixed order (layer ID, then parameter path, both sorted) to produce the frame's effective parameters.
- **Script parameters** receive their effective values through `params`.
- Slew and average hold state, so they're stepped per frame like scripts (`preview-playback.md`).
- **Seeking:** stateful stages **warm up** by simulating frames from `t − warmup` to `t`, where `warmup = 5 × max(attack, release) + window`, capped at 30 s. The result matches a continuous run to within float tolerance. Export always runs from frame 0, so it's exact.
- A parameter without a modulator is read directly. Nothing is evaluated for it, so it costs nothing.

### UI

- Every numeric parameter in the inspector has a modulation button.
- The button opens an inline editor: source picker, chain stages (collapsed when neutral) and amount.
- A small live meter shows the shaped signal and the effective value.

## Acceptance criteria

- Opacity follows the bass with a snappy attack and slow release, as tuned in the inspector.
- A pulse LFO at rate 1 hits exactly on the beat grid.
- Random at rate 1 changes value once per beat. Smooth mode glides, and the same seed reproduces the same pattern.
- Seeking mid-track shows the same modulated values (within tolerance) as playing up to that point.
- A project with no modulators shows no per-frame modulation cost.

## Guardrails and tests

Implement these before the feature code:
- **New #16, seek equivalence:** a modulator with slew and average, warmed up after a seek to frame N, matches a continuous run from frame 0 to within ε. Reused for script re-simulate in `script-runtime.md`.
- **Unit tests:**
  - slew step response (attack and release times)
  - moving average
  - curve mapping, power and invert
  - LFO phase against beats and first-beat offset
  - random determinism, and changes exactly at step boundaries
  - clamping and integer rounding
- **Determinism:** a fixed evaluation order (sorted keys), with no hash maps (guardrail #3).

## Open decisions

The recommended choice is applied in this spec.

1. **Modulatable types:** scalars only. *Alternative:* colors too, for example hue or brightness modulation. That's better added with effects in Phase 2.
2. **Curve model:** in-range, then power, then invert. *Alternative:* a drawable curve editor, which is more UI work.
3. **Polarity:** sources are unipolar (0…1). For bipolar movement, use a negative amount or invert. *Alternative:* a per-modulator bipolar toggle that maps to −1…1.
