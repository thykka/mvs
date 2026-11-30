# Project settings

_Roadmap: Future ideas / project settings, in three stages. Designed with the user on 2026-11-30; this replaces `layer-list-inspector.md` → Later: project settings._

## Goal

Edit the settings saved with the project (output, padding, tempo, analysis, audio) in the app instead of by hand, in a **Project** view of the inspector. App settings stay in the Settings window (`project-model.md` → App settings); encoder and quality stay in the export dialog.

## Stages

1. **The Project view**: selection, info block, and the Output, Padding, Tempo and Analysis sections. Almost all UI work: every one of these settings is already read live (below).
2. **Audio Replace…**: swapping the song inside a project.
3. **Negative padding** as a trim of the song's start or end. Designed when it comes up.

## Behavior

### Selecting the project (stage 1)

- The layer list ends with a **Project settings** row, below the layers (everything is built on it), scrolling with them. Selecting it shows the Project view in the inspector. Changed after the user tried it (2026-11-30): it was at the top and showed the file name.
- Selection stays `Option<LayerId>`: `None` *is* the Project row. So an empty project, removing the last layer, and an undo that removes the last layer all land on the Project view with no extra rule.
- The row is styled like a layer row, with no hide toggle, drag handle or buttons. Its label is always "Project settings".
- **Keys:** Delete, Ctrl+D, S and the Ctrl+arrow moves do nothing while it's selected. (Up/Down moving the selection was planned here, but the list has no such keys for layers either; it comes with them, if ever.)
- **No deselect gesture.** Esc and a click on empty list space don't change the selection (this drops the earlier plan for them).
- Opening a project still selects the topmost layer (`layer-list-inspector.md` → Shared rules).

### Info block (stage 1)

Read-only, at the top of the Project view, always shown:
- duration, in the bar format and as m:ss
- audio length, sample rate and the file's channel count (`6 channels, mixed to stereo`: decoding always downmixes)
- frame count
- the project file's full path, selectable for copying (`layer-list-inspector.md` → Copy and paste)

The top bar's path label (and its `No song loaded` text) is removed; the window title still names the file.

### Sections (stage 1)

The inspector's collapsible section headers, all open at first; whether each is open is kept for the session, not saved.

- **Output**
  - Size: a preset picker (1080p, 1440p, 4K, vertical 1080×1920) showing **Custom** when the size matches none, plus width and height fields. Even values only: drags step by 2, and odd typed values round up (H.264 4:2:0 needs them).
  - fps: a preset picker (24, 25, 30, 50, 60), **Custom** when none matches, plus a number field.
  - Linear blending: a checkbox.
  - Changing the aspect does nothing to layers: units follow the short side, so content stays centered and the frame crops or extends around it.
- **Padding**
  - Head and tail, in **seconds with millisecond precision** (`1.250 s`), not the bar format, so steps can be finer than a frame. Drag: 10 ms per pixel, Shift 1 ms, Ctrl one beat. Typing takes a plain number of seconds. Minimum 0 (negative is stage 3).
  - A head-padding change also shifts every layer's `in` and `out` by the same amount, in the same undo step (`Batch`), so layers stay on the song. A layer whose `in` is 0 keeps it, so a background still covers the padding; an `out` of `null` (project end) stays `null`; nothing goes below 0. The grid and keyframes need nothing: `first_beat` is in audio time and keys are in beats, so they already follow the song.
  - Tail padding never shifts layers. A layer whose `out` lands past the new end is cut off by the end, as today.
- **Tempo**
  - BPM (the same widget as the transport's field), first beat in seconds of audio time with the same millisecond steps as padding, and `beats_per_bar`: an integer drag field, 1 to 16, default 4.
  - No Beat 1 here button: the transport has it, and the view doesn't duplicate actions.
  - Changing `beats_per_bar` moves bar lines and script `bar` phases; that's expected and needs no warning.
- **Analysis**
  - The bass/mid and mid/treble crossovers: Hz drag fields on a log scale (about 1 % per pixel), each with a reset to 250 Hz and 4 kHz. They **may cross**: if the user wants them crossed, so be it, so `validate()`'s `bass_mid < mid_treble` rule is relaxed to both being positive.

### Side effects

- **Re-analysis waits for the gesture.** fps, head padding and the crossovers start a full re-analysis when they change. While a gesture is open (`History::in_gesture`), `sync_audio` doesn't restart it; the value still applies live, and analysis runs once when the drag ends.
- **Scripts restart** when an output size or fps edit ends (all script layers, once): their simulated state was built at the old values, and a Pixel-mode buffer keeps its old size otherwise.
- Every other setting is already read each frame (render targets, frame count, audio padding, tempo, linear blending), so nothing else needs plumbing.

### Audio Replace… (stage 2)

- An **Audio** section with the song's path and a **Replace…** button. One undo step.
- Only `audio.path` changes: tempo, padding and layers stay. If the new song is shorter, layers past the new end are cut off by it; `out = null` layers follow the new end.
- The app reloads the song whenever `audio.path` differs from the one loaded, as `sync_audio` already does for padding. So Replace…, undo and redo share one path. This generalizes the decode step of `App::open`, rather than adding a second loader. Decoding shows progress in the transport, as on open.

## Acceptance criteria

- Stage 1: every field edits the project through `SetProjectSetting` (or a `Batch` with layer timings, for head padding), one undo step per gesture, and the preview follows live.
- A drag on fps, head padding or a crossover starts one re-analysis, when it ends.
- After a head-padding change, each layer starts at the same point of the song as before, except layers starting at 0.
- After an output size or fps change, script layers have restarted.
- Stage 2: Replace…, undo and redo each leave the loaded song matching `audio.path`.

## Implementation notes

Stage 1 (`ui/project-settings`, 2026-11-30):
- **Core** (`mvs-core`): `Timing::follow_song` and `Project::head_padding_change` build the head padding command from the project as it was when the drag began (`App::gesture_base`), so a drag past 0 and back restores what it cut. Each step has the same shape (every layer, changed or not), and `Document` now coalesces repeated batches of the same targets in a gesture (`history::same_target`), so the drag keeps one inverse. That also slims the history of earlier batch drags, such as a video's trim. `validate` takes crossed crossovers; analysis handles them (the mid band collapses to a point).
- **App:** `project_view.rs` draws the view and reports `ProjectEdit`s, which `App::project_edits` turns into commands. What the view shares with the inspector moved to `form.rs`: the row layout, a drag's gesture (`drag_edits`), Ctrl-drag steps (`CoarseDrag`), the reset button, and the BPM field the transport also uses. Resets look defaults up by path in `Project::default()`'s JSON, as the inspector's do. Number fields apply a typed value on commit (`update_while_editing(false)`), so a half-typed width or fps never reaches the project, and a typed head padding moves the layers once, from where they were. The decoder now keeps the file's channel count (`DecodedAudio::source_channels`).
- **Beyond the spec, agreed by the user (2026-11-30):** reset buttons on every field; a clipped video's `source_in` moving with head padding; batches coalescing in every gesture; crossovers held to 20 Hz–20 kHz; Ctrl-drag on seconds snapping to whole beats from 0, as the inspector's Ctrl-drags snap to multiples. `sync_audio` skips starting a re-analysis while a gesture is open. Script layers restart through `FramePipeline::restart_script`, after an edit of `RESTART_PATHS` ends.
- **Checked under Xvfb** (2026-11-30): the Project row and view, a head padding drag (the layer stays on its bar; one Ctrl+Z restores both), typed head padding (3, then 0.5: the layer stays on its bar), a typed odd width (1081 becomes 1082), the vertical and 1440p presets (the canvas follows, and a script layer restarts: its `init` saw the new `W`), and a crossover drag. Not checked on Windows.

## Guardrails and tests

- Unit tests: the head-padding batch (shift, `in = 0` kept, `null` kept, clamp at 0, a clipped video's `source_in`, undo in one step); a batch drag keeping one inverse; the even-size rounding and presets; the relaxed crossover validation.
- Stage 2: a test that undo of a replace restores the old path (the reload itself is app code, untested like other UI).
