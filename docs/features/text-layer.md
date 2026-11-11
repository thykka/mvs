# Text layer

_Roadmap: Phase 1 / `text-layers`_

## Goal

Static text over the video, such as an artist and track title or a caption, with a font from the system or a file, styled, outlined and shadowed, timed and faded like any layer. The behavior is in `DESIGN.md` → Layers → Text; this records the data model and how it's built.

## Behavior

Content in `.mvs.json` (all fields optional, with these defaults):

```json
"content": {
  "type": "text",
  "text": "Text",
  "font": { "family": "Inter Variable" },
  "weight": 400, "italic": false,
  "size": 96.0, "line_height": 1.2,
  "color": "#ffffff",
  "align": "center",
  "anchor": "center", "offset_x": 0.0, "offset_y": 0.0,
  "outline": { "enabled": false, "width": 4.0, "color": "#000000" },
  "shadow": { "enabled": false, "x": 4.0, "y": 4.0, "blur": 6.0, "color": "#000000b3" }
}
```

- **`text`:** `\n` starts a new line. Lines never wrap.
- **`font`:** `{ "family": "<name>" }` for an installed family, or the bundled default, or `{ "file": "<media path>" }` for a TTF, OTF, WOFF or WOFF2 file. A file is media like an image: its path is relative to the project and rebased on "Save as".
- **`weight`** (100–900) and **`italic`** pick the face. Variable fonts, like the bundled one, use the weight axis.
- **Sizes and distances are in units** (`compositor.md` → Spatial units): `size` is the em size, `outline.width`, the shadow offset and `shadow.blur` (the Gaussian's standard deviation, like CSS) too. `line_height` is a multiple of `size`.
- **Colors** are `#rrggbb` or `#rrggbbaa`, sRGB.
- **The text block** is the widest line by the line count times the line height. `align` (`left`, `center`, `right`) lines the lines up inside it.
- **`anchor`** is one of `top_left`, `top`, `top_right`, `left`, `center`, `right`, `bottom_left`, `bottom`, `bottom_right`: that point of the block sits on the same point of the canvas, then moves by `offset_x`, `offset_y` (units, y down). So a `bottom_left` caption with offset `60, -60` keeps a 60-unit margin at any aspect ratio.
- **Layering:** the shadow is under the outline, the outline under the glyphs. The outline grows outward from the glyphs; the shadow is of the glyphs plus the outline.
- **Timing, fades, opacity, blend and transform** are the layer's, as for every layer. The transform applies on top of the anchor placement.
- **Missing media:** a font file that can't be loaded leaves the layer out of the preview, with a message once, and fails an export. An installed family that's missing falls back to another font.

## Implementation notes

Decided while building it (`crates/mvs-render`, `text` and `text_layer`; font files in `crates/mvs-app/src/media.rs`):
- **cosmic-text lays out and rasterizes on the CPU** (swash), into a mask at the render size, so text is crisp at every preview scale and output size. glyphon wasn't used: its glyph atlas buys speed for text that changes every frame, which static layers don't need, and it has to track the app's wgpu version.
- **The mask has three coverage channels**, read 1:1 in a small shader that colors them: red the glyphs, green the glyphs plus outline, blue the shadow. Colors aren't baked in, so they stay exact in both linear-blending modes and don't need a re-raster.
- **The outline** comes from a Euclidean distance transform of the glyph coverage (pixels at least half covered), with a one-pixel soft edge. **The shadow** is the outlined silhouette, moved by whole pixels and blurred by three box blurs that approximate the Gaussian, so it costs the same at any blur.
- **The mask is placed on whole texels**, so the anchor rounds to the nearest pixel.
- **Masks are cached** by everything that shapes them (not placement or colors) and the pixel scale, and dropped when no layer used them in a frame. Modulating `size`, `outline.width` or `shadow` will re-rasterize every frame; that's fine for captions but may need a faster path later.
- **Determinism:** the locale is fixed (`en-US`), and each font file gets its own copy of the font database, with the file's faces the only ones of its family, so other layers' fonts never change a layer's fallback or face choice. The same text, font and size give the same mask.
- **The bundled font is Inter Variable 4.1** (`crates/mvs-script/fonts/`, SIL Open Font License, with its license file), embedded in the binary and loaded before the system fonts. Its family name is `Inter Variable`. The system fonts are scanned once per process (`mvs_script::fonts::base_db`, shared with script text), the first time a frame draws text, which takes a moment once.
- Checked by the user on Windows: the bundled default and an installed family (Arial) render.
- **Masks are capped** at the device's texture size on a side; text larger than that is cut off at the right and bottom.

## Acceptance criteria

- A title and a caption look the same at 1080p, 4K, vertical and ½ preview scale (relative to the canvas).
- System fonts, a bundled default and TTF/OTF/WOFF2 files all render, with weight and italic.
- Outline and shadow look right over a busy background, in both linear-blending modes.
- Timing and fades work as for every layer.

## Guardrails and tests

- **Unit tests** (`text`, `text_layer`, core `project::text`): validation, anchor placement, raster cache keys, layout (line stacking, alignment, weight, size scaling), the outline width, the shadow offset and its preserved coverage, the distance transform against brute force, the box-blur approximation, font decoding, and file fonts shadowing an installed family.
- **GPU tests** (`crates/mvs-render/tests/text_layer.rs`): through the frame pipeline, white text stays white with linear blending on and off, anchors and whole-pixel offsets move the ink exactly, outline and shadow land where they should, and the same project renders the same frame twice (#5).
- **#5 at the export level:** the export determinism test's project has a text layer.
- **#7 and #8:** the undo property test generates text layers and text edits, and `project_v1.mvs.json` has a text layer with a file font, outline and shadow.
- The contact sheet example has a text row.
