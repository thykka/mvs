//! The image layer on the GPU (`features/compositor.md` → Image layer): image
//! textures with mipmaps, and [`Image`], the [`LayerContent`] that draws one
//! with a fit mode.

use std::sync::Arc;

use mvs_core::project::Fit;
use wgpu::util::DeviceExt;

use crate::compositor::{
    clear, fullscreen_pass, fullscreen_pipeline, texture, texture_entry, uniform_entry,
};
use crate::content::{DrawContext, LAYER_FORMAT, LayerContent, LayerTarget};
use crate::fit::{Rect, blur_plan, fit_rect};
use crate::image::ImageData;

/// An image on the GPU: sRGB-encoded RGBA8, straight alpha, with mipmaps.
pub struct ImageTexture {
    /// The uploaded level 0's size, which can be smaller than the file's (see
    /// [`ImageData::first_level_within`]).
    pub size: [u32; 2],
    /// Decodes sRGB to linear when sampled, for linear blending.
    srgb: wgpu::TextureView,
    /// The stored numbers, for linear blending off.
    raw: wgpu::TextureView,
}

impl ImageTexture {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, data: &ImageData) -> Self {
        let first = data.first_level_within(device.limits().max_texture_dimension_2d);
        let levels: Vec<_> = data.levels[first..]
            .iter()
            .map(|l| (l.size, l.pixels.as_slice()))
            .collect();
        Self::upload(device, queue, &levels)
    }

    /// One RGBA8 image (sRGB-encoded) without mipmaps, such as a video
    /// frame: building mips on the CPU costs more than a frame's budget.
    /// `None` if `pixels` isn't `size` or the device can't hold it.
    pub fn from_rgba(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: [u32; 2],
        pixels: &[u8],
    ) -> Option<Self> {
        let max = device.limits().max_texture_dimension_2d;
        let [w, h] = size;
        let fits = w > 0 && h > 0 && w <= max && h <= max;
        (fits && pixels.len() as u64 == u64::from(w) * u64::from(h) * 4)
            .then(|| Self::upload(device, queue, &[(size, pixels)]))
    }

    /// Uploads mip levels, level 0 first.
    fn upload(device: &wgpu::Device, queue: &wgpu::Queue, levels: &[([u32; 2], &[u8])]) -> Self {
        let size = levels[0].0;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("image"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
        });
        for (mip, (level_size, pixels)) in levels.iter().enumerate() {
            let [w, h] = *level_size;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: mip as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                pixels,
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
        }
        let view = |format| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(format),
                ..Default::default()
            })
        };
        Self {
            size,
            srgb: view(wgpu::TextureFormat::Rgba8UnormSrgb),
            raw: view(wgpu::TextureFormat::Rgba8Unorm),
        }
    }

    pub(crate) fn view(&self, linear_blending: bool) -> &wgpu::TextureView {
        if linear_blending {
            &self.srgb
        } else {
            &self.raw
        }
    }
}

/// An image layer's content for one frame.
pub struct Image {
    pub texture: Arc<ImageTexture>,
    pub fit: Fit,
    /// `blur_extend`: the backdrop's Gaussian standard deviation, in units.
    pub blur: f64,
    /// `blur_extend`: how much the backdrop is darkened, 0 (not at all) to 1
    /// (black).
    pub dim: f64,
}

impl LayerContent for Image {
    fn draw(
        &mut self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        target: &LayerTarget,
    ) {
        let canvas = target.canvas.map(|v| f64::from(v) / target.unit);
        let placement = fit_rect(self.texture.size, canvas, self.fit);
        let src = self.texture.view(ctx.linear_blending);
        let sampler = if self.fit == Fit::MirrorExtend {
            Sampling::Mirror
        } else {
            Sampling::Clamp
        };
        if self.fit == Fit::BlurExtend {
            self.backdrop(ctx, encoder, target, canvas);
        }
        let [x0, y0] =
            target.ndc_from_texel(target.texel_from_units(placement.dst.x, placement.dst.y));
        let [x1, y1] = target.ndc_from_texel(target.texel_from_units(
            placement.dst.x + placement.dst.w,
            placement.dst.y + placement.dst.h,
        ));
        ctx.image.quad(
            ctx.device,
            encoder,
            target.view,
            Quad {
                src,
                sampler,
                straight: true,
                tint: [1.0; 4],
                ndc: [x0, y0, x1, y1],
                uv: placement.uv,
            },
        );
    }
}

impl Image {
    /// The `blur_extend` backdrop: the `cover`-fitted image, rendered at a
    /// reduced size, blurred, then drawn over the canvas, dimmed.
    fn backdrop(
        &self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        target: &LayerTarget,
        canvas: [f64; 2],
    ) {
        let cover = fit_rect(self.texture.size, canvas, Fit::Cover);
        let plan = blur_plan(self.blur * target.unit);
        let work = plan.work_size(target.canvas);
        let views = [0, 1].map(|_| texture(ctx.device, "backdrop", work, LAYER_FORMAT));
        clear(encoder, &views[0]);
        ctx.image.quad(
            ctx.device,
            encoder,
            &views[0],
            Quad {
                src: self.texture.view(ctx.linear_blending),
                sampler: Sampling::Clamp,
                straight: true,
                tint: [1.0; 4],
                ndc: [-1.0, 1.0, 1.0, -1.0],
                uv: cover.uv,
            },
        );
        if plan.radius > 0 {
            for (dir, (from, to)) in [[1, 0], [0, 1]].into_iter().zip([(0, 1), (1, 0)]) {
                ctx.image.blur(
                    ctx.device,
                    encoder,
                    &views[from],
                    &views[to],
                    BlurParams {
                        dir,
                        radius: plan.radius as i32,
                        sigma: plan.sigma as f32,
                    },
                );
            }
        }
        let k = (1.0 - self.dim).clamp(0.0, 1.0) as f32;
        let [x0, y0] =
            target.ndc_from_texel(target.texel_from_units(-canvas[0] / 2.0, -canvas[1] / 2.0));
        let [x1, y1] =
            target.ndc_from_texel(target.texel_from_units(canvas[0] / 2.0, canvas[1] / 2.0));
        ctx.image.quad(
            ctx.device,
            encoder,
            target.view,
            Quad {
                src: &views[0],
                sampler: Sampling::Clamp,
                straight: false,
                tint: [k, k, k, 1.0],
                ndc: [x0, y0, x1, y1],
                uv: Rect::UNIT,
            },
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sampling {
    /// Smooth (linear, with mipmaps), clamped to the edge.
    Clamp,
    /// Smooth, mirror-repeated.
    Mirror,
    /// Nearest texel, clamped to the edge.
    Nearest,
}

/// One textured quad.
pub(crate) struct Quad<'a> {
    pub src: &'a wgpu::TextureView,
    pub sampler: Sampling,
    /// Whether `src` holds straight alpha (images) or premultiplied (work
    /// textures).
    pub straight: bool,
    /// Multiplies the premultiplied result.
    pub tint: [f32; 4],
    /// Normalized device coordinates of the top-left and bottom-right corners.
    pub ndc: [f32; 4],
    /// The texture coordinates across the quad.
    pub uv: Rect,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct QuadParams {
    tint: [f32; 4],
    straight: u32,
    _pad: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct QuadVertex {
    pos: [f32; 2],
    uv: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BlurParams {
    dir: [i32; 2],
    radius: i32,
    sigma: f32,
}

/// The pipelines image content draws with.
pub struct ImagePipeline {
    quad_layout: wgpu::BindGroupLayout,
    quad: wgpu::RenderPipeline,
    blur_layout: wgpu::BindGroupLayout,
    blur: wgpu::RenderPipeline,
    clamp: wgpu::Sampler,
    mirror: wgpu::Sampler,
    nearest: wgpu::Sampler,
}

impl ImagePipeline {
    pub fn new(device: &wgpu::Device) -> Self {
        let quad_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image quad"),
            entries: &[
                uniform_entry(0),
                texture_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/image.wgsl"));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("image quad"),
            bind_group_layouts: &[Some(&quad_layout)],
            immediate_size: 0,
        });
        let quad = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("image quad"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<QuadVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: LAYER_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let blur_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blur"),
            entries: &[uniform_entry(0), texture_entry(1)],
        });
        let blur_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/blur.wgsl"));
        let sampler = |label, mode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: mode,
                address_mode_v: mode,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            })
        };
        Self {
            quad,
            blur: fullscreen_pipeline(device, "blur", &blur_shader, &blur_layout, LAYER_FORMAT),
            quad_layout,
            blur_layout,
            clamp: sampler("image clamp", wgpu::AddressMode::ClampToEdge),
            mirror: sampler("image mirror", wgpu::AddressMode::MirrorRepeat),
            nearest: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("image nearest"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                ..Default::default()
            }),
        }
    }

    /// Draws `q` over what `target` already holds, with normal blending.
    pub(crate) fn quad(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        q: Quad,
    ) {
        let params = QuadParams {
            tint: q.tint,
            straight: u32::from(q.straight),
            _pad: [0; 3],
        };
        let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("image quad params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let sampler = match q.sampler {
            Sampling::Clamp => &self.clamp,
            Sampling::Mirror => &self.mirror,
            Sampling::Nearest => &self.nearest,
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image quad"),
            layout: &self.quad_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(q.src),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        let [x0, y0, x1, y1] = q.ndc;
        let (u0, v0) = (q.uv.x as f32, q.uv.y as f32);
        let (u1, v1) = ((q.uv.x + q.uv.w) as f32, (q.uv.y + q.uv.h) as f32);
        let v = |pos, uv| QuadVertex { pos, uv };
        let (tl, tr) = (v([x0, y0], [u0, v0]), v([x1, y0], [u1, v0]));
        let (bl, br) = (v([x0, y1], [u0, v1]), v([x1, y1], [u1, v1]));
        let vertices = [tl, bl, br, tl, br, tr];
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("image quad vertices"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("image quad"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.quad);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..6, 0..1);
    }

    /// One blur direction: reads `src`, overwrites `dst` (same size).
    fn blur(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        dst: &wgpu::TextureView,
        params: BlurParams,
    ) {
        let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("blur params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blur"),
            layout: &self.blur_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(src),
                },
            ],
        });
        fullscreen_pass(encoder, "blur", dst, &self.blur, &bind_group);
    }
}
