//! Script text's glyphs on the GPU (`features/script-drawing.md` → Vector
//! mode): a glyph atlas the vector pipeline draws textured quads from.
//!
//! The worker shapes text and the draw list carries positioned glyphs with
//! their fonts (`mvs_script::fonts`). [`raster_px`] picks the size glyphs
//! are rasterized at: the pen size times the buffer → texture ratio, in
//! whole pixels. [`rasterize`] draws one glyph's coverage with swash, and
//! [`GlyphAtlas`] packs glyphs into an R8 texture, kept between frames.

use std::collections::BTreeMap;

use mvs_script::fonts::Face;
use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Format, Transform};

/// The largest raster size, in pixels per em. Text drawn larger is
/// rasterized at this size and its quads scaled up.
pub const MAX_GLYPH_PX: u32 = 1024;
/// The atlas's first and largest size, in texels per side.
const ATLAS_START: u32 = 1024;
const ATLAS_MAX: u32 = 4096;

/// The raster size, in whole pixels per em, of text `size` buffer pixels
/// tall, drawn into a texture `ratio` texels per buffer pixel. `None` when
/// it rounds to nothing.
pub fn raster_px(size: f32, ratio: f64) -> Option<u32> {
    let px = (f64::from(size) * ratio).round();
    (px.is_finite() && px >= 1.0).then(|| (px as u32).min(MAX_GLYPH_PX))
}

/// One glyph at one raster size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GlyphKey {
    /// The face's key (`Face::key`).
    pub face: u64,
    pub glyph: u16,
    pub px: u32,
    pub weight: u16,
    pub fake_italic: bool,
}

/// A glyph quad before its place in the atlas is known.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphQuad {
    pub face: Face,
    pub key: GlyphKey,
    /// The glyph's origin (on the baseline), in local coordinates.
    pub origin: [f32; 2],
    /// Local units per raster pixel.
    pub scale: f32,
    /// `[a, b, tx, 0]` and `[c, d, ty, 0]` of the local → clip-space map.
    pub m0: [f32; 4],
    pub m1: [f32; 4],
    /// Premultiplied.
    pub color: [f32; 4],
}

/// One glyph quad, as `vs_glyph` reads it (`shaders/vector.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GlyphPrim {
    pub m0: [f32; 4],
    pub m1: [f32; 4],
    /// The quad in local coordinates: `x0, y0, x1, y1`.
    pub rect: [f32; 4],
    /// The part of the atlas shown: `u0, v0, u1, v1`.
    pub uv: [f32; 4],
    /// Premultiplied.
    pub color: [f32; 4],
}

/// A rasterized glyph: coverage, `w × h`, its top-left `left` pixels right
/// of and `top` pixels above the origin.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphBitmap {
    pub w: u32,
    pub h: u32,
    pub left: i32,
    pub top: i32,
    pub coverage: Vec<u8>,
}

/// Draws a glyph's coverage at `key.px` pixels per em, unhinted, at the
/// weight a variable font asks for. `None` for a glyph with no ink (a
/// space) or one swash can't draw.
pub fn rasterize(context: &mut ScaleContext, face: &Face, key: &GlyphKey) -> Option<GlyphBitmap> {
    let font = face.font.as_swash();
    let mut builder = context.builder(font).size(key.px as f32).hint(false);
    let wght = swash::Tag::from_be_bytes(*b"wght");
    if let Some(axis) = font.variations().find_by_tag(wght) {
        let w = f32::from(key.weight).clamp(axis.min_value(), axis.max_value());
        builder = builder.normalized_coords(font.variations().normalized_coords([(wght, w)]));
    }
    let mut scaler = builder.build();
    let image = Render::new(&[
        Source::ColorOutline(0),
        Source::ColorBitmap(StrikeWith::BestFit),
        Source::Outline,
    ])
    .format(Format::Alpha)
    .transform(
        key.fake_italic
            .then(|| Transform::skew(Angle::from_degrees(14.0), Angle::from_degrees(0.0))),
    )
    .render(&mut scaler, key.glyph)?;
    let (w, h) = (image.placement.width, image.placement.height);
    let n = (w * h) as usize;
    let coverage: Vec<u8> = match image.content {
        Content::Mask => image.data,
        Content::Color => image.data.chunks_exact(4).map(|p| p[3]).collect(),
        Content::SubpixelMask => image
            .data
            .chunks_exact(4)
            .map(|p| p[0].max(p[1]).max(p[2]))
            .collect(),
    };
    if n == 0 || coverage.len() < n || coverage[..n].iter().all(|c| *c == 0) {
        return None;
    }
    Some(GlyphBitmap {
        w,
        h,
        left: image.placement.left,
        top: image.placement.top,
        coverage: coverage[..n].to_vec(),
    })
}

/// Packs rectangles into a square in rows ("shelves").
#[derive(Clone, Debug)]
struct Shelves {
    size: u32,
    x: u32,
    y: u32,
    row: u32,
}

impl Shelves {
    fn new(size: u32) -> Self {
        Self {
            size,
            x: 0,
            y: 0,
            row: 0,
        }
    }

    /// The top-left corner of a free `w × h` rectangle, or `None` when full.
    fn alloc(&mut self, w: u32, h: u32) -> Option<[u32; 2]> {
        if w > self.size || h > self.size {
            return None;
        }
        if self.x + w > self.size {
            self.y += self.row;
            self.x = 0;
            self.row = 0;
        }
        if self.y + h > self.size {
            return None;
        }
        let at = [self.x, self.y];
        self.x += w;
        self.row = self.row.max(h);
        Some(at)
    }
}

/// A glyph's place in the atlas: its bitmap with a clear texel around it
/// (so smooth sampling fades out at the edge), and where that sits.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    /// `x, y, w, h` in texels, the clear border included.
    rect: [u32; 4],
    left: i32,
    top: i32,
}

impl Entry {
    /// The quad for `q`: the bitmap and its border, in local coordinates.
    fn prim(&self, q: &GlyphQuad, atlas: u32) -> GlyphPrim {
        let [x, y, w, h] = self.rect.map(|v| v as f32);
        let k = q.scale;
        let x0 = q.origin[0] + (self.left - 1) as f32 * k;
        let y0 = q.origin[1] - (self.top + 1) as f32 * k;
        let s = atlas as f32;
        GlyphPrim {
            m0: q.m0,
            m1: q.m1,
            rect: [x0, y0, x0 + w * k, y0 + h * k],
            uv: [x / s, y / s, (x + w) / s, (y + h) / s],
            color: q.color,
        }
    }
}

/// Rasterized glyphs in an R8 texture, kept between frames. When a draw's
/// glyphs don't fit, the atlas starts over in a new texture (larger, up to
/// [`ATLAS_MAX`]), so passes already encoded keep the old one.
pub struct GlyphAtlas {
    texture: Option<(wgpu::Texture, wgpu::TextureView)>,
    size: u32,
    shelves: Shelves,
    /// `None` for a glyph with no ink.
    entries: BTreeMap<GlyphKey, Option<Entry>>,
    context: ScaleContext,
}

impl Default for GlyphAtlas {
    fn default() -> Self {
        Self {
            texture: None,
            size: ATLAS_START,
            shelves: Shelves::new(ATLAS_START),
            entries: BTreeMap::new(),
            context: ScaleContext::new(),
        }
    }
}

impl GlyphAtlas {
    fn restart(&mut self, device: &wgpu::Device, size: u32) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph atlas"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        self.texture = Some((texture, view));
        self.size = size;
        self.shelves = Shelves::new(size);
        self.entries.clear();
    }

    /// Adds `key`'s glyph unless it's there. `false` when it doesn't fit.
    fn add(&mut self, queue: &wgpu::Queue, face: &Face, key: &GlyphKey) -> bool {
        if self.entries.contains_key(key) {
            return true;
        }
        let Some(bitmap) = rasterize(&mut self.context, face, key) else {
            self.entries.insert(*key, None);
            return true;
        };
        let (w, h) = (bitmap.w + 2, bitmap.h + 2);
        let Some([x, y]) = self.shelves.alloc(w, h) else {
            return false;
        };
        let Some((texture, _)) = &self.texture else {
            return false;
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: x + 1,
                    y: y + 1,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &bitmap.coverage,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bitmap.w),
                rows_per_image: Some(bitmap.h),
            },
            wgpu::Extent3d {
                width: bitmap.w,
                height: bitmap.h,
                depth_or_array_layers: 1,
            },
        );
        let entry = Entry {
            rect: [x, y, w, h],
            left: bitmap.left,
            top: bitmap.top,
        };
        self.entries.insert(*key, Some(entry));
        true
    }

    /// Puts every glyph of `quads` in the atlas and returns their quads, one
    /// per glyph (an empty quad for a glyph with no ink, or one that doesn't
    /// fit even a fresh atlas), and the atlas's view to sample.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        quads: &[GlyphQuad],
    ) -> (Vec<GlyphPrim>, &wgpu::TextureView) {
        if self.texture.is_none() {
            self.restart(device, self.size);
        }
        let fits = |atlas: &mut Self| quads.iter().all(|q| atlas.add(queue, &q.face, &q.key));
        if !fits(self) {
            // Start over with only this draw's glyphs, larger if allowed;
            // whatever still doesn't fit is left out.
            self.restart(device, (self.size * 2).min(ATLAS_MAX));
            for q in quads {
                self.add(queue, &q.face, &q.key);
            }
        }
        let prims = quads
            .iter()
            .map(|q| match self.entries.get(&q.key) {
                Some(Some(e)) => e.prim(q, self.size),
                _ => GlyphPrim::default(),
            })
            .collect();
        let (_, view) = self.texture.as_ref().expect("made above");
        (prims, view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_script::fonts::{ScriptFont, Shaper, bundled_db};

    fn shaped(text: &str, weight: u16) -> Vec<(Face, u16)> {
        let font = ScriptFont {
            weight,
            ..ScriptFont::default()
        };
        let layout = Shaper::new(Some(bundled_db())).layout(&font, 16.0, text);
        layout
            .runs
            .iter()
            .flat_map(|r| r.glyphs.iter().map(|g| (r.face.clone(), g.id)))
            .collect()
    }

    fn key(face: &Face, glyph: u16, px: u32, weight: u16) -> GlyphKey {
        GlyphKey {
            face: face.key,
            glyph,
            px,
            weight,
            fake_italic: false,
        }
    }

    #[test]
    fn raster_size_is_whole_pixels_times_the_ratio() {
        assert_eq!(raster_px(16.0, 1.0), Some(16));
        assert_eq!(raster_px(16.0, 0.5), Some(8));
        assert_eq!(raster_px(15.0, 0.5), Some(8), "7.5 rounds up");
        assert_eq!(raster_px(12.4, 1.0), Some(12));
        assert_eq!(raster_px(0.4, 1.0), None);
        assert_eq!(raster_px(-5.0, 1.0), None);
        assert_eq!(raster_px(f32::NAN, 1.0), None);
        assert_eq!(raster_px(1e9, 1.0), Some(MAX_GLYPH_PX));
    }

    #[test]
    fn glyphs_rasterize_at_their_size_and_weight() {
        let mut cx = ScaleContext::new();
        let glyphs = shaped("H ", 400);
        let (face, h) = &glyphs[0];
        let small = rasterize(&mut cx, face, &key(face, *h, 16, 400)).unwrap();
        let big = rasterize(&mut cx, face, &key(face, *h, 64, 400)).unwrap();
        // Inter's cap height is about 0.73 em, standing on the baseline.
        assert!((10..=14).contains(&small.h), "{small:?}");
        assert!((44..=50).contains(&big.h), "{}", big.h);
        assert!(small.top > 0 && small.left >= 0 && small.left < 4);
        let ink = |b: &GlyphBitmap| b.coverage.iter().map(|c| u64::from(*c)).sum::<u64>();
        let bold = rasterize(&mut cx, face, &key(face, *h, 64, 900)).unwrap();
        assert!(ink(&bold) > ink(&big) * 5 / 4, "the weight axis applies");
        // A space has no ink.
        let (face, space) = &glyphs[1];
        assert_eq!(rasterize(&mut cx, face, &key(face, *space, 16, 400)), None);
        // The same glyph draws the same.
        assert_eq!(
            rasterize(&mut ScaleContext::new(), face, &key(face, *h, 16, 400)),
            Some(small)
        );
    }

    #[test]
    fn shelves_fill_rows_then_refuse() {
        let mut s = Shelves::new(10);
        assert_eq!(s.alloc(4, 3), Some([0, 0]));
        assert_eq!(s.alloc(4, 5), Some([4, 0]));
        assert_eq!(s.alloc(4, 2), Some([0, 5]), "a new row under the tallest");
        assert_eq!(s.alloc(11, 1), None);
        assert_eq!(s.alloc(6, 6), None, "no room below");
        assert_eq!(s.alloc(6, 3), Some([4, 5]));
    }

    #[test]
    fn quads_cover_the_bitmap_and_its_border() {
        let e = Entry {
            rect: [10, 20, 7, 9],
            left: 1,
            top: 6,
        };
        let face = shaped("H", 400).remove(0).0;
        let q = GlyphQuad {
            key: key(&face, 1, 16, 400),
            face,
            origin: [100.0, 50.0],
            scale: 0.5,
            m0: [1.0, 0.0, 0.0, 0.0],
            m1: [0.0, 1.0, 0.0, 0.0],
            color: [1.0; 4],
        };
        let p = e.prim(&q, 100);
        // One texel of border left of `left` and above `top`, at half a
        // local unit per raster pixel.
        assert_eq!(p.rect, [100.0, 46.5, 103.5, 51.0]);
        assert_eq!(p.uv, [0.1, 0.2, 0.17, 0.29]);
    }
}
