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
- **Layer transforms** use the canvas center as `x = y = 0`, with y pointing down. Script canvases use top-left as `(0, 0)` (see `script-drawing.md`).

### Frame pipeline

For frame time `t`:
1. Evaluate all modulators to get the effective parameters (see `modulation.md`).
2. For each enabled, visible layer, bottom to top:
   1. Render its content into a **layer texture** (RGBA16F, canvas size, premultiplied alpha).
   2. Run its effect stack by ping-ponging between two textures. The stack is empty in the MVP, but the plumbing exists.
   3. Composite it onto the **accumulator** (RGBA16F) as a transformed quad: position, scale and rotation around the anchor. Opacity is multiplied by the fade factor.
3. Convert the accumulator to the **output texture** (RGBA8 sRGB) for display or readback.

Layer textures come from a pool and are reused between frames. Content that rotates or moves outside the canvas is clipped.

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

## Acceptance criteria

- A 4:3 PNG on a 16:9 canvas looks correct in all five fit modes.
- A layout made at 1080p looks the same at 4K, at vertical 1080×1920 (centered content), and at ½ preview scale.
- Toggling linear blending visibly changes add and screen blends, and nothing else.
- Opacity, fades and transforms behave as specified.

## Guardrails and tests

Implement these before the feature code:
- **#10 Reference images:** tiny 64×64 renders of each blend mode, with linear blending on and off, compared within a tolerance. This is the only place reference images are used.
- **#5 Determinism, render level:** render a 2-layer test scene at 160×90 twice and check identical frame hashes (lavapipe in CI).
- **Unit tests:**
  - `fit_rect` for all modes and aspect ratios
  - transform matrix (anchor, rotation, scale)
  - the unit-scale formula
  - sRGB ↔ linear conversion
- Not tested: wgpu itself, or image decoding.

## Open decisions

The recommended choice is applied in this spec.

1. **Spatial unit:** 1 unit = 1 px at 1080 short side. *Alternatives:* raw output pixels, which are simplest but break when the resolution changes, or normalized 0…1 coordinates.
2. **Layer transform origin:** the canvas center. *Alternative:* top-left.
3. **Clipping:** content transformed outside the canvas is clipped. *Alternative:* oversized layer textures, which cost more memory and are rarely needed.
