//! Vector-mode script drawing on the GPU (`features/script-drawing.md` →
//! Vector mode).
//!
//! [`build`] turns a [`DrawList`] into GPU-ready data without touching the
//! GPU, so its math is unit-tested: circles, lines and rectangles become
//! instanced quads with signed-distance anti-aliasing ([`Prim`]), filled
//! polygons are tessellated with `lyon`, and `cls` and `fade` become
//! full-target triangles, and images become textured quads ([`ImagePrim`]),
//! anti-aliased at their edges like shapes. Consecutive commands that draw
//! the same way (for images, the same image) share a [`Batch`].
//! [`VectorPipeline`] draws the batches in one pass, in order, and keeps the
//! images' textures while a draw list holds them.
//!
//! [`Vector`] is the layer content. With `meta.persist`, a layer's canvas
//! lives in a [`PersistCanvas`] between frames.

use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use mvs_script::assets::ImageAsset;
use mvs_script::draw::{Blend, DrawCmd, DrawList, Pixels, Shape};
use mvs_script::fonts::GlyphRun;
use wgpu::util::DeviceExt;

use crate::color;
use crate::compositor::clear;
use crate::compositor::texture_entry;
use crate::content::{DrawContext, FillVertex, LAYER_FORMAT, LayerContent, LayerTarget};
use crate::fit::{Rect, fit_rect};
use crate::geometry::Affine2;
use crate::glyphs::{GlyphAtlas, GlyphKey, GlyphPrim, GlyphQuad, raster_px};
use crate::image_layer::{ImageTexture, Quad, Sampling};
use mvs_core::project::Fit;

/// One shape quad, as the vertex shader reads it (`shaders/vector.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Prim {
    /// `[a, b, tx, half_width]` of the local → clip-space map.
    pub m0: [f32; 4],
    /// `[c, d, ty, kind]`, with `kind` a [`Kind`] as a float.
    pub m1: [f32; 4],
    /// The quad in local coordinates: `x0, y0, x1, y1`.
    pub rect: [f32; 4],
    /// Shape parameters, per [`Kind`].
    pub shape: [f32; 4],
    /// Premultiplied, as written to the layer texture.
    pub color: [f32; 4],
}

/// The shape a [`Prim`] draws; its index matches the shader's `switch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `shape` = center x, y, radius.
    Circle = 0,
    /// `shape` = center x, y, radius; stroked.
    Ring = 1,
    /// `shape` = from x, y, to x, y; stroked, round caps.
    Line = 2,
    /// `shape` = min x, y, max x, y.
    Rect = 3,
    /// `shape` = min x, y, max x, y; stroked.
    RectLine = 4,
}

impl Prim {
    pub fn kind(&self) -> f32 {
        self.m1[3]
    }
}

/// One image quad, as `vs_image` reads it (`shaders/vector.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ImagePrim {
    /// `[a, b, tx, 0]` of the local → clip-space map.
    pub m0: [f32; 4],
    /// `[c, d, ty, 0]`.
    pub m1: [f32; 4],
    /// The quad in local coordinates, with the anti-aliasing margin:
    /// `x0, y0, x1, y1`.
    pub rect: [f32; 4],
    /// Where the image's corners go, in local coordinates: `x0, y0` gets
    /// `uv`'s first corner, `x1, y1` its second. Flipped when `x1 < x0`.
    pub dst: [f32; 4],
    /// The part of the texture shown: `u0, v0, u1, v1`.
    pub uv: [f32; 4],
}

/// How a triangle batch blends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriBlend {
    Shape(Blend),
    /// `cls`: replaces what's there.
    Replace,
    /// `fade`: multiplies what's there by `1 − alpha`.
    Fade,
}

/// What a batch draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchKind {
    /// Instances of [`Built::prims`].
    Shapes(Blend),
    /// Vertices of [`Built::vertices`] (a triangle list).
    Triangles(TriBlend),
    /// Instances of [`Built::image_prims`], all showing
    /// `Built::images[image]`.
    Images { blend: Blend, image: u32 },
    /// Entries of [`Built::glyphs`], drawn from the glyph atlas.
    Glyphs(Blend),
}

impl BatchKind {
    /// Which of [`Built`]'s buffers the batch's range is in.
    fn buffer(self) -> u8 {
        match self {
            BatchKind::Shapes(_) => 0,
            BatchKind::Triangles(_) => 1,
            BatchKind::Images { .. } => 2,
            BatchKind::Glyphs(_) => 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Batch {
    pub kind: BatchKind,
    pub range: Range<u32>,
}

/// A draw list, ready for the GPU.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Built {
    pub prims: Vec<Prim>,
    pub vertices: Vec<FillVertex>,
    pub image_prims: Vec<ImagePrim>,
    /// The images drawn, each once, in order of first use.
    pub images: Vec<Arc<ImageAsset>>,
    /// Text's glyphs; their place in the atlas is found when drawing.
    pub glyphs: Vec<GlyphQuad>,
    pub batches: Vec<Batch>,
}

impl Built {
    fn batch(&mut self, kind: BatchKind) {
        let end = match kind {
            BatchKind::Shapes(_) => self.prims.len(),
            BatchKind::Triangles(_) => self.vertices.len(),
            BatchKind::Images { .. } => self.image_prims.len(),
            BatchKind::Glyphs(_) => self.glyphs.len(),
        } as u32;
        if let Some(last) = self.batches.last_mut()
            && last.kind == kind
        {
            last.range.end = end;
            return;
        }
        // Earlier batches of the same buffer end where this one starts.
        let start = self
            .batches
            .iter()
            .rev()
            .find(|b| b.kind.buffer() == kind.buffer())
            .map_or(0, |b| b.range.end);
        self.batches.push(Batch {
            kind,
            range: start..end,
        });
    }

    fn prim(&mut self, blend: Blend, prim: Prim) {
        self.prims.push(prim);
        self.batch(BatchKind::Shapes(blend));
    }

    fn image(&mut self, blend: Blend, image: &Arc<ImageAsset>, prim: ImagePrim) {
        let index = match self.images.iter().position(|i| Arc::ptr_eq(i, image)) {
            Some(i) => i,
            None => {
                self.images.push(image.clone());
                self.images.len() - 1
            }
        };
        self.image_prims.push(prim);
        self.batch(BatchKind::Images {
            blend,
            image: index as u32,
        });
    }

    fn glyph(&mut self, blend: Blend, quad: GlyphQuad) {
        self.glyphs.push(quad);
        self.batch(BatchKind::Glyphs(blend));
    }

    fn triangles(&mut self, blend: TriBlend, vertices: impl IntoIterator<Item = FillVertex>) {
        let before = self.vertices.len();
        self.vertices.extend(vertices);
        if self.vertices.len() > before {
            self.batch(BatchKind::Triangles(blend));
        }
    }
}

/// Texels → clip space for a target of `size` texels.
pub fn clip_from_texel(size: [u32; 2]) -> Affine2 {
    let [w, h] = size.map(f64::from);
    Affine2 {
        a: 2.0 / w,
        b: 0.0,
        c: 0.0,
        d: -2.0 / h,
        tx: -1.0,
        ty: 1.0,
    }
}

/// The smaller singular value of the map's linear part: how many texels the
/// shortest local unit spans.
fn min_scale(m: &Affine2) -> f64 {
    let t = m.a * m.a + m.b * m.b + m.c * m.c + m.d * m.d;
    let det = m.a * m.d - m.b * m.c;
    let disc = (t * t - 4.0 * det * det).max(0.0).sqrt();
    ((t - disc) / 2.0).max(0.0).sqrt()
}

fn finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite())
}

/// Two triangles covering the whole target.
fn full_target(color: [f32; 4]) -> [FillVertex; 6] {
    let v = |x: f32, y: f32| FillVertex { pos: [x, y], color };
    [
        v(-1.0, -1.0),
        v(1.0, -1.0),
        v(1.0, 1.0),
        v(-1.0, -1.0),
        v(1.0, 1.0),
        v(-1.0, 1.0),
    ]
}

/// Turns `list` into GPU data for a target of `size` texels. `texel_from_units`
/// places units (origin at the canvas center) in the target. Shapes that
/// can't be drawn (non-finite numbers, a collapsed transform, no alpha) are
/// skipped.
pub fn build(
    list: &DrawList,
    texel_from_units: &Affine2,
    size: [u32; 2],
    linear_blending: bool,
) -> Built {
    let clip_from_texel = clip_from_texel(size);
    // Texels per buffer pixel, which glyphs are rasterized at.
    let ratio = (texel_from_units.a * texel_from_units.d - texel_from_units.b * texel_from_units.c)
        .abs()
        .sqrt();
    let mut out = Built::default();
    for cmd in &list.cmds {
        match cmd {
            DrawCmd::Clear(c) => {
                let c = color::prepare(c.map(|v| v.clamp(0.0, 1.0)), linear_blending);
                out.triangles(TriBlend::Replace, full_target(c));
            }
            DrawCmd::Fade(a) => {
                if *a > 0.0 {
                    out.triangles(TriBlend::Fade, full_target([0.0, 0.0, 0.0, *a]));
                }
            }
            DrawCmd::Draw(d) => {
                let [a, b, c, dd, tx, ty] = d.xf.map(f64::from);
                let units_from_local = Affine2 {
                    a,
                    b,
                    c,
                    d: dd,
                    tx,
                    ty,
                };
                let texel_from_local = texel_from_units.then_after(&units_from_local);
                let texels_per_unit = min_scale(&texel_from_local);
                if !(texels_per_unit.is_finite() && texels_per_unit > 1e-9) {
                    continue;
                }
                let clip_from_local = clip_from_texel.then_after(&texel_from_local);
                let color = color::prepare(d.color.map(|v| v.clamp(0.0, 1.0)), linear_blending);
                // Images don't use the color.
                if color[3] <= 0.0 && !matches!(d.shape, Shape::Image { .. }) {
                    continue;
                }
                let shape = Shaper {
                    out: &mut out,
                    texel: texel_from_local,
                    ratio,
                    m: clip_from_local,
                    pixel: (1.0 / texels_per_unit) as f32,
                    color,
                    blend: d.blend,
                };
                shape.draw(&d.shape);
            }
        }
    }
    out
}

/// Builds one shape.
struct Shaper<'a> {
    out: &'a mut Built,
    /// Local → texels.
    texel: Affine2,
    /// Texels per buffer pixel.
    ratio: f64,
    /// Local → clip space.
    m: Affine2,
    /// One texel, in local units (at the transform's shortest axis).
    pixel: f32,
    color: [f32; 4],
    blend: Blend,
}

impl Shaper<'_> {
    fn draw(self, shape: &Shape) {
        match shape {
            Shape::Circle { c, r } => {
                let rect = [c[0] - r, c[1] - r, c[0] + r, c[1] + r];
                self.prim(Kind::Circle, rect, [c[0], c[1], *r, 0.0], 0.0);
            }
            Shape::Ring { c, r, width } => {
                let o = r + width / 2.0;
                let rect = [c[0] - o, c[1] - o, c[0] + o, c[1] + o];
                self.prim(Kind::Ring, rect, [c[0], c[1], *r, 0.0], *width);
            }
            Shape::Line { a, b, width } => {
                let rect = [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[0].max(b[0]),
                    a[1].max(b[1]),
                ];
                self.prim(Kind::Line, rect, [a[0], a[1], b[0], b[1]], *width);
            }
            Shape::Rect { min, max } => {
                let s = [min[0], min[1], max[0], max[1]];
                self.prim(Kind::Rect, s, s, 0.0);
            }
            Shape::RectLine { min, max, width } => {
                let h = width / 2.0;
                let rect = [min[0] - h, min[1] - h, max[0] + h, max[1] + h];
                self.prim(
                    Kind::RectLine,
                    rect,
                    [min[0], min[1], max[0], max[1]],
                    *width,
                );
            }
            Shape::PolyLine { points, width } => {
                if points.len() < 2 || !points.iter().all(|p| finite(p)) {
                    return;
                }
                let n = points.len();
                let edges = if n == 2 { 1 } else { n };
                let Self {
                    out,
                    texel,
                    ratio,
                    m,
                    pixel,
                    color,
                    blend,
                } = self;
                for i in 0..edges {
                    let (a, b) = (points[i], points[(i + 1) % n]);
                    let rect = [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[0].max(b[0]),
                        a[1].max(b[1]),
                    ];
                    let edge = Shaper {
                        out: &mut *out,
                        texel,
                        ratio,
                        m,
                        pixel,
                        color,
                        blend,
                    };
                    edge.prim(Kind::Line, rect, [a[0], a[1], b[0], b[1]], *width);
                }
            }
            Shape::Poly { points } => self.polygon(points),
            Shape::Image {
                image,
                src,
                at,
                size,
            } => self.image(image, *src, *at, *size),
            Shape::Text { runs, at, size } => self.text(runs, *at, *size),
        }
    }

    /// Text: a quad per glyph, rasterized at the pen size times the
    /// buffer → texture ratio. Where a glyph pixel lands on exactly one
    /// texel (no rotation, no `scale()`), its origin snaps to a whole texel,
    /// so text stays crisp.
    fn text(self, runs: &[GlyphRun], at: [f32; 2], size: f32) {
        let Some(px) = raster_px(size, self.ratio) else {
            return;
        };
        if !finite(&at) {
            return;
        }
        let scale = size / px as f32;
        let t = &self.texel;
        let per = f64::from(px) / f64::from(size);
        let near = |v: f64| (v - per).abs() <= per * 1e-4;
        let snap = t.b == 0.0 && t.c == 0.0 && near(t.a) && near(t.d);
        let m = &self.m;
        let m0 = [m.a as f32, m.b as f32, m.tx as f32, 0.0];
        let m1 = [m.c as f32, m.d as f32, m.ty as f32, 0.0];
        if !(finite(&m0) && finite(&m1)) {
            return;
        }
        for run in runs {
            for g in &run.glyphs {
                let mut origin = [at[0] + g.x, at[1] + g.y];
                if !finite(&origin) {
                    continue;
                }
                if snap {
                    let [x, y] = t.apply([f64::from(origin[0]), f64::from(origin[1])]);
                    origin = [
                        ((x.round() - t.tx) / t.a) as f32,
                        ((y.round() - t.ty) / t.d) as f32,
                    ];
                }
                let quad = GlyphQuad {
                    face: run.face.clone(),
                    key: GlyphKey {
                        face: run.face.key,
                        glyph: g.id,
                        px,
                        weight: run.weight,
                        fake_italic: run.fake_italic,
                    },
                    origin,
                    scale,
                    m0,
                    m1,
                    color: self.color,
                };
                self.out.glyph(self.blend, quad);
            }
        }
    }

    /// An image quad: the part `src` of `image` (in its pixels) from `at`
    /// to `at + size`, with a texel's margin for the anti-aliased edge.
    fn image(self, image: &Arc<ImageAsset>, src: [f32; 4], at: [f32; 2], size: [f32; 2]) {
        let [iw, ih] = image.size().map(|v| v as f32);
        let dst = [at[0], at[1], at[0] + size[0], at[1] + size[1]];
        let uv = [
            src[0] / iw,
            src[1] / ih,
            (src[0] + src[2]) / iw,
            (src[1] + src[3]) / ih,
        ];
        if size[0] == 0.0 || size[1] == 0.0 || !(finite(&dst) && finite(&uv)) {
            return;
        }
        let p = self.pixel;
        let rect = [
            dst[0].min(dst[2]) - p,
            dst[1].min(dst[3]) - p,
            dst[0].max(dst[2]) + p,
            dst[1].max(dst[3]) + p,
        ];
        let m = &self.m;
        let prim = ImagePrim {
            m0: [m.a as f32, m.b as f32, m.tx as f32, 0.0],
            m1: [m.c as f32, m.d as f32, m.ty as f32, 0.0],
            rect,
            dst,
            uv,
        };
        if finite(&rect) && finite(&prim.m0) && finite(&prim.m1) {
            self.out.image(self.blend, image, prim);
        }
    }

    /// Adds a quad. `rect` is the shape's extent before the stroke and the
    /// anti-aliasing margin, which this adds. A stroke thinner than a texel
    /// is drawn a texel wide with its alpha scaled down, which keeps
    /// hairlines even.
    fn prim(self, kind: Kind, rect: [f32; 4], shape: [f32; 4], width: f32) {
        let mut color = self.color;
        let mut half = width / 2.0;
        let stroked = matches!(kind, Kind::Ring | Kind::Line | Kind::RectLine);
        if stroked && width < self.pixel {
            let coverage = width / self.pixel;
            if coverage.is_nan() || coverage <= 0.0 {
                return;
            }
            color = color.map(|c| c * coverage);
            half = self.pixel / 2.0;
        }
        let margin = if stroked { half } else { 0.0 } + self.pixel;
        let rect = [
            rect[0] - margin,
            rect[1] - margin,
            rect[2] + margin,
            rect[3] + margin,
        ];
        if !(finite(&rect) && finite(&shape) && half.is_finite()) {
            return;
        }
        let m = &self.m;
        let prim = Prim {
            m0: [m.a as f32, m.b as f32, m.tx as f32, half],
            m1: [m.c as f32, m.d as f32, m.ty as f32, kind as u32 as f32],
            rect,
            shape,
            color,
        };
        if finite(&prim.m0) && finite(&prim.m1) {
            self.out.prim(self.blend, prim);
        }
    }

    /// A filled polygon, nonzero rule, tessellated by `lyon`. Not
    /// anti-aliased.
    fn polygon(self, points: &[[f32; 2]]) {
        if points.len() < 3 || !points.iter().all(|p| finite(p)) {
            return;
        }
        let Some(triangles) = tessellate(points) else {
            return;
        };
        let (m, color) = (self.m, self.color);
        // Any vertex out of range drops the whole polygon, so the rest stay
        // whole triangles.
        let vertices: Option<Vec<_>> = triangles
            .into_iter()
            .map(|p| {
                let [x, y] = m.apply([f64::from(p[0]), f64::from(p[1])]);
                let pos = [x as f32, y as f32];
                finite(&pos).then_some(FillVertex { pos, color })
            })
            .collect();
        if let Some(vertices) = vertices {
            self.out.triangles(TriBlend::Shape(self.blend), vertices);
        }
    }
}

/// A polygon's fill as a triangle list, or `None` if `lyon` can't fill it.
fn tessellate(points: &[[f32; 2]]) -> Option<Vec<[f32; 2]>> {
    use lyon_tessellation::geom::point;
    use lyon_tessellation::path::Path;
    use lyon_tessellation::{
        BuffersBuilder, FillOptions, FillRule, FillTessellator, FillVertex as LyonVertex,
        VertexBuffers,
    };

    // `lyon` is third-party code fed with script input: a panic in it must
    // not take the app down, so it's caught and the polygon skipped.
    std::panic::catch_unwind(|| {
        let mut builder = Path::builder();
        builder.begin(point(points[0][0], points[0][1]));
        for p in &points[1..] {
            builder.line_to(point(p[0], p[1]));
        }
        builder.end(true);
        let path = builder.build();
        let mut buffers: VertexBuffers<[f32; 2], u32> = VertexBuffers::new();
        FillTessellator::new()
            .tessellate_path(
                &path,
                &FillOptions::default().with_fill_rule(FillRule::NonZero),
                &mut BuffersBuilder::new(&mut buffers, |v: LyonVertex| v.position().to_array()),
            )
            .ok()?;
        buffers
            .indices
            .iter()
            .map(|&i| buffers.vertices.get(i as usize).copied())
            .collect()
    })
    .ok()
    .flatten()
}

/// The blend state of each way of drawing, for premultiplied colors.
fn blend_state(kind: TriBlend) -> Option<wgpu::BlendState> {
    use wgpu::{BlendComponent as C, BlendFactor as F, BlendOperation as Op, BlendState};
    let comp = |src, dst| C {
        src_factor: src,
        dst_factor: dst,
        operation: Op::Add,
    };
    let over = comp(F::One, F::OneMinusSrcAlpha);
    match kind {
        TriBlend::Shape(Blend::Normal) => Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        TriBlend::Shape(Blend::Add) => Some(BlendState {
            color: comp(F::One, F::One),
            alpha: over,
        }),
        // Premultiplied screen: s + d − s·d.
        TriBlend::Shape(Blend::Screen) => Some(BlendState {
            color: comp(F::One, F::OneMinusSrc),
            alpha: over,
        }),
        TriBlend::Replace => None,
        TriBlend::Fade => {
            let keep = comp(F::Zero, F::OneMinusSrcAlpha);
            Some(BlendState {
                color: keep,
                alpha: keep,
            })
        }
    }
}

const BLENDS: [Blend; 3] = [Blend::Normal, Blend::Add, Blend::Screen];
const TRI_BLENDS: [TriBlend; 5] = [
    TriBlend::Shape(Blend::Normal),
    TriBlend::Shape(Blend::Add),
    TriBlend::Shape(Blend::Screen),
    TriBlend::Replace,
    TriBlend::Fade,
];

/// The render pipelines vector drawing uses: shapes and triangles, one per
/// way of blending.
pub struct VectorPipeline {
    shapes: [wgpu::RenderPipeline; 3],
    triangles: [wgpu::RenderPipeline; 5],
    images: [wgpu::RenderPipeline; 3],
    glyphs: [wgpu::RenderPipeline; 3],
    image_layout: wgpu::BindGroupLayout,
    /// Linear with mipmaps, for `meta.filter = "smooth"`.
    smooth: wgpu::Sampler,
    /// The full-size level's nearest texel, for `"nearest"`.
    nearest: wgpu::Sampler,
    /// Uploaded script images, while a draw list holds them.
    textures: Mutex<Vec<(Weak<ImageAsset>, Arc<ImageTexture>)>>,
    atlas: Mutex<GlyphAtlas>,
}

impl VectorPipeline {
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vector"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("vector image"),
            entries: &[
                texture_entry(0),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let with_image = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("vector images"),
            bind_group_layouts: &[Some(&image_layout)],
            immediate_size: 0,
        });
        let vector = device.create_shader_module(wgpu::include_wgsl!("shaders/vector.wgsl"));
        let fill = device.create_shader_module(wgpu::include_wgsl!("shaders/fill.wgsl"));
        let pipeline = |label: &str,
                        shader: &wgpu::ShaderModule,
                        buffer: wgpu::VertexBufferLayout,
                        blend: Option<wgpu::BlendState>,
                        (vs, fs): (&str, &str)| {
            let image = vs != "vs_main";
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(if image { &with_image } else { &layout }),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[Some(buffer)],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: LAYER_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let prim_attrs = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4
        ];
        let fill_attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4];
        Self {
            shapes: BLENDS.map(|b| {
                let buffer = wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Prim>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &prim_attrs,
                };
                pipeline(
                    "vector shapes",
                    &vector,
                    buffer,
                    blend_state(TriBlend::Shape(b)),
                    ("vs_main", "fs_main"),
                )
            }),
            triangles: TRI_BLENDS.map(|b| {
                let buffer = wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<FillVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &fill_attrs,
                };
                pipeline(
                    "vector triangles",
                    &fill,
                    buffer,
                    blend_state(b),
                    ("vs_main", "fs_main"),
                )
            }),
            images: BLENDS.map(|b| {
                let buffer = wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<ImagePrim>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &prim_attrs,
                };
                pipeline(
                    "vector images",
                    &vector,
                    buffer,
                    blend_state(TriBlend::Shape(b)),
                    ("vs_image", "fs_image"),
                )
            }),
            glyphs: BLENDS.map(|b| {
                let buffer = wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<GlyphPrim>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &prim_attrs,
                };
                pipeline(
                    "vector glyphs",
                    &vector,
                    buffer,
                    blend_state(TriBlend::Shape(b)),
                    ("vs_glyph", "fs_glyph"),
                )
            }),
            image_layout,
            smooth: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("vector image smooth"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            nearest: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("vector image nearest"),
                lod_max_clamp: 0.0,
                ..Default::default()
            }),
            textures: Mutex::default(),
            atlas: Mutex::default(),
        }
    }

    /// `image`'s texture, uploaded on first use. Textures no draw list holds
    /// any more are dropped.
    fn texture(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &Arc<ImageAsset>,
    ) -> Arc<ImageTexture> {
        let mut textures = self.textures.lock().unwrap_or_else(PoisonError::into_inner);
        // Dead entries go first, so a reused address can't match.
        textures.retain(|(w, _)| w.strong_count() > 0);
        if let Some((_, t)) = textures
            .iter()
            .find(|(w, _)| std::ptr::eq(w.as_ptr(), Arc::as_ptr(image)))
        {
            return t.clone();
        }
        let t = Arc::new(ImageTexture::new(device, queue, &image.data));
        textures.push((Arc::downgrade(image), t.clone()));
        t
    }

    /// Draws `built` over what `view` holds, batch by batch. Images sample
    /// smoothly with mipmaps if `smooth`, else the nearest full-size texel.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        built: &Built,
        smooth: bool,
        linear_blending: bool,
    ) {
        if built.batches.is_empty() {
            return;
        }
        let buffer = |label, contents: &[u8]| {
            (!contents.is_empty()).then(|| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage: wgpu::BufferUsages::VERTEX,
                })
            })
        };
        let prims = buffer("vector shapes", bytemuck::cast_slice(&built.prims));
        let vertices = buffer("vector triangles", bytemuck::cast_slice(&built.vertices));
        let image_prims = buffer("vector images", bytemuck::cast_slice(&built.image_prims));
        let sampler = if smooth { &self.smooth } else { &self.nearest };
        let image_groups: Vec<wgpu::BindGroup> = built
            .images
            .iter()
            .map(|image| {
                let texture = self.texture(device, queue, image);
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("vector image"),
                    layout: &self.image_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(
                                texture.view(linear_blending),
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(sampler),
                        },
                    ],
                })
            })
            .collect();
        // The atlas stays locked while the pass is encoded, so its texture
        // can't change under the bind group.
        let mut atlas = self.atlas.lock().unwrap_or_else(PoisonError::into_inner);
        let glyphs = (!built.glyphs.is_empty()).then(|| {
            let (prims, view) = atlas.prepare(device, queue, &built.glyphs);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("vector glyphs"),
                layout: &self.image_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.smooth),
                    },
                ],
            });
            let prims = buffer("vector glyphs", bytemuck::cast_slice(&prims));
            (prims, group)
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("vector"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        for batch in &built.batches {
            match (batch.kind, &prims, &vertices) {
                (BatchKind::Shapes(b), Some(prims), _) => {
                    let i = BLENDS.iter().position(|x| *x == b).unwrap_or(0);
                    pass.set_pipeline(&self.shapes[i]);
                    pass.set_vertex_buffer(0, prims.slice(..));
                    pass.draw(0..6, batch.range.clone());
                }
                (BatchKind::Triangles(b), _, Some(vertices)) => {
                    let i = TRI_BLENDS.iter().position(|x| *x == b).unwrap_or(0);
                    pass.set_pipeline(&self.triangles[i]);
                    pass.set_vertex_buffer(0, vertices.slice(..));
                    pass.draw(batch.range.clone(), 0..1);
                }
                (BatchKind::Images { blend, image }, _, _) => {
                    let (Some(prims), Some(group)) =
                        (&image_prims, image_groups.get(image as usize))
                    else {
                        continue;
                    };
                    let i = BLENDS.iter().position(|x| *x == blend).unwrap_or(0);
                    pass.set_pipeline(&self.images[i]);
                    pass.set_bind_group(0, group, &[]);
                    pass.set_vertex_buffer(0, prims.slice(..));
                    pass.draw(0..6, batch.range.clone());
                }
                (BatchKind::Glyphs(blend), _, _) => {
                    let Some((Some(prims), group)) = &glyphs else {
                        continue;
                    };
                    let i = BLENDS.iter().position(|x| *x == blend).unwrap_or(0);
                    pass.set_pipeline(&self.glyphs[i]);
                    pass.set_bind_group(0, group, &[]);
                    pass.set_vertex_buffer(0, prims.slice(..));
                    pass.draw(0..6, batch.range.clone());
                }
                _ => {}
            }
        }
    }
}

/// Which draw a persisted canvas holds: draws are applied once each, and a
/// new epoch (a fresh start of the script) starts from a clear canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawId {
    /// Changes whenever the script starts fresh.
    pub epoch: u64,
    /// The frame drawn.
    pub frame: u64,
    /// Unique per `draw()` call.
    pub serial: u64,
}

/// A vector layer's buffer (`features/script-drawing.md` → The buffer),
/// kept between renders. A draw is applied once: rendering again without a
/// new draw shows the same texture.
///
/// With `meta.persist` it keeps two textures: the buffer after the latest
/// frame, and before it, so drawing the same frame again (the preview
/// redraws after a parameter edit) replaces that frame's drawing instead of
/// adding to it. Without, one texture is cleared for every draw.
#[derive(Default)]
pub struct VectorCanvas {
    textures: Vec<wgpu::Texture>,
    /// What the textures were made for; a change starts from a clear
    /// buffer.
    shape: Option<CanvasShape>,
    /// The texture holding the buffer after `last`.
    current: usize,
    last: Option<DrawId>,
    /// Pixel mode's upload texture, while the layer is in pixel mode.
    pixels: Option<PixelTexture>,
}

/// Where a pixel-mode buffer is uploaded before it's drawn into the canvas:
/// sRGB-encoded BGRA8, straight alpha, as `mvs_script::draw::Pixels` holds
/// it.
struct PixelTexture {
    texture: wgpu::Texture,
    size: [u32; 2],
    /// Decodes sRGB to linear when sampled, for linear blending.
    srgb: wgpu::TextureView,
    /// The stored numbers, for linear blending off.
    raw: wgpu::TextureView,
}

impl PixelTexture {
    fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pixel buffer"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[wgpu::TextureFormat::Bgra8Unorm],
        });
        let view = |format| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(format),
                ..Default::default()
            })
        };
        Self {
            srgb: view(wgpu::TextureFormat::Bgra8UnormSrgb),
            raw: view(wgpu::TextureFormat::Bgra8Unorm),
            texture,
            size,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CanvasShape {
    size: [u32; 2],
    mips: u32,
    persist: bool,
    linear_blending: bool,
}

/// A vector-mode script layer's content: its latest draw list and where its
/// buffer goes.
pub struct Vector {
    pub list: Arc<DrawList>,
    pub id: DrawId,
    pub canvas: Arc<Mutex<VectorCanvas>>,
    pub persist: bool,
    /// `W`, `H`: the buffer in script pixels.
    pub buffer: [u32; 2],
    /// Render the buffer at the canvas's render size instead of `buffer`
    /// (`meta.resolution` unset, so the preview scale applies).
    pub follow_preview: bool,
    pub fit: Fit,
    pub smooth: bool,
}

/// The mip levels a `smooth` buffer of `size` texels needs when shown
/// `shrink` times smaller: enough that the last is no larger than shown.
fn mip_count(size: [u32; 2], shrink: f64, smooth: bool) -> u32 {
    let full = 32 - size[0].max(size[1]).max(1).leading_zeros();
    if !smooth || !shrink.is_finite() || shrink <= 1.0 {
        return 1;
    }
    (1 + shrink.log2().ceil() as u32).min(full)
}

impl Vector {
    /// The buffer texture's size in texels.
    fn texture_size(&self, target: &LayerTarget) -> [u32; 2] {
        if self.follow_preview {
            target.canvas
        } else {
            self.buffer
        }
        .map(|v| v.max(1))
    }

    fn build(&self, ctx: &DrawContext, size: [u32; 2]) -> Built {
        let [bw, bh] = self.buffer.map(|v| f64::from(v.max(1)));
        let texel_from_buffer = Affine2 {
            a: f64::from(size[0]) / bw,
            b: 0.0,
            c: 0.0,
            d: f64::from(size[1]) / bh,
            tx: 0.0,
            ty: 0.0,
        };
        build(&self.list, &texel_from_buffer, size, ctx.linear_blending)
    }

    /// Draws the list into the canvas unless it already holds this draw.
    fn update(
        &self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        canvas: &mut VectorCanvas,
        shape: CanvasShape,
    ) {
        if canvas.shape != Some(shape) {
            let count = if shape.persist { 2 } else { 1 };
            canvas.textures = (0..count)
                .map(|_| buffer_texture(ctx.device, shape.size, shape.mips))
                .collect();
            canvas.shape = Some(shape);
            canvas.current = 0;
            canvas.last = None;
        }
        let id = self.id;
        if canvas.last == Some(id) {
            return;
        }
        // The texture the base comes from, if any; the draw goes to the
        // other one (or the only one).
        let base = match canvas.last {
            _ if !shape.persist => None,
            // The same frame again: start from the buffer before it.
            Some(l) if l.epoch == id.epoch && l.frame == id.frame => Some(1 - canvas.current),
            Some(l) if l.epoch == id.epoch => Some(canvas.current),
            _ => None,
        };
        let dst = match (shape.persist, base) {
            (false, _) => 0,
            (true, Some(b)) => 1 - b,
            (true, None) => 1 - canvas.current,
        };
        let level0 = mip_view(&canvas.textures[dst], 0);
        match base {
            Some(b) => copy(
                encoder,
                &canvas.textures[b],
                &canvas.textures[dst],
                shape.size,
            ),
            None => clear(encoder, &level0),
        }
        match &self.list.pixels {
            Some(pixels) => draw_pixels(ctx, encoder, canvas, pixels, &level0),
            None => {
                canvas.pixels = None;
                let built = self.build(ctx, shape.size);
                ctx.vector.draw(
                    ctx.device,
                    ctx.queue,
                    encoder,
                    &level0,
                    &built,
                    self.smooth,
                    ctx.linear_blending,
                );
            }
        }
        for level in 1..shape.mips {
            let view = mip_view(&canvas.textures[dst], level);
            clear(encoder, &view);
            ctx.image.quad(
                ctx.device,
                encoder,
                &view,
                Quad {
                    src: &mip_view(&canvas.textures[dst], level - 1),
                    sampler: Sampling::Clamp,
                    straight: false,
                    tint: [1.0; 4],
                    ndc: [-1.0, 1.0, 1.0, -1.0],
                    uv: Rect::UNIT,
                },
            );
        }
        canvas.current = dst;
        canvas.last = Some(id);
    }
}

impl LayerContent for Vector {
    fn draw(
        &mut self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        target: &LayerTarget,
    ) {
        let units = target.canvas.map(|v| f64::from(v) / target.unit);
        let placement = fit_rect(self.buffer, units, self.fit);
        let corner0 = target.texel_from_units(placement.dst.x, placement.dst.y);
        let corner1 = target.texel_from_units(
            placement.dst.x + placement.dst.w,
            placement.dst.y + placement.dst.h,
        );
        let size = self.texture_size(target);
        // How many times smaller than its texture the buffer shows.
        let shown = [
            (corner1[0] - corner0[0]) / placement.uv.w,
            (corner1[1] - corner0[1]) / placement.uv.h,
        ];
        let shrink = (f64::from(size[0]) / shown[0]).max(f64::from(size[1]) / shown[1]);
        let shape = CanvasShape {
            size,
            mips: mip_count(size, shrink, self.smooth),
            persist: self.persist,
            linear_blending: ctx.linear_blending,
        };
        let mut canvas = self.canvas.lock().unwrap_or_else(PoisonError::into_inner);
        self.update(ctx, encoder, &mut canvas, shape);
        let src = canvas.textures[canvas.current].create_view(&Default::default());
        let [x0, y0] = target.ndc_from_texel(corner0);
        let [x1, y1] = target.ndc_from_texel(corner1);
        ctx.image.quad(
            ctx.device,
            encoder,
            target.view,
            Quad {
                src: &src,
                sampler: if self.smooth {
                    Sampling::Clamp
                } else {
                    Sampling::Nearest
                },
                straight: false,
                tint: [1.0; 4],
                ndc: [x0, y0, x1, y1],
                uv: placement.uv,
            },
        );
    }
}

/// Pixel mode: uploads the buffer and draws it over the whole (cleared)
/// canvas level `view`, texel for texel when the sizes match.
fn draw_pixels(
    ctx: &DrawContext,
    encoder: &mut wgpu::CommandEncoder,
    canvas: &mut VectorCanvas,
    pixels: &Pixels,
    view: &wgpu::TextureView,
) {
    let [w, h] = pixels.size;
    if w == 0 || h == 0 || pixels.bgra.len() as u64 != u64::from(w) * u64::from(h) * 4 {
        return;
    }
    if canvas.pixels.as_ref().map(|p| p.size) != Some(pixels.size) {
        canvas.pixels = Some(PixelTexture::new(ctx.device, pixels.size));
    }
    let upload = canvas.pixels.as_ref().expect("just made");
    ctx.queue.write_texture(
        upload.texture.as_image_copy(),
        &pixels.bgra,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    ctx.image.quad(
        ctx.device,
        encoder,
        view,
        Quad {
            src: if ctx.linear_blending {
                &upload.srgb
            } else {
                &upload.raw
            },
            sampler: Sampling::Nearest,
            straight: true,
            tint: [1.0; 4],
            ndc: [-1.0, 1.0, 1.0, -1.0],
            uv: Rect::UNIT,
        },
    );
}

/// A buffer texture with `mips` levels, drawable and sampleable.
fn buffer_texture(device: &wgpu::Device, size: [u32; 2], mips: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("vector buffer"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: LAYER_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn mip_view(texture: &wgpu::Texture, level: u32) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        base_mip_level: level,
        mip_level_count: Some(1),
        ..Default::default()
    })
}

fn copy(
    encoder: &mut wgpu::CommandEncoder,
    src: &wgpu::Texture,
    dst: &wgpu::Texture,
    size: [u32; 2],
) {
    encoder.copy_texture_to_texture(
        src.as_image_copy(),
        dst.as_image_copy(),
        wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
    );
}

#[cfg(test)]
mod tests {
    use mvs_script::draw::Draw;

    use super::*;

    const SIZE: [u32; 2] = [200, 100];

    /// Units → texels for a 200×100 target at one texel per unit.
    fn place() -> Affine2 {
        Affine2::translate(100.0, 50.0)
    }

    fn draw(shape: Shape, blend: Blend) -> DrawCmd {
        DrawCmd::Draw(Draw {
            shape,
            xf: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            color: [1.0, 0.0, 0.0, 1.0],
            blend,
        })
    }

    fn circle(r: f32) -> Shape {
        Shape::Circle { c: [0.0, 0.0], r }
    }

    fn built(cmds: Vec<DrawCmd>) -> Built {
        build(
            &DrawList {
                cmds,
                ..DrawList::default()
            },
            &place(),
            SIZE,
            false,
        )
    }

    fn asset(name: &str) -> Arc<ImageAsset> {
        Arc::new(ImageAsset {
            path: name.into(),
            data: crate::image::ImageData::new([4, 2], vec![255; 32]).unwrap(),
            hash: 0,
        })
    }

    fn image(image: &Arc<ImageAsset>, src: [f32; 4], at: [f32; 2], size: [f32; 2]) -> Shape {
        Shape::Image {
            image: image.clone(),
            src,
            at,
            size,
        }
    }

    #[test]
    fn images_batch_by_image_and_map_their_part() {
        let (a, b) = (asset("a"), asset("b"));
        let whole = [0.0, 0.0, 4.0, 2.0];
        let mut transparent = draw(image(&a, whole, [0.0, 0.0], [4.0, 2.0]), Blend::Normal);
        if let DrawCmd::Draw(d) = &mut transparent {
            d.color = [0.0; 4];
        }
        let out = built(vec![
            // The pen's color doesn't matter to an image.
            transparent,
            draw(
                image(&a, [2.0, 0.0, 2.0, 1.0], [10.0, 0.0], [-4.0, 2.0]),
                Blend::Normal,
            ),
            draw(image(&b, whole, [0.0, 0.0], [4.0, 2.0]), Blend::Normal),
            draw(image(&a, whole, [0.0, 0.0], [4.0, 2.0]), Blend::Add),
            draw(circle(1.0), Blend::Normal),
            // Nothing to draw.
            draw(image(&a, whole, [0.0, 0.0], [0.0, 2.0]), Blend::Normal),
            draw(image(&a, whole, [f32::NAN, 0.0], [4.0, 2.0]), Blend::Normal),
        ]);
        assert_eq!(out.images.len(), 2);
        assert!(Arc::ptr_eq(&out.images[0], &a) && Arc::ptr_eq(&out.images[1], &b));
        let kinds: Vec<_> = out
            .batches
            .iter()
            .map(|b| (b.kind, b.range.clone()))
            .collect();
        let images = |blend, image| BatchKind::Images { blend, image };
        assert_eq!(
            kinds,
            [
                (images(Blend::Normal, 0), 0..2),
                (images(Blend::Normal, 1), 2..3),
                (images(Blend::Add, 0), 3..4),
                (BatchKind::Shapes(Blend::Normal), 0..1),
            ]
        );
        // The sprite: the right half's top row, flipped from x = 10 to 6,
        // with a texel's margin around it.
        let p = out.image_prims[1];
        assert_eq!(p.uv, [0.5, 0.0, 1.0, 0.5]);
        assert_eq!(p.dst, [10.0, 0.0, 6.0, 2.0]);
        assert_eq!(p.rect, [5.0, -1.0, 11.0, 3.0]);
    }

    fn text(s: &str, at: [f32; 2], size: f32) -> Shape {
        let layout = mvs_script::fonts::Shaper::new(Some(mvs_script::fonts::bundled_db())).layout(
            &mvs_script::fonts::ScriptFont::default(),
            size,
            s,
            false,
        );
        Shape::Text {
            runs: layout.runs,
            at,
            size,
        }
    }

    fn with_xf(cmd: DrawCmd, xf: [f32; 6]) -> DrawCmd {
        match cmd {
            DrawCmd::Draw(d) => DrawCmd::Draw(Draw { xf, ..d }),
            other => other,
        }
    }

    #[test]
    fn text_becomes_glyph_quads_snapped_to_texels() {
        let out = built(vec![
            draw(text("Hi", [10.3, 20.6], 16.0), Blend::Normal),
            draw(text("Hi", [10.3, 20.6], 16.0), Blend::Add),
            // Rotated: not snapped.
            with_xf(
                draw(text("Hi", [10.3, 20.6], 16.0), Blend::Add),
                [0.0, -1.0, 1.0, 0.0, 0.0, 0.0],
            ),
            // Too small to show.
            draw(text("Hi", [0.0, 0.0], 0.3), Blend::Add),
        ]);
        let kinds: Vec<_> = out
            .batches
            .iter()
            .map(|b| (b.kind, b.range.clone()))
            .collect();
        assert_eq!(
            kinds,
            [
                (BatchKind::Glyphs(Blend::Normal), 0..2),
                (BatchKind::Glyphs(Blend::Add), 2..6),
            ]
        );
        let q = &out.glyphs[0];
        assert_eq!((q.key.px, q.scale), (16, 1.0));
        // Units → texels adds (100, 50): whole texels after snapping.
        let texel = [q.origin[0] + 100.0, q.origin[1] + 50.0];
        assert_eq!(texel, texel.map(f32::round), "{texel:?}");
        assert!((q.origin[0] - 10.3).abs() <= 0.5);
        let r = &out.glyphs[4];
        assert_eq!(r.origin[0], 10.3, "rotated text keeps its fractions");
    }

    #[test]
    fn glyphs_rasterize_at_the_buffer_to_texture_ratio() {
        // A Half preview: half a texel per buffer pixel.
        let half = Affine2 {
            a: 0.5,
            b: 0.0,
            c: 0.0,
            d: 0.5,
            tx: 0.0,
            ty: 0.0,
        };
        let list = DrawList {
            cmds: vec![
                draw(text("H", [0.0, 0.0], 15.0), Blend::Normal),
                // `scale()` scales the quads, not the raster size.
                with_xf(
                    draw(text("H", [0.0, 0.0], 15.0), Blend::Normal),
                    [3.0, 0.0, 0.0, 3.0, 0.0, 0.0],
                ),
            ],
            pixels: None,
        };
        let out = build(&list, &half, SIZE, false);
        assert_eq!(out.glyphs[0].key.px, 8, "15 × ½, rounded");
        assert_eq!(out.glyphs[0].scale, 15.0 / 8.0);
        assert_eq!(out.glyphs[1].key, out.glyphs[0].key);
    }

    #[test]
    fn mip_levels_follow_the_shrink() {
        let size = [256, 144];
        assert_eq!(mip_count(size, 1.0, true), 1, "shown 1:1");
        assert_eq!(mip_count(size, 0.5, true), 1, "enlarged");
        assert_eq!(mip_count(size, 4.0, false), 1, "nearest");
        assert_eq!(mip_count(size, 4.0, true), 3, "256 → 64 needs 256, 128, 64");
        assert_eq!(mip_count(size, 3.0, true), 3);
        // Never past a 1×1 level, and nothing odd from bad numbers.
        assert_eq!(mip_count(size, 1e9, true), 9);
        assert_eq!(mip_count(size, f64::NAN, true), 1);
        assert_eq!(mip_count(size, f64::INFINITY, true), 1);
    }

    #[test]
    fn consecutive_alike_commands_share_a_batch() {
        let tri = Shape::Poly {
            points: vec![[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]],
        };
        let b = built(vec![
            draw(circle(1.0), Blend::Normal),
            draw(circle(2.0), Blend::Normal),
            draw(circle(3.0), Blend::Add),
            draw(tri.clone(), Blend::Add),
            draw(tri, Blend::Add),
            DrawCmd::Fade(0.5),
            draw(circle(4.0), Blend::Add),
            DrawCmd::Clear([0.0; 4]),
        ]);
        let kinds: Vec<_> = b
            .batches
            .iter()
            .map(|b| (b.kind, b.range.clone()))
            .collect();
        assert_eq!(
            kinds,
            [
                (BatchKind::Shapes(Blend::Normal), 0..2),
                (BatchKind::Shapes(Blend::Add), 2..3),
                (BatchKind::Triangles(TriBlend::Shape(Blend::Add)), 0..6),
                (BatchKind::Triangles(TriBlend::Fade), 6..12),
                (BatchKind::Shapes(Blend::Add), 3..4),
                (BatchKind::Triangles(TriBlend::Replace), 12..18),
            ]
        );
        assert_eq!(b.prims.len(), 4);
        assert_eq!(b.vertices.len(), 18);
    }

    #[test]
    fn circle_quad_maps_to_clip_space() {
        let b = built(vec![draw(circle(10.0), Blend::Normal)]);
        let p = b.prims[0];
        assert_eq!(p.kind(), Kind::Circle as u32 as f32);
        assert_eq!(p.shape, [0.0, 0.0, 10.0, 0.0]);
        // One texel of margin for the anti-aliased edge.
        assert_eq!(p.rect, [-11.0, -11.0, 11.0, 11.0]);
        // The center of the canvas is the center of clip space; y flips.
        let m = Affine2 {
            a: f64::from(p.m0[0]),
            b: f64::from(p.m0[1]),
            tx: f64::from(p.m0[2]),
            c: f64::from(p.m1[0]),
            d: f64::from(p.m1[1]),
            ty: f64::from(p.m1[2]),
        };
        assert_eq!(m.apply([0.0, 0.0]), [0.0, 0.0]);
        let [x, y] = m.apply([100.0, 50.0]);
        assert!((x - 1.0).abs() < 1e-6 && (y + 1.0).abs() < 1e-6, "{x} {y}");
        assert_eq!(p.color, [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn hairlines_are_a_texel_wide_and_fainter() {
        let b = built(vec![draw(
            Shape::Line {
                a: [0.0, 0.0],
                b: [10.0, 0.0],
                width: 0.25,
            },
            Blend::Normal,
        )]);
        let p = b.prims[0];
        assert_eq!(p.m0[3], 0.5, "half a texel");
        assert_eq!(p.color, [0.25, 0.0, 0.0, 0.25]);
        let none = built(vec![draw(
            Shape::Ring {
                c: [0.0, 0.0],
                r: 5.0,
                width: 0.0,
            },
            Blend::Normal,
        )]);
        assert!(none.prims.is_empty());
    }

    #[test]
    fn transforms_scale_the_margin() {
        let mut cmd = draw(circle(10.0), Blend::Normal);
        if let DrawCmd::Draw(d) = &mut cmd {
            d.xf = [4.0, 0.0, 0.0, 4.0, 0.0, 0.0];
        }
        let p = built(vec![cmd]).prims[0];
        // One texel is a quarter of a local unit.
        assert_eq!(p.rect, [-10.25, -10.25, 10.25, 10.25]);
    }

    #[test]
    fn undrawable_shapes_are_skipped() {
        let mut collapsed = draw(circle(10.0), Blend::Normal);
        if let DrawCmd::Draw(d) = &mut collapsed {
            d.xf = [0.0; 6];
        }
        let mut transparent = draw(circle(10.0), Blend::Normal);
        if let DrawCmd::Draw(d) = &mut transparent {
            d.color[3] = 0.0;
        }
        let b = built(vec![
            collapsed,
            transparent,
            draw(circle(f32::INFINITY), Blend::Normal),
            draw(
                Shape::Line {
                    a: [f32::NAN, 0.0],
                    b: [1.0, 1.0],
                    width: 1.0,
                },
                Blend::Normal,
            ),
            draw(
                Shape::Poly {
                    points: vec![[0.0, 0.0], [f32::NAN, 1.0], [1.0, 0.0]],
                },
                Blend::Normal,
            ),
            draw(
                Shape::Poly {
                    points: vec![[0.0, 0.0], [1.0, 1.0]],
                },
                Blend::Normal,
            ),
            draw(
                Shape::PolyLine {
                    points: vec![[0.0, 0.0]],
                    width: 1.0,
                },
                Blend::Normal,
            ),
            DrawCmd::Fade(0.0),
        ]);
        assert_eq!(b, Built::default());
    }

    #[test]
    fn huge_coordinates_dont_panic() {
        let b = built(vec![
            draw(
                Shape::Poly {
                    points: vec![[-3e38, -3e38], [3e38, -3e38], [0.0, 3e38], [1e-38, 0.0]],
                },
                Blend::Normal,
            ),
            draw(circle(3e38), Blend::Normal),
        ]);
        assert!(b.vertices.len().is_multiple_of(3));
    }

    #[test]
    fn polylines_are_closed_line_runs() {
        let b = built(vec![draw(
            Shape::PolyLine {
                points: vec![[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]],
                width: 2.0,
            },
            Blend::Screen,
        )]);
        let shapes: Vec<_> = b.prims.iter().map(|p| p.shape).collect();
        assert_eq!(
            shapes,
            [
                [0.0, 0.0, 10.0, 0.0],
                [10.0, 0.0, 0.0, 10.0],
                [0.0, 10.0, 0.0, 0.0],
            ]
        );
        assert_eq!(b.batches.len(), 1);
    }

    #[test]
    fn polygon_fill_is_nonzero() {
        // A square traced twice the same way: still one square, so the
        // triangles cover its area once.
        let sq = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let mut points = sq.to_vec();
        points.extend(sq);
        let tris = tessellate(&points).unwrap();
        let area: f32 = tris
            .chunks(3)
            .map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]];
                ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
            })
            .sum();
        assert!((area - 100.0).abs() < 1e-3, "{area}");
    }

    #[test]
    fn clear_and_fade_colors() {
        let b = build(
            &DrawList {
                cmds: vec![DrawCmd::Clear([1.0, 1.0, 1.0, 0.5]), DrawCmd::Fade(0.25)],
                pixels: None,
            },
            &place(),
            SIZE,
            true,
        );
        assert_eq!(b.vertices[0].color, [0.5, 0.5, 0.5, 0.5]);
        assert_eq!(b.vertices[6].color, [0.0, 0.0, 0.0, 0.25]);
    }
}
