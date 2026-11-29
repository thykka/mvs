//! The compositor: renders one frame on the GPU, the same way for preview
//! and export (`features/compositor.md` → Frame pipeline).
//!
//! For each layer, bottom to top: clear a pooled layer texture, let the
//! content draw into it, run the effect stack by ping-ponging between two
//! layer textures, then composite the result onto the accumulator. Every
//! composite is a full-canvas pass that reads one accumulator and writes the
//! other, so all blend modes, including multiply, use the exact formulas from
//! the spec. Last, the accumulator is converted into the RGBA8 output.

use std::collections::BTreeMap;

use mvs_core::project::{BlendMode, Compositing, Project};
use wgpu::util::DeviceExt;

use crate::content::{DrawContext, Effect, FillPipeline, LAYER_FORMAT, LayerContent, LayerTarget};
use crate::filter::gpu::FilterPipelines;
use crate::geometry::{self, LayerSpace};
use crate::image_layer::ImagePipeline;
use crate::text_layer::TextPipeline;
use crate::units::{PreviewScale, RenderSize};
use crate::vector::VectorPipeline;

/// The accumulator's format: RGBA16F, premultiplied alpha.
pub const ACCUMULATOR_FORMAT: wgpu::TextureFormat = LAYER_FORMAT;

/// The output texture: RGBA8 holding sRGB-encoded values, composited over
/// opaque black. Display and readback both use it.
pub const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Frame-wide settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameSettings {
    pub size: RenderSize,
    /// The project's "Linear blending" toggle.
    pub linear_blending: bool,
}

impl FrameSettings {
    /// The project's output size at `scale`, with its blending setting.
    pub fn for_project(project: &Project, scale: PreviewScale) -> Self {
        let out = &project.output;
        Self {
            size: RenderSize::scaled(out.width, out.height, scale),
            linear_blending: out.linear_blending,
        }
    }
}

/// One layer to draw, with its effective (modulated) parameters.
pub struct LayerInput<'a> {
    pub compositing: &'a Compositing,
    /// The fade factor at this frame's time.
    pub fade: f64,
    pub content: &'a mut dyn LayerContent,
    /// The effect stack, applied in order: the `"layer"` filters above the
    /// layer (`features/filter-layers.md` → Scope and chains).
    pub effects: &'a mut [Box<dyn Effect>],
}

/// One step of a frame, bottom to top.
pub enum FrameItem<'a> {
    /// A layer, with its effect stack, composited onto the accumulator.
    Layer(LayerInput<'a>),
    /// A `"below"` filter: filters the accumulator in place.
    Filter(&'a mut dyn Effect),
}

impl<'a> From<LayerInput<'a>> for FrameItem<'a> {
    fn from(layer: LayerInput<'a>) -> Self {
        FrameItem::Layer(layer)
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CompositeParams {
    m0: [f32; 4],
    m1: [f32; 4],
    layer_size: [f32; 2],
    edge_scale: [f32; 2],
    alpha: f32,
    mode: u32,
    _pad: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct OutputParams {
    linear_blending: u32,
    _pad: [u32; 3],
}

pub(crate) fn blend_index(mode: BlendMode) -> u32 {
    match mode {
        BlendMode::Normal => 0,
        BlendMode::Add => 1,
        BlendMode::Screen => 2,
        BlendMode::Multiply => 3,
        BlendMode::Difference => 4,
    }
}

/// Canvas-sized targets, recreated when the render size changes.
struct CanvasTargets {
    size: RenderSize,
    accumulators: [wgpu::TextureView; 2],
    output: wgpu::Texture,
    output_view: wgpu::TextureView,
}

/// Pairs of layer textures by size, reused between frames. A size no frame
/// used is dropped at the end of the next frame.
#[derive(Default)]
struct TexturePool {
    pairs: BTreeMap<[u32; 2], (bool, [wgpu::TextureView; 2])>,
}

impl TexturePool {
    fn begin_frame(&mut self) {
        for (used, _) in self.pairs.values_mut() {
            *used = false;
        }
    }

    fn pair(&mut self, device: &wgpu::Device, size: [u32; 2]) -> [wgpu::TextureView; 2] {
        let (used, views) = self.pairs.entry(size).or_insert_with(|| {
            (
                false,
                [0, 1].map(|_| texture(device, "layer", size, LAYER_FORMAT)),
            )
        });
        *used = true;
        views.clone()
    }

    fn end_frame(&mut self) {
        self.pairs.retain(|_, (used, _)| *used);
    }
}

pub(crate) fn create_texture(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

pub(crate) fn texture(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    create_texture(device, label, size, format).create_view(&Default::default())
}

pub(crate) fn clear(encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
}

pub(crate) fn fullscreen_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                // Every pixel is overwritten.
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

pub(crate) fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &str,
    shader: &wgpu::ShaderModule,
    bind_group_layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(bind_group_layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

pub(crate) fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

pub struct Compositor {
    composite_layout: wgpu::BindGroupLayout,
    composite: wgpu::RenderPipeline,
    output_layout: wgpu::BindGroupLayout,
    output: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    fill: FillPipeline,
    image: ImagePipeline,
    text: TextPipeline,
    vector: VectorPipeline,
    filters: FilterPipelines,
    pool: TexturePool,
    canvas: Option<CanvasTargets>,
}

impl Compositor {
    pub fn new(device: &wgpu::Device) -> Self {
        let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("composite"),
            entries: &[
                uniform_entry(0),
                texture_entry(1),
                texture_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let output_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("output"),
            entries: &[uniform_entry(0), texture_entry(1)],
        });
        let composite_shader =
            device.create_shader_module(wgpu::include_wgsl!("shaders/composite.wgsl"));
        let output_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/output.wgsl"));
        Self {
            composite: fullscreen_pipeline(
                device,
                "composite",
                &composite_shader,
                &composite_layout,
                ACCUMULATOR_FORMAT,
            ),
            output: fullscreen_pipeline(
                device,
                "output",
                &output_shader,
                &output_layout,
                OUTPUT_FORMAT,
            ),
            composite_layout,
            output_layout,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("layer"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            fill: FillPipeline::new(device),
            image: ImagePipeline::new(device),
            text: TextPipeline::new(device),
            vector: VectorPipeline::new(device),
            filters: FilterPipelines::new(device),
            pool: TexturePool::default(),
            canvas: None,
        }
    }

    /// The output texture of the last rendered frame ([`OUTPUT_FORMAT`]).
    pub fn output(&self) -> Option<&wgpu::Texture> {
        self.canvas.as_ref().map(|c| &c.output)
    }

    /// Records one frame into `encoder`. The caller submits it, then reads
    /// [`Compositor::output`].
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        settings: &FrameSettings,
        items: &mut [FrameItem],
    ) {
        let size = settings.size;
        let canvas_px = size.as_array();
        let unit = size.unit();
        if self.canvas.as_ref().is_none_or(|c| c.size != size) {
            let output = create_texture(device, "output", canvas_px, OUTPUT_FORMAT);
            self.canvas = Some(CanvasTargets {
                size,
                accumulators: [0, 1]
                    .map(|_| texture(device, "accumulator", canvas_px, ACCUMULATOR_FORMAT)),
                output_view: output.create_view(&Default::default()),
                output,
            });
        }
        let Some(canvas) = &self.canvas else {
            return;
        };
        self.pool.begin_frame();
        let ctx = DrawContext {
            device,
            queue,
            linear_blending: settings.linear_blending,
            fill: &self.fill,
            image: &self.image,
            text: &self.text,
            vector: &self.vector,
            filters: &self.filters,
        };

        let mut current = 0;
        clear(encoder, &canvas.accumulators[current]);
        for item in items.iter_mut() {
            let layer = match item {
                FrameItem::Layer(layer) => layer,
                FrameItem::Filter(effect) => {
                    let target = LayerTarget {
                        view: &canvas.accumulators[1 - current],
                        space: LayerSpace::new(canvas_px, true),
                        canvas: canvas_px,
                        unit,
                    };
                    effect.apply(&ctx, encoder, &canvas.accumulators[current], &target);
                    current = 1 - current;
                    continue;
                }
            };
            let c = layer.compositing;
            let alpha = c.opacity * layer.fade;
            let space = LayerSpace::new(canvas_px, c.clip);
            let Some(map) = geometry::texel_from_canvas(&c.transform, &space, canvas_px, unit)
            else {
                continue;
            };
            if alpha <= 0.0 {
                continue;
            }
            let views = self.pool.pair(device, space.size);
            let target = |i: usize| LayerTarget {
                view: &views[i],
                space,
                canvas: canvas_px,
                unit,
            };
            clear(encoder, &views[0]);
            layer.content.draw(&ctx, encoder, &target(0));
            let mut src = 0;
            for effect in layer.effects.iter_mut() {
                clear(encoder, &views[1 - src]);
                effect.apply(&ctx, encoder, &views[src], &target(1 - src));
                src = 1 - src;
            }

            let params = CompositeParams {
                m0: [map.a as f32, map.b as f32, map.tx as f32, 0.0],
                m1: [map.c as f32, map.d as f32, map.ty as f32, 0.0],
                layer_size: space.size.map(|v| v as f32),
                edge_scale: c.transform.scale().map(|s| s.abs() as f32),
                alpha: alpha.min(1.0) as f32,
                mode: blend_index(c.blend),
                _pad: [0; 2],
            };
            let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("composite params"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("composite"),
                layout: &self.composite_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniforms.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&canvas.accumulators[current]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&views[src]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            fullscreen_pass(
                encoder,
                "composite",
                &canvas.accumulators[1 - current],
                &self.composite,
                &bind_group,
            );
            current = 1 - current;
        }

        let params = OutputParams {
            linear_blending: u32::from(settings.linear_blending),
            _pad: [0; 3],
        };
        let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("output params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("output"),
            layout: &self.output_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&canvas.accumulators[current]),
                },
            ],
        });
        fullscreen_pass(
            encoder,
            "output",
            &canvas.output_view,
            &self.output,
            &bind_group,
        );
        self.pool.end_frame();
    }
}
