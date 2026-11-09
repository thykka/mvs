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
- **The origin is the canvas center**, `x = y = 0`, with y pointing down. This holds for layer transforms and, by default, for script drawing (`script-drawing.md`).
- **Changing the aspect ratio** changes how many units are visible (16:9 is 1920×1080 units, vertical is 1080×1920), but never stretches anything, and content near the center stays in place.

### Frame pipeline

For frame time `t`:
1. Evaluate all modulators to get the effective parameters (see `modulation.md`).
2. For each enabled, visible layer, bottom to top:
   1. Render its content into a **layer texture** (RGBA16F, canvas size, premultiplied alpha).
   2. Run its effect stack by ping-ponging between two textures. The stack is empty in the MVP, but the plumbing exists.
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
- **Compositing is a shader pass per layer**, reading one accumulator and writing the other, so every blend mode, including multiply, uses the exact formulas above. Fixed-function blending can't express multiply's `s·(1−da)` term.
- **Layer edges are antialiased** by coverage: the distance to the layer texture's edge in output pixels, plus ½. An untransformed, clipped layer is copied exactly.
- **The output texture is `Rgba8Unorm`**, holding sRGB-encoded values. The shader encodes it (when linear blending is on), clamps to `[0, 1]`, and composites over opaque black, which is what export encodes.
- **Rotation is clockwise on screen** for positive degrees (y points down). The anchor is a fraction of the canvas, so `0.5, 0.5` is its center.
- **Layers with zero opacity, a zero fade or scale 0 are skipped.** A negative scale mirrors.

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
