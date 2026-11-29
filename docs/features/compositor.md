# Compositor and image layer

_Roadmap: Phase 1 / `render` (compositor), `image-layers`_

## Goal

Render one frame of the project on the GPU, for any time and at any scale, the same way for preview and export. The image layer is the first layer type built on it.

## Behavior

### Spatial units

- **1 unit = 1 pixel at 1080p on the canvas's short side**, so `unit = min(width, height) / 1080` output pixels.
  - At 1920×1080 and 1080×1920 (vertical), 1 unit is 1 pixel.
  - At 4K, 1 unit is 2 pixels.
  - At ½ preview scale, 1 unit is 0.5 pixels.
- Layouts therefore survive changes to resolution and preview scale. Text sizes, blur radii, line widths and positions are all in units.
- **The origin is the canvas center**, `x = y = 0`, with y pointing down. This holds for layer transforms, and for script drawing with `meta.origin = "center"` (scripts default to the top-left, `script-drawing.md`).
- **Changing the aspect ratio** changes how many units are visible (16:9 is 1920×1080 units, vertical is 1080×1920), but never stretches anything, and content near the center stays in place.

### Frame pipeline

For frame time `t`:
1. Evaluate all modulators to get the effective parameters (see `modulation.md`).
2. For each enabled, visible layer, bottom to top:
   1. Render its content into a **layer texture** (RGBA16F, canvas size, premultiplied alpha).
   2. Run its effect stack by ping-ponging between two textures. The stack is empty in the MVP, but the plumbing exists. Filter layers (`filter-layers.md`) will use it: a layer's stack is the chain of `"layer"` filters above it, and a `"below"` filter filters the accumulator.
   3. Composite it onto the **accumulator** (RGBA16F) as a transformed quad: position, scale and rotation around the anchor. Opacity is multiplied by the fade factor.
3. Convert the accumulator to the **output texture** (RGBA8 sRGB) for display or readback.

Layer textures come from a pool and are reused between frames.

**Clipping** is a per-layer toggle (`compositing.clip`), on by default:
- **On:** the layer texture is canvas-sized, so content transformed past the edge is cut off.
- **Off:** the layer texture gets a margin of 50% of the canvas on each side, so content scaled down, rotated or moved in from outside stays intact. It costs 4× the texture memory, only for that layer.

### Color

- **Linear blending on (default):**
  - Image and color inputs are decoded from sRGB to linear when sampled, using `*Srgb` texture formats.
  - Blending happens in linear light.
  - The accumulator is encoded to sRGB on output.
- **Linear blending off:** values are treated as sRGB-encoded numbers throughout, with no conversion. This gives the classic look.
- Colors in the UI and in scripts are always sRGB. They're converted when the frame starts if linear blending is on.

### Blend modes

All on premultiplied alpha; `s` is the source and `d` is the destination.

| Mode | Color | Alpha |
|---|---|---|
| normal | `s + d·(1−sa)` | `sa + da·(1−sa)` |
| add | `s + d` | `sa + da·(1−sa)` |
| screen | `s + d − s·d` | `sa + da·(1−sa)` |
| multiply | `s·d + s·(1−da) + d·(1−sa)` | `sa + da·(1−sa)` |
| difference | `s + d − 2·min(s·da, d·sa)` | `sa + da·(1−sa)` |

### Image layer

- Supports PNG and JPEG, loaded with the `image` crate. Images are uploaded as sRGB textures with mipmaps, so downscaling is clean.
- **Fit modes**, all computed by a pure function `fit_rect(image_size, canvas_size, mode)`:
  - `contain`: the whole image is visible, with transparent bars.
  - `cover`: fills the canvas, cropping the overflow.
  - `stretch`: fills the canvas exactly, ignoring aspect ratio.
  - `blur_extend`: a `cover`-fitted copy, Gaussian-blurred (`blur`, default 40 units) and dimmed (`dim`, default 0.6), with the `contain`-fitted image drawn on top.
  - `mirror_extend`: `contain`, with the bars filled by mirror-repeat sampling of the image.
- `blur` and `dim` are modulatable.

### Preview scale and readback

- The whole pipeline renders at `canvas × scale`, with scale 1, ½ or ¼. The unit definition takes care of layout.
- **Readback for export** uses two staging buffers, mapped asynchronously, so the GPU renders frame `n+1` while frame `n` is read back.

## Implementation notes

Decided while building it (`crates/mvs-render`):
- **Modules:** pure, unit-tested math in `units` (unit and preview scale), `color` (sRGB ↔ linear, color preparation), `geometry` (placement, clipping, the layer transform) and `frame` (which layers a frame draws, with what fade). On the GPU (wgpu 30, eframe's version), `Compositor` clears a pooled RGBA16F layer texture, lets the layer's `LayerContent` draw, runs its `Effect` stack (ping-pong plumbing, empty in the MVP) and composites onto the accumulator; `Readback` double-buffers frames for export. `content::Fill` draws solid rectangles in units.
- **`cargo run -p mvs-render --example contact_sheet`** renders blend modes, transforms, clipping, units, fit modes and text for a check by eye. The GPU tests (#5, #10) run on lavapipe in CI.
- **Compositing is a shader pass per layer**, reading one accumulator and writing the other, so every blend mode, including multiply, uses the exact formulas above. Fixed-function blending can't express multiply's `s·(1−da)` term.
- **Layer edges are antialiased** by coverage: the distance to the layer texture's edge in output pixels, plus ½. The distance to a vertical edge scales with the layer's X scale and to a horizontal edge with its Y scale. An untransformed, clipped layer is copied exactly.
- **The output texture is `Rgba8Unorm`**, holding sRGB-encoded values. The shader encodes it (when linear blending is on), clamps to `[0, 1]`, and composites over opaque black, which is what export encodes.
- **Rotation is clockwise on screen** for positive degrees (y points down). The anchor is a fraction of the canvas, so `0.5, 0.5` is its center.
- **Layers with zero opacity, a zero fade or scale 0 on either axis are skipped.** A negative scale mirrors along that axis. Scale applies along the layer's own axes, before rotation (`geometry::layer_to_canvas`).

Image layer (`fit`, `image`, `image_layer`; loading in `crates/mvs-app/src/images.rs`):
- **`fit_rect` returns a placement:** the destination rectangle in units and the part of the image shown across it, in texture coordinates. `cover` crops by narrowing the texture coordinates, so its overflow never shows, even with clipping off. `mirror_extend` draws over the whole canvas with coordinates past `[0, 1]` and a mirror-repeat sampler.
- **`blur` is the Gaussian's standard deviation in units**, like CSS `blur()`. The backdrop renders at a power-of-two fraction of the canvas, so the blur needs at most 4 pixels of sigma there (`blur_plan`); 40 units at 1080p renders at 1/16 size. Its work textures are created per frame.
- **`dim` is how much the backdrop darkens:** its color is multiplied by `1 − dim`, so 0 leaves it unchanged and 1 makes it black.
- **Mipmaps are built on the CPU**, on the decoding thread: 2×2 averages in linear light, weighted by alpha. An image larger than the device's texture limit uploads from the first mip level that fits.
- **Images keep straight alpha in the texture** and are premultiplied after sampling, so filtering can fringe slightly at hard alpha edges.
- **One RGBA8 sRGB texture with two views:** the sRGB view decodes to linear for linear blending, the plain view passes the stored numbers through when it's off.
- **The app decodes each image on a background thread** and leaves the layer out of the frame until it's loaded; a failed load shows a message once.

## Acceptance criteria

- A 4:3 PNG on a 16:9 canvas looks correct in all five fit modes.
- A layout made at 1080p looks the same at 4K, at vertical 1080×1920 (centered content), and at ½ preview scale.
- Toggling linear blending visibly changes add and screen blends, and nothing else.
- Opacity, fades and transforms behave as specified.
- A layer scaled to 50% with clipping off shows content that was outside the canvas at 100%.

## Guardrails and tests

Implement these before the feature code:
- **#10 Reference images:** tiny 64×64 renders of each blend mode, with linear blending on and off, compared within a tolerance. This is the only place reference images are used.
- **#5 Determinism, render level:** render a 2-layer test scene at 160×90 twice and check identical frame hashes (lavapipe in CI).
- **Unit tests:**
  - `fit_rect` for all modes and aspect ratios
  - transform matrix (anchor, rotation, scale)
  - layer texture size and offset with clipping on and off
  - the unit-scale formula
  - sRGB ↔ linear conversion
- Not tested: wgpu itself, or image decoding.

Built: `fit_rect`, `blur_plan` and the mip chain have unit tests; `crates/mvs-render/tests/image_layer.rs` renders each fit mode on the GPU, checks colors with linear blending on and off, and renders a `blur_extend` frame twice for #5. The contact sheet example has rows for the five fit modes of a 4:3 image at 16:9 and 9:16.
