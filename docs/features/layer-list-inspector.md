# Layer list and inspector

_Roadmap: Phase 1 / `ui`: layer list; inspector core; time fields; text inspector. Project settings are a future idea (last section)._

## Goal

Build a project in the app instead of by hand: add, arrange, hide and remove layers, and edit every parameter of the selected one. Built as four sub-features, in the order below; each has its own roadmap line, branch and merge.

## Shared rules

- **Layout:** one resizable right-hand panel beside the canvas. The layer list is on top, the inspector below, with a draggable split. Width and split are kept in app settings.
  - The panel is hidden until the project has a song (or layers of its own, as a project saved without a song has). Opening a song starts a new project, so layers added before it would be lost; with Add disabled instead, the panel would have nothing to do.
- **Every edit is a command**, so it's undoable and sets the dirty flag.
  - A drag is one undo step (`begin_gesture` on drag start, `end_gesture` on drag stop), like the BPM field.
  - A text field (name, text content, hex color) is one undo step per focus: the gesture starts when it gains focus and ends when it loses focus or on Enter. The preview updates live while typing. In the multi-line text content, Enter adds a newline and Ctrl+Enter commits.
- **Selection** is a single layer, held by the app, not the document: not undoable, not saved.
  - Opening a project selects the topmost layer. A project with no layers has no selection.
  - There is no way to clear the selection by hand in the MVP (that comes with project settings).
  - If undo removes the selected layer, the selection is cleared, or moves as for Remove when other layers remain. Undoing the removal of the selected layer selects it again.
- **Shortcuts** are off while a text field has focus or a modal is open (as the app shell's are today).
- Multi-select, batch editing of the selected layers, and picking layers on the canvas are future ideas.
- **Copy and paste** use the system clipboard. Text fields take Ctrl+C, Ctrl+X and Ctrl+V. Messages can be selected with a drag (or a double-click on a word) and copied with Ctrl+C: the app's messages, the script error overlay on the preview, the inspector's script log and its error rows. An error shown only as `error` with a tooltip (a layer list row, the inspector's media row) is also written out in full in the inspector, where it can be selected.

## 1. Layer list

- **Order:** the top row is the topmost layer (the last array element).
- **Rows:** a `hide`/`show` text toggle · the name · a small grey type label (`image`, `video`, `text`, `script`; for a filter or shader layer, its filter's name in lower case, `filter-layers.md` → UI) · `error` when the layer's media can't be used, with the reason as a tooltip (a missing image file, or a text layer's font family that isn't installed and falls back). No icons. The selected row is highlighted; hidden layers are dimmed. The toggle sets `enabled` with `SetParam`.
- **Add…** is one button above the list, opening a menu of layer types: **Image…**, **Video…**, **Text**, **Script…**, **Filter ▸**, **Shader…** (media first, then generated content; no ▾ glyph). Filter ▸ and Shader… are in `filter-layers.md` → UI and → User shaders. Each item does what its own button did before (decided 2026-11-13, when video made a fourth). Script… picks a `.lua` file (`script-runtime.md`), and Video… is in `video-layer.md` → Adding and replacing.
  - **Where:** a new layer goes directly above the selected layer, or at the top when there's none, and becomes the selection.
  - **Add image** opens the file dialog (PNG, JPEG), one file at a time; cancelling adds nothing. The layer is named after the file stem (`bg` for `img/bg.png`) and covers the whole track.
    - If the project has no other image layer (disabled ones count; deleted ones don't), the fit is `cover`.
    - Otherwise the fit is `contain`, and the transform's scale (X and Y) is set once so the image shows at its own pixel size in output pixels: a 125×125 image on a 250×250 output gets 50 %, on 500×500 25 %. The size comes from the file header, without a full decode. It's an ordinary stored value afterwards, so a later output-size change keeps the image's size relative to the canvas. Preview scale never changes it.
  - **Add text** adds the model's default text layer ("Text", Inter Variable 96, centered) over the whole track, named "Text", and focuses the inspector's text field.
  - **Seed:** new layers get `seed: 1`.
- **Remove:** Delete, or a remove button on the selected row. No confirmation (undo restores it). The layer below becomes the selection, or the one above when there's none below, or nothing when the list is empty. When the list is empty, the panel shows only the Add… button.
- **Duplicate:** Ctrl+D, or a button. The copy gets a new ID, the same seed and everything else equal, goes directly above the original and becomes the selection. Its name gets a space and the first number no layer uses, continuing an existing suffix: `bg` → `bg 2`, `bg` again → `bg 3`, `bg 2` → `bg 3`.
- **Reorder** (each move is one `MoveLayer`): drag rows; Ctrl+↑/↓ moves the selection one step; Ctrl+PgUp/PgDn moves it to the top/bottom.
- **Rename:** double-click the name in the list (or the inspector's name field), one undo step, committed on Enter or focus loss.

## 2. Inspector core

- **Sections**, collapsible except the first. Timing and Compositing start collapsed (every layer has them, so the room goes to the layer's own content); Content starts open. Each keeps its open state across layers:
  1. **Layer:** name, enabled, seed (an integer field with a **Randomize** button, one undo step).
  2. **Timing** (sub-feature 3).
  3. **Compositing:** opacity, blend, clip, and the transform (x, y, scale, rotation, anchor x/y). Scale is one **Scale** field while **Link X and Y** is on (the default), and **Scale X** and **Scale Y** fields while it's off, for flips (−100 %) and squash and stretch.
  4. **Content:** the fields of the layer's type.
- **All supported properties and sub-properties are shown**, except `id`, `content.type`, `effects` (unused; filters are layers instead, `filter-layers.md`) and `modulation` (modulation adds its own UI).
- **Field types:**
  - Numbers are drag fields like the BPM field, clamped to what `Layer::validate` allows. Per-field drag speeds are the implementer's choice.
  - Distance fields (units): Ctrl-drag moves in steps of 10, five times faster than a plain drag, so large values don't need several drags.
  - Display units (stored values are unchanged): opacity, `dim`, scale and the anchors as **percentages**; rotation in **degrees**; distances (x, y, size, blur, offsets, outline width, shadow) in **units**.
  - Enums (blend, fit, align, anchor) are dropdowns. Booleans are checkboxes.
  - Colors: a swatch that opens egui's picker (with alpha) plus a hex field, both editing the same `#rrggbb[aa]`. A drag in the picker is one undo step.
  - **clear** beside a nullable value sets it to null. **reset** beside every other value restores the model's default for that field, disabled when the value already is the default. Text labels, not icons. Name and media paths have neither.
  - Each numeric field of a modulatable parameter is built through one helper, which adds modulation's **mod** button and editor (`modulation.md`). Timing values are not modulatable.
- **Image content:** fit, blur, dim, and the path shown read-only with **Replace…** (file dialog, one undo step; works for a missing file or a present one). A missing file shows the same `error` as the list row.
- **Script content**: the script path with Replace…, the seek mode, Reset, the runtime state, and the params the script declares (`script-runtime.md` → Implementation notes).

## 3. Time fields

Used by `timing.in`, `timing.out`, `timing.fade_in` and `timing.fade_out`. Times stay stored in seconds, so a later BPM change keeps every timing and only the labels change. A global option for the timing format is a future idea.

- **Positions** (in, out) use the transport's counting (1-based, no bar 0, `-1:4` precedes `1:1`) and show as `bar:beat.ff`, where `ff` is whole frames since the start of that beat. Frames per beat are often fractional (128 BPM at 30 fps ≈ 14.06), so `ff` never reaches the next beat.
- **Durations** (fades) use the same format 0-based: `0:0.00` is no fade, `0:2.00` two beats.
- **Typing:**
  - an integer is bars: `5` is bar 5 beat 1 for a position, 5 bars for a duration
  - digits with a colon are `bar:beat` or `bar:beat.frames`: `5:3`, `5:3.7`
  - digits with only a period are seconds (`83.25`)
  - every typed value is converted to seconds at the current tempo and snapped to the nearest frame
- **Dragging:** one beat per step, Shift one frame, Ctrl one bar. A drag keeps any offset from the grid (5:3.7 → 5:4.7). Fades don't go below 0.
- **Between frames:** a stored value that falls between frames (after an fps change, or from a hand-edited file) displays as the frame it falls in, rounding down, and stays unchanged until edited.
- **`out`** shows `null` when it's the project end, with a **clear** button. There's no separate "whole track" button.
- **Set to playhead** buttons beside in and out.
- All timing edits go through `SetTiming`.

## 4. Text inspector

The text fields other than the font came early, with the inspector core (Implementation notes); this sub-feature adds the font family dropdown.

- The text content is a multi-line field (Shared rules → text fields).
- **Font family:** a searchable dropdown (type to filter) of installed families, with Inter Variable (bundled) pinned at the top. Names show in the UI font.
  - The family list comes from a new `mvs-render` function over the same font database `has_family` uses, scanned on a background thread at startup so opening the dropdown never stalls.
  - A family that isn't installed stays selected: its name shows in red in the field, and as `<name> (not installed)` in red above the list, and the list row shows `error` (no icon glyphs: `DESIGN.md` → MVP UI).
- **Font files:** only installed families are offered. A layer that already uses a font file (hand-edited) shows the file path read-only; choosing a family switches it. Picking font files in the UI is post-MVP.
- The other fields follow the inspector core: weight, italic, size, line height, color, align, anchor, offsets, outline (enabled, width, color) and shadow (enabled, x, y, blur, color).

## Acceptance criteria

- **Layer list:** a project can be built from an audio file with image and text layers, reordered, hidden, renamed, duplicated and removed, without editing JSON; every one of those steps is undoable, a drag in the list is one step.
- **Layer list:** the first image added fills the canvas (`cover`); a second shows at its pixel size.
- **Inspector core:** every parameter listed above is editable; a slider drag is one undo step; reset returns a field to its default.
- **Time fields:** typing `5`, `5:3`, `5:3.7` and `83.25` lands on the expected frames; a BPM change afterwards leaves the layer's time unchanged.
- **Text inspector:** the family dropdown opens instantly with hundreds of fonts installed and filters as you type.

## Guardrails and tests

No UI tests (`WORKFLOW.md` → Testing). Unit tests for the pure helpers:
- list row ↔ array index mapping, the insert index, and the target index of each move (one step, top, bottom)
- the selection after Remove and after undo
- duplicate naming
- the native-size scale
- position and duration formatting and parsing (including before the first beat, fractional frames per beat, seconds input, frame snapping and rounding down between frames)

The #7 undo property test already covers the commands the UI issues. The implementer checks the panels by eye under Xvfb; the user checks them on Windows.

## Implementation notes

- No code chooses a seed yet; new layers use 1. **Randomize** needs a seed from the clock mixed through `mvs_core::rng`'s SplitMix64, behind one `new_seed()` function; the clock is banned by clippy's `disallowed_methods`, so it gets a local allow with the reason. It doesn't affect determinism: the seed is stored.
- **Layer list** (`mvs-app/src/layer_list.rs`): the panel returns `ListAction`s and `App::list_action` turns them into commands. The pure helpers (row ↔ index, `insert_index`, `move_target`, `selection_after`, `duplicate_name`, `native_scale`, `image_layer_name`) are unit tested.
  - One rule keeps the selection right after any layer command, undo or redo (`selection_after`): a single layer that appeared becomes the selection; otherwise it stays while its layer exists, or moves to the nearest remaining layer below, then above. So undoing any single removal selects the restored layer, not only the selected one's.
  - The selected row's **duplicate** and **remove** buttons ignore clicks for 0.5 s after the selection changes: they appear under the pointer when a click selects the row, and the second click of a double-click (rename) used to hit them.
  - The `error` label: an image's reason comes from `ImageCache::error` (no file, or the decode error); a text family is checked against `families::Families`, the background scan of `mvs_render::text::installed_families()`, which the text inspector's dropdown will reuse. No error shows until the scan is done.
  - The image size for the native-size scale comes from `mvs_render::image::dimensions` (header only). If the header can't be read, the layer is added at 100 % with a message.
  - The panel is 360 px wide by default (200–600) and holds only the list until the inspector lands.
  - Checked by eye under Xvfb, then by the user on Windows (2026-11-10): Add image's dialog, a second image at its pixel size, the font family `error`, and the other list actions.
  - **Add…** is an egui `menu_button` (2026-11-13), with a separator between the media items and Text, Script…. **Video…** was shown disabled until video clip layers landed (enabled 2026-11-13, `video-layer.md`). Checked by eye under Xvfb: the menu, the disabled item's tooltip, and Text adding a selected layer and closing the menu.
- **Inspector core** (`mvs-app/src/inspector.rs`): the panel returns `Edit`s (`Begin`, `End`, `Set(path, value)`, `Randomize`, `Replace`) and `App::inspector_edits` turns them into gestures and `SetParam`s on the selected layer.
  - Fields read the layer's JSON form by parameter path, the same paths `SetParam` takes. **reset** compares with `defaults_for(layer)`: `Layer::new` with seed 1 and the default content of the same type (so an image's reset fit is `contain`, its scale 100 %).
  - The split: the list is a resizable top panel (240 px by default) inside the right-hand panel, the inspector fills the rest and scrolls. Without layers, only the Add… button shows.
  - Gestures: a drag field from `drag_started` to `drag_stopped`; a text or hex field while it has focus (tracked by widget ID, checked before and after the fields each frame, so a field that disappears or loses focus to a click ends its step); the color picker while the pointer is held after a change. Widget IDs include the layer ID, so changing the selection ends any of them.
  - The hex field keeps what's typed while it's not a valid color yet, and applies each valid value live (lowercased).
  - **Randomize** uses `new_seed()`: the clock through SplitMix64, masked to 53 bits so the `f64` drag field shows it exactly. A hand-edited larger seed displays rounded but is stored unchanged until edited.
  - Ranges beyond `Layer::validate`'s: opacity and dim 0–100 %, image blur 0–500 u, text size 1–2000 u, line height 0.1–10×, weight 1–1000. Fields don't clamp a stored value outside their range until it's edited.
  - Ctrl-drag on a distance field: the DragValue runs at 2.5 u/px while Ctrl is held and each change snaps to the nearest multiple of 10, clamped to the field's range (`coarse_value`, unit tested). egui keeps its own full-precision value during the drag, so snapping the output doesn't stall it. Checked under Xvfb (2026-11-10).
  - **clear** came with the time fields: `timing.out` is the only nullable field so far.
  - The text fields came with the core (they needed its field types, and Add text focuses the text field with its text selected), except the font family dropdown, which came with the text inspector.
  - Checked by eye under Xvfb (2026-11-10): the split drag, a drag field and a picker drag each one undo step, a text field one step per focus with live preview, Ctrl+Enter, the hex field, reset, and the image section. Then by the user on Windows (2026-11-10), Replace… included.
- **Time fields** (`mvs-app/src/time_field.rs`, the Timing section in `inspector.rs`): the pure helpers (`Grid`, `format`, `parse`, `step`, `Field::set`) work in whole frames and are unit tested; the panel returns `Edit::Timing(Timing)` and the app applies it as `SetTiming`. `Document` folds a gesture's `SetTiming`s on one layer into one step, like `SetParam`.
  - A field is a button: drag 6 px a step (one beat; Shift a frame; Ctrl a bar), click to type (opened with the value selected; Enter or a click elsewhere commits, Esc cancels). Typing is one undo step, a drag one step per drag. Text that can't be read leaves the value unchanged, turns it red, and says why in the tooltip.
  - **Deviation from "snapped to the nearest frame":** a typed `bar` or `bar:beat` lands on the first frame at or after the beat (then `+ff` frames), the frame the field shows as that beat's `.00`. Nearest would put a beat that falls at 14.06 frames on frame 14, which shows as the previous beat's `.14`. Seconds snap to the nearest frame as specified.
  - Every edit stores a frame time (`n / fps`) and is kept valid: nothing below 0, in not past out, out not before in. A null out drags from the project end's first frame.
  - A beat step keeps the offset in frames, capped at the target beat's last frame (beats differ by a frame when frames per beat are fractional).
  - **Set to playhead** is a `playhead` button; reset (in, fades) sets 0, clear (out) sets null.
  - Checked by eye under Xvfb (2026-11-10): the values of the fixture project, typing `5:3.7` and `83.25`, an unreadable value, a drag, clear, and undo.
- **Panel until a song** (`is_started` in `app.rs`, unit tested): while the project has no audio and no layers, the right-hand panel is skipped, as are the transport panel with the timeline strip and Export (button and Ctrl+E; `preview-playback.md` → Window layout), so the preview takes the window and the top bar says `No song loaded`. It's the only way to add a layer, and the shortcuts only act on a selection, so no layer can be added without a song.
- **Copy and paste:** eframe was built without its `clipboard` feature (the workspace turns its default features off), so egui-winit fell back to a clipboard inside the app: copying worked between mvs's own fields and nowhere else. The feature adds arboard for the system clipboard (and smithay-clipboard on Wayland). egui's labels are selectable by default (`Style::interaction.selectable_labels`), and a drag can select across several labels, such as the log's lines.
  - `Fields::error_row` writes a message across the field column (monospace, error color, wrapped): the script's problem, and the media error of an image or of a script that has no problem row (an unreadable file).
  - No app shortcut uses Ctrl+C, Ctrl+X or Ctrl+V, and shortcuts are off while a text field has focus, so nothing competes with egui for them.
- **Text inspector** (`Fields::font` in `inspector.rs`, `families::matching`): an egui `ComboBox` whose popup holds a filter field (focused on open, cleared on close) above its own scrolling list, drawn with `show_rows` so only the visible rows are laid out. Each pick is one `SetParam` of `content.font` to `{"family": …}`; **reset** returns to Inter Variable.
  - The filter keeps a family when its name contains every typed word, ignoring case; Inter Variable is pinned first (`matching`, unit tested). Enter picks the first match. The list opens scrolled to the selected family. While the background scan runs, only Inter Variable is offered, with a note.
  - A missing family's tooltip says another font is used. (The spec first said ⚠; egui's bundled UI font has no such glyph, and the UI uses no icon glyphs.)
  - Names show in the UI font, so a family whose name is in a script that font lacks (CJK, for one) shows boxes for those characters.
  - A font file shows its path in the field, with the path in the tooltip; picking a family replaces it.
  - Checked by eye under Xvfb (2026-11-10): a missing family, a font file, filtering, Enter and a click to pick, the list opening at the selection, reset, and undo.

## Later: project settings

Not in the MVP (`ROADMAP.md` → Future ideas). Decided so far:
- A **Project** view in the inspector, shown when no layer is selected. Esc and a click on empty list space clear the selection to show it.
- **Output:** width and height (presets 1080p, 1440p, 4K, vertical 1080×1920, plus number fields; even values only, dragging by 2 and rounding odd typed values up, since H.264 4:2:0 needs them), fps (presets 24, 25, 30, 50, 60, plus a number field) and linear blending.
- **Padding:** head and tail, in the bar format as durations, stored in seconds.
- **Tempo:** BPM, first beat and `beats_per_bar`. BPM and first beat stay in the transport too.
- **Analysis:** the bass/mid and mid/treble crossovers in Hz.
- **Audio:** the path with Replace…, one undo step; the app re-decodes and re-analyses.
- Encoder and quality stay in the export dialog only.
