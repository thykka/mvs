# Keyframes

_Roadmap: Phase 1, five items built in order: `modulation` keyframe core, `ui` keying in the inspector, `modulation` keyed rate, `timeline` key rows in the strip, `timeline` editing keys in the strip. Designed with the user in an interview, 2026-11-13._

## Goal

Animate parameters by hand, and change how strongly a modulator acts over the song: a bass modulator that only kicks in after the drop and rests during the breakdown. Parameters without keys cost nothing.

## Behavior

### What can be keyed

- **Layer parameters:**
  - Every number and integer parameter that `modulation::params` lists, script number params included.
  - Colors: text `color`, `outline.color`, `shadow.color`, and script `color` params.
  - Bools: the layer's `enabled`, `compositing.clip`, text `italic`, `outline.enabled`, `shadow.enabled`, and script `bool` params. Not `transform.scale_linked`, since it chooses which stored field applies.
- **Modulator fields:** `amount`, and the `rate` of LFO and random sources.
- Not keyable: text, choices, timing, the source type and the other modulator fields (see Future work).
- A keyed `enabled` gives a layer several on/off stretches within its in/out range.

### Data model

A layer's `keyframes` maps a parameter path to a list of keys sorted by time, next to `modulation`:

```json
"keyframes": {
  "compositing.opacity": [
    { "beat": 0.0, "value": 0.0, "ease": "linear" },
    { "beat": 64.0, "value": 1.0, "ease": "hold" }
  ],
  "modulation.compositing.transform.rotation.amount": [
    { "beat": 124.0, "value": 0.0, "ease": "hold" },
    { "beat": 128.0, "value": 40.0, "ease": "hold" }
  ],
  "content.color": [
    { "beat": 32.0, "value": "#0050ff", "ease": "cubic_in_out" },
    { "beat": 36.0, "value": "#ffd000", "ease": "linear" }
  ]
}
```

- **Paths:**
  - Layer parameters use their usual paths (`project-model.md` → Parameter paths).
  - Modulator fields use `modulation.<parameter path>.amount` and `modulation.<parameter path>.source.rate`.
- **`beat`** is in project beats (`Tempo::beat_at`), absolute in the project rather than relative to the layer. Keys placed on the drop stay on it when the BPM or first beat is corrected. Beats before the first beat are negative.
- **`ease`** shapes the segment from this key to the next one:
  - `hold`, `linear`, or one of the 31 Penner easings from `modulation.md`.
  - A bool key's ease is always `hold`.
  - The last key's ease is kept but unused.
- **Two keys of one path can't share a frame.**
- **The stored parameter value** is "the value when not animated". It's ignored while its path has keys, and used again once the last key is removed.
- Edits go through a new `SetKeyframes { layer, path, Option<Vec<Key>> }` command. The command refuses:
  - a path that isn't keyable for the layer's content
  - a value of the wrong type
  - unsorted keys, or two keys on one frame

  Number values are clamped to the parameter's range when they're entered.
- **Orphans:**
  - Removing a modulator removes the keys of its fields in the same undo step.
  - Keys on a script param the script no longer declares, or now declares with another type, stay in the file and are ignored. They come back to life with the param, the same rule modulators follow (`script-runtime.md` → Modulation).

### Evaluation

Per frame, for each keyed path:
1. **Find the segment.** Before the first key and after the last, the value holds. A single key is a constant.
2. **Time.** A key at beat *b* takes effect on the frame containing *b*. Interpolation runs in frame time between the keys' frames, so the result is the same in preview and export.
3. **Interpolate.** Map the position in the segment to 0…1, apply the segment's ease, then blend:
   - numbers: linearly, and integers are rounded afterwards
   - colors: in **OKLab**, with alpha blended linearly, and the result converted back to `#rrggbbaa` sRGB
   - bools: they hold

   `back` and `elastic` may overshoot. The result is clamped to the parameter's range, as modulation does.

**Order:** keys first give the parameter's base value. Modulators read their keyed `amount` and `rate` at the same frame. Modulation then adds on top of the base, and the result is clamped (`modulation.md` → Effective value). While `scale_linked` is on, Y follows X's keys as it follows X's modulator.

**Keyed amount.** A modulator whose amount is keyed to 0 still steps its slew and average, so it doesn't jump when the amount comes back.

**Keyed rate.** The source's phase becomes the integral of `1 / rate` over beats, so changing the rate speeds the LFO up or slows it down without a jump:
- The rate is interpolated in **log space**, so going from 4 beats to 1 beat passes 2 halfway.
- The phase accumulated by each key is computed once when the keys change. Within a segment, it's integrated with a fixed step count.
- The source stays a stateless, deterministic function of `t`, so seeks and export stay exact.
- Random uses the same accumulated phase for its step `k`.
- Without rate keys, the phase stays `beat / rate`, as today.

**Script layers.** Scripts receive keyed values through `params`, like modulated ones. While a script layer's keyed `enabled` is off, only its drawing is skipped and `update` keeps running. The layer comes back where it would have been, and its state never depends on visibility keys.

**Cost.** `FramePipeline::draw` resolves keys in the same step that builds the frame's effective project for modulation. A layer with no keys is read directly and costs nothing.

### Inspector

- **Key button:** each keyable field gets one, next to **mod** for number fields. Color pickers and checkboxes get it too.
  - It's hollow while the path has no keys and amber while it has keys. It's filled while the playhead is on a key.
  - Clicking it adds a key at the playhead with the value shown, or removes the key under the playhead.
- **◀ ▶** buttons jump the playhead to the path's previous and next key.
- **Ease row:** while the playhead is on a key, a row under the field offers that key's ease to the next key. It uses the modulation editor's dropdown and curve preview. Bools have no ease row.
- **Auto-key:** editing the field of a keyed path adds a key at the playhead's frame, or updates the key that's there. Each gesture is one undo step, like a slider drag now.
- **Displayed value:** while a path has keys, its field shows the keyed value at the playhead, not the stored value.
- **Modulator fields:** the **mod** editor's amount and rate fields have their own key button, ◀ ▶ and ease row.

### Timeline strip

- **Layer rows:** each layer row gets an expander, collapsed by default.
  - Collapsed, the row shows a diamond at every frame where any of the layer's paths has a key.
  - Expanded, one 16 px row per keyed path follows, named after the parameter (for example "Rotation · mod amount").
- **Value line:** each path row draws its keyed value over time, normalized to the parameter's range. Bools show as a step line, and colors as a color strip. It's for drawing only.
- **Selecting:**
  - A click selects a key, and Shift-click adds to the selection.
  - A drag on an empty part of a path row draws a box selection.
  - A drag on an empty part of the layer row pans, as now.
  - Clicking a collapsed row's diamond selects every key at that frame.
- **Moving:** dragging moves the selected keys together. They snap to frames, or with **Ctrl** to the nearest beat's first frame, as the in/out bars do. One drag is one undo step. A key that lands on a frame holding a key of the same path replaces it.
- **Delete** removes the selected keys.
- **Double-click** a key to put the playhead on it, so the inspector shows its value and ease row.
- **Right-click** opens the ease menu for the selected keys.

## Acceptance criteria

- A bass modulator on rotation stays still until the drop and swings after it: its amount is held at 0, then keyed up on the drop's bar. Correcting the first beat afterwards keeps the change on the drop.
- Keying a pulse LFO's rate from 1 beat to 1/4 over 8 bars speeds it up smoothly, with no jump in the shape.
- Opacity keyed 0 → 1 with `cubic_in_out` over a bar plays the eased fade, and a seek into the middle shows the same value as playing up to it.
- A blue → yellow color key blends in OKLab: its midpoint matches a reference OKLab mix to within 1/255 per channel, without sRGB's dark, desaturated middle.
- A layer's `enabled`, keyed off and on twice, hides and shows it on those frames. A script layer hidden this way comes back mid-animation.
- In the inspector, scrubbing and dragging a keyed field blocks out an animation, with one undo step per drag.
- In the strip, keys can be selected, dragged with frame or beat snapping, deleted and re-eased.
- A project without keys shows no per-frame cost.

## Guardrails and tests

Implement these before the feature code:
- **Unit tests:**
  - evaluation at, between, before and after keys, and with a single key
  - `hold`, and an easing per segment
  - integer rounding, and clamping after overshoot
  - bools holding
  - OKLab blending hits both end colors exactly, and alpha blends linearly
  - beat → frame snapping, so a key between frames takes effect on the frame containing it
  - `SetKeyframes` refusals (path, type, order, shared frame) and undo
  - removing a modulator removes its keys
- **#16 Seek equivalence**, extended: an LFO with keyed rate matches, after a seek, a continuous run, and its phase integral matches a fine-stepped sum to within ε. A stateful modulator with keyed amount matches a continuous run as modulation's tests do.
- **Determinism:** keys are kept in sorted lists and the map is sorted by path (guardrail #3). The export determinism test gets a project with keys.
- **Round-trip:** a project with number, color, bool and modulator-field keys saves and loads unchanged.

## Implementation notes

The keyframe core (`crates/mvs-core/src/modulation/keyframes.rs`; the command in `project::command`; script params in `mvs-render::scripts`), decided while building it:
- **Data.** `Layer::keyframes` is a `BTreeMap<String, Vec<Key>>` after `modulation`, always written (`{}` when empty), so the v2 schema stays: older files load with no keys. The v2 fixture now holds number, color, bool, script-param and modulator-amount keys. A key's `value` is untagged JSON (number, bool or `#rrggbb[aa]` string), and `ease` is `hold` or an easing name (`Ease`). Colors are output as `#rrggbbaa`, except at a key, where the key's own string is used.
- **Keyable paths** (`keyframes::kind`): every number in `modulation::params`; `enabled` and `compositing.clip`; text `italic`, `outline.enabled`, `shadow.enabled`, `color`, `outline.color`, `shadow.color`; any `content.params.<name>` of a script layer; and `modulation.<path>.amount` while that modulator exists. Script param keys only need to share one type in the core, since the script declares the type: the runtime ignores keys that don't match the declaration and clamps numbers to the declared range. `modulation.<path>.source.rate` is keyable while that modulator's source is an LFO or random.
- **Checks.** Loading and every command check path, types, finite values and strictly increasing beats. Only `SetKeyframes` refuses two keys on one frame, because a later tempo or fps change can legitimately put two keys on one frame; evaluation then takes the later one. So undo needs a command that can always put old keys back: `SetKeyframes`'s inverse is `RestoreKeyframes`, the same command without the frame check. An empty list removes the path, as `None` does. Numbers are clamped to the parameter's range and bool eases set to `hold` on entry.
- **Orphans.** `SetModulation { None }` also removes every `modulation.<path>.*` key, and returns a `Batch` that restores the modulator, then its keys. A loaded file with keys on a modulator it doesn't have is refused, like any other unkeyable path.
- **Frames.** A key's frame is `floor(time_at_beat(beat) × fps)` (`time::frame_containing`), signed, so keys before the project start keep their order and spacing.
- **OKLab** (`color::mix_oklab`) uses Björn Ottosson's published matrices in f64. They round-trip sRGB to about 1e-6. The blue → yellow test's reference midpoint, `#87a2ba`, was computed separately in Python.
- **Pipeline.** `ModulationState::effective` resolves keys (`keyframes::resolve`) on each layer of its clone, then applies modulation with the keyed amount (`eval::keyed`). It still borrows the project when no layer has keys or modulators. `reading` uses the keyed base and amount too. Script params get their keyed value before modulation in `param_values` and `declared_reading`.
- **Script visibility.** A script layer runs while its stored `enabled` is on *or* `enabled` is keyed (`keyframes::runs`), and draws only on frames where the keyed value is on (`keyframes::enabled_at`). The pipeline test `a_script_hidden_by_keys_keeps_updating_and_sees_keyed_params` checks that the script comes back with the frame count it would have had.
- **Inspector** (`crates/mvs-app/src/inspector/keys.rs`), decided while building it:
  - The inspector computes the new key list and sends it as `Edit::Keys`, which the app applies as `SetKeyframes`; ◀ ▶ send `Edit::Seek`. The list functions (`keyed`, `toggled`, `neighbor`, `with_ease`) are pure and unit-tested there.
  - The fields read a clone of the layer with `keyframes::resolve` applied at the playhead's frame, and script params through `scripts::keyed_param`, so every field shows its keyed value without its own code. `Fields::set` sends an auto-key instead of a `SetParam` whenever the path has keys, so drags, the color picker, the hex field and **reset** all key the playhead's frame. Reset on a keyed path keys the default.
  - A key added on frame *n* gets the beat at the frame's start (or its middle, if rounding put that beat in frame *n − 1*). A new key takes the ease of the key before it, so a run of held keys stays held; a first key is `linear`.
  - ◀ ▶ show only while the path has keys. A key before the project start is reached at frame 0.
  - The mod editor's amount row keys `modulation.<path>.amount`; while it's keyed, the field shows and edits the keyed amount.
  - Dragging a keyed field while playing keys each frame the playhead passes, like recording. Not designed; it fell out of auto-key at the playhead.
  - The layer list's show/hide button still sets the stored `enabled`, which is ignored while `enabled` is keyed.
  - Checked by the user in the running app with complex use cases, 2026-11-13: nothing came up.
- **Keyed rate** (`crates/mvs-core/src/modulation/rate.rs`), decided while building it:
  - `Clock` is the source's phase as a function of the beat: `beat / rate` without keys. With keys, each key's point sits on the beat at the start of its frame, and the phase each key has accumulated is computed when the clock is built. Before the first key the phase is `beat / rate₀`, so it starts continuous with the first key; after the last key the rate holds.
  - "Computed once when the keys change" became once per evaluation: `Clock::of` is built per `signal` call, and once per filter (warm-up included), not per frame. Building it costs a 64-step integral per key, which only projects with rate keys pay.
  - Within a segment the phase is integrated with Simpson's rule over 64 intervals; a held segment is exact. Elastic snaps to its end value, so its rate steps by about 2⁻¹⁰ at the key and the integral is off by about 1e-4 periods there; the tests allow 1e-3 periods, invisible.
  - Rates below `MIN_RATE` (from `back` or `elastic` overshoot, or entered) are clamped to it; `SetKeyframes` refuses a rate that isn't positive and clamps the rest.
  - A filter's inputs include the rate keys, so editing them starts slew and average fresh, as other source changes do. `ModulationState::shaped` now takes the layer, for its keys.
  - Orphans: `SetModulation` drops every `modulation.<path>.*` key that's no longer keyable in the same undo step, so switching a source to audio drops its rate keys (switching between LFO and random keeps them). A loaded file with rate keys on an audio source is refused, as amount keys on a missing modulator are.
  - Inspector: the mod editor's rate row has the key button, ◀ ▶ and ease row; while keyed it shows the log-interpolated rate at the playhead, and drags and presets key it.
  - Checked by the user in the running app, 2026-11-13: works well. It asked for slower rates, so the rate field now reaches 128 bars (`modulation.md` → Rate field).
  - Tests: `rate.rs` (log-space interpolation, phase integral against a fine sum and continuity at keys, frame snapping, clamping), `project::command` (refusals, clamping, orphans), `tests/modulation.rs` (#16 seek equivalence with a keyed rate, and the pulse acceptance: 96 / ln 4 periods over the ramp, each shorter than the last). The v2 fixture and the export determinism project hold rate keys.
- **Key rows in the strip** (`crates/mvs-app/src/key_rows.rs` for the layout, names and sampling, unit-tested; `strip.rs` draws), decided while building it:
  - The expander sits at a fixed 6–16 px from the strip's left edge, on every layer row with keys, so it stays reachable when panned and doesn't collide with an in edge at the left edge (grabbed within 4 px). It's amber, on a small dark backing; the layer's name moves right past it. Expansion is kept per layer in the strip and isn't saved; a layer whose last key goes away collapses.
  - Path rows follow the inspector's order, with a modulator's amount and rate rows right after their parameter. Names are the inspector's ("Outline width", "Rotation · mod amount", "Rotation · mod rate"); a script param row is named after the param; linked scale is "Scale".
  - Diamonds are amber with a dark outline, on each frame a key takes effect on (`key_frame`). Collapsed, the layer row shows the union of its paths' frames; expanded, the layer row shows none and each path row shows its own.
  - **The value line is fitted to the keys' values, not the parameter's range** (deviates from the spec): most ranges are unbounded (position, rotation, amount) or far wider than an animation (text size to 2000, blur to 500), so a line fitted to the range would be flat. Numbers are clamped to the parameter's range first, as evaluation does; all-equal keys sit in the middle. A rate's line follows its log-space interpolation (`Clock::rate`), fitted in log space. Bools draw as a step line, colors as a strip, merged into one rectangle per run of equal columns.
  - The line is sampled once per pixel column at the frame under the column's middle, so a project without expanded rows samples nothing. Clicking a path row selects its layer.
- **Editing keys in the strip** (`crates/mvs-app/src/key_edit.rs` for the selection and the new key lists, unit-tested; `strip.rs` for input), decided while building it:
  - A selected key is `(layer, path, frame)`: a path has one key per frame, so the frame names it across edits. The selection can span layers. It drops keys that are gone (undo, inspector edits) and is cleared when the layer selection changes outside the strip (the layer list), so Delete there still removes the layer. Selected diamonds are white and a pixel larger.
  - Clicking a diamond selects it, Shift-click adds, and clicking anything else without Shift clears the selection. A collapsed row's diamond stands for every key of the layer on that frame. On a layer row, an in/out edge wins over a diamond within its grab distance; expanding the row reaches that key.
  - Dragging a diamond (selecting it first if it isn't) moves the selection. The grabbed key's frame follows the pointer, snapped to frames or with Ctrl to the nearest beat's first frame, and every selected key moves by the same frame count, landing on its new frame's beat (`beat_of_frame`, now signed and shared with the inspector). The selection follows a step on the next frame, once the app has moved the keys: switching it in the same frame drew the moved keys amber for a frame, so a slow drag blinked (reported by the user). Each step moves from the key lists as they were at the press, so a key passed over during the drag comes back; one landed on at release is replaced. Keys may move before the project start.
  - A box drag on an empty part of a path row selects the diamonds inside it on every row it covers, collapsed layer rows included; Shift adds to the selection.
  - **Delete** goes to the selected keys before the selected layer (the app's shortcut). Delete, a move and an ease change are each one undo step, through the gesture that in/out drags use (`StripAction::BeginGesture`).
  - Right-click on an unselected diamond selects it; the ease menu then sets the ease of every selected key except bools, with the current one checked when they share it. It doesn't show for a selection of bools only.
  - Checked by eye under Xvfb with `xdotool`, 2026-11-13: select, Shift-select across layers, drag of two keys on two layers and its single undo, Ctrl-drag onto a beat line, the ease menu, double-click, Delete, and box select over two rows.
  - Checked by the user in the running app, 2026-11-13: works, after the drag blink fix.
- **Tests.** The unit tests listed above are in `keyframes/tests.rs`, `color.rs` and `project::command`. `tests/project.rs` generates `SetKeyframes` for the undo guardrail. `tests/modulation.rs` seeks a slewed modulator with a keyed amount. The export determinism project has scale, amount, `enabled` and color keys.

## Decided after building

- **Dragging values in the strip (Q17).** The MVP draws the value line only. The user had leaned towards also dragging a selected key up or down to change its value, which would be a mini graph editor. After trying the strip's key editing, the user moved it to the graph editor (2026-11-13). Until then, values are edited in the inspector.

## Future work

Agreed out of scope for the MVP:
- Bezier handles, and a graph editor. Dragging key values up or down belongs to the graph editor (Q17).
- Choosing the color space per parameter (OKLCH, HSV) instead of OKLab only. Not per segment.
- Key times relative to the layer's in point, chosen by the user per parameter or per layer. Meanwhile keys stay in absolute beats, and dragging a layer's body shifts its keys with it, or leaves them with Shift (`video-layer.md` → Timeline, 2026-11-13).
- Copying and pasting keys.
- Scaling the values of selected keys, for example to retune a keyed amount at once.
- Keying other modulator fields (phase, curve range, slew, and so on), and script choice params.
- Alt-drag on a keyed field to offset every key.
