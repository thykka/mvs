//! Drawing filters: compiling a shader filter's definition into a
//! pipeline, and [`FilterEffect`], the [`Effect`] that runs any filter
//! (shader or native) with its params and mix.
//!
//! A filter's shader is its generated `Params` struct, the prelude
//! (`prelude.wgsl`), the filter's own code and [`MAIN`]. The fragment
//! stage calls `filter_pixel(uv)` once per output pixel and mixes its result with
//! the input pixel, so a filter is one full-target pass.

use std::collections::BTreeMap;

use mvs_core::project::BlendMode;
use wgpu::util::DeviceExt;

use super::blur::{Blur, BlurPipelines};
use super::edge::Edge;
use super::{FilterDef, Kind, builtins, params_struct, unpack};
use crate::compositor::{
    blend_index, fullscreen_pass, fullscreen_pipeline, texture_entry, uniform_entry,
};
use crate::content::{DrawContext, Effect, LAYER_FORMAT, LayerTarget};

const PRELUDE: &str = include_str!("prelude.wgsl");

/// The vertex stage, the mix and the fragment entry point, after the
/// filter's code.
const MAIN: &str = r#"
@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let d = textureLoad(mvs_input, vec2i(pos.xy), 0);
    let f = filter_pixel(pos.xy / frame.size);
    let s = vec4f(f.rgb * f.a, f.a);
    return mix(d, mvs_blend(s, d, mvs_mix.blend), mvs_mix.amount);
}
"#;

/// How every filter mixes its result `s` with its input `d`, both
/// premultiplied: the compositor's blend formulas, except that normal
/// replaces the input.
pub(crate) const BLEND: &str = r#"
fn mvs_blend(s: vec4f, d: vec4f, mode: u32) -> vec4f {
    let a = s.a + d.a * (1.0 - s.a);
    switch mode {
        case 1u: { return vec4f(s.rgb + d.rgb, a); }
        case 2u: { return vec4f(s.rgb + d.rgb - s.rgb * d.rgb, a); }
        case 3u: { return vec4f(s.rgb * d.rgb + s.rgb * (1.0 - d.a) + d.rgb * (1.0 - s.a), a); }
        case 4u: { return vec4f(s.rgb + d.rgb - 2.0 * min(s.rgb * d.a, d.rgb * s.a), a); }
        default: { return s; }
    }
}
"#;

/// The whole WGSL module for a shader filter.
pub fn shader_source(def: &FilterDef) -> String {
    format!(
        "{}\n{PRELUDE}\n// ---- {} ----\n{}\n{BLEND}\n{MAIN}",
        params_struct(&def.params),
        def.id,
        def.shader
    )
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FrameUniform {
    size: [f32; 2],
    center: [f32; 2],
    unit: f32,
    time: f32,
    beat: f32,
    bar: f32,
    beat_phase: f32,
    bar_phase: f32,
    frame: u32,
    seed: u32,
    linear: u32,
    _pad: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MixUniform {
    amount: f32,
    blend: u32,
    _pad: [u32; 2],
}

/// Every built-in filter's pipelines, compiled when the compositor is made.
pub struct FilterPipelines {
    layout: wgpu::BindGroupLayout,
    /// Shader filters', by id.
    pipelines: BTreeMap<String, wgpu::RenderPipeline>,
    sampler: wgpu::Sampler,
    pub(crate) blur: BlurPipelines,
}

impl FilterPipelines {
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("filter"),
            entries: &[
                uniform_entry(0),
                uniform_entry(1),
                uniform_entry(2),
                texture_entry(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipelines = builtins()
            .iter()
            .filter(|def| def.kind == Kind::Shader)
            .map(|def| {
                let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(&def.id),
                    source: wgpu::ShaderSource::Wgsl(shader_source(def).into()),
                });
                let pipeline = fullscreen_pipeline(device, &def.id, &shader, &layout, LAYER_FORMAT);
                (def.id.clone(), pipeline)
            })
            .collect();
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("filter input"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            layout,
            pipelines,
            sampler,
            blur: BlurPipelines::new(device),
        }
    }
}

/// The time and tempo a filter sees at a frame (the prelude's `Frame`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FilterClock {
    pub time: f64,
    pub beat: f64,
    pub bar: f64,
    pub beat_phase: f64,
    pub bar_phase: f64,
    pub frame: u64,
    pub seed: u64,
}

/// One filter at one frame: a filter layer in a chain, or a `"below"`
/// filter on the accumulator.
pub struct FilterEffect {
    pub def: &'static FilterDef,
    /// The `Params` uniform ([`super::pack`]).
    pub params: Vec<u8>,
    pub clock: FilterClock,
    /// The filter layer's opacity × fade.
    pub mix: f64,
    pub blend: BlendMode,
}

impl Effect for FilterEffect {
    fn apply(
        &mut self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        dst: &LayerTarget,
    ) {
        match self.def.kind {
            Kind::Shader => self.shader(ctx, encoder, src, dst),
            Kind::Native => self.native(ctx, encoder, src, dst),
        }
    }
}

impl FilterEffect {
    fn native(
        &self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        dst: &LayerTarget,
    ) {
        let number = |name| unpack(&self.def.params, &self.params, name);
        match self.def.id.as_str() {
            "blur" => Blur {
                radius: number("radius").unwrap_or(0.0),
                edge: number("edge")
                    .and_then(Edge::from_index)
                    .unwrap_or(Edge::Clamp),
            }
            .apply(ctx, encoder, src, dst, self.mix, self.blend),
            // Every native built-in has a branch (the unit test
            // `native_builtins_are_drawn` keeps the list in step).
            other => unreachable!("no native filter {other}"),
        }
    }

    fn shader(
        &self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        dst: &LayerTarget,
    ) {
        let filters = ctx.filters;
        let Some(pipeline) = filters.pipelines.get(&self.def.id) else {
            return;
        };
        let c = &self.clock;
        let center = dst.texel_from_units(0.0, 0.0);
        let frame = FrameUniform {
            size: dst.space.size.map(|v| v as f32),
            center: center.map(|v| v as f32),
            unit: dst.unit as f32,
            time: c.time as f32,
            beat: c.beat as f32,
            bar: c.bar as f32,
            beat_phase: c.beat_phase as f32,
            bar_phase: c.bar_phase as f32,
            frame: c.frame as u32,
            seed: c.seed as u32,
            linear: u32::from(ctx.linear_blending),
            _pad: [0; 3],
        };
        let mix = MixUniform {
            amount: self.mix.clamp(0.0, 1.0) as f32,
            blend: blend_index(self.blend),
            _pad: [0; 2],
        };
        let buffer = |label: &str, contents: &[u8]| {
            ctx.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage: wgpu::BufferUsages::UNIFORM,
                })
        };
        let frame = buffer("filter frame", bytemuck::bytes_of(&frame));
        let params = buffer("filter params", &self.params);
        let mix = buffer("filter mix", bytemuck::bytes_of(&mix));
        let bind_group = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("filter"),
            layout: &filters.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frame.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: mix.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(src),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&filters.sampler),
                },
            ],
        });
        fullscreen_pass(encoder, &self.def.id, dst.view, pipeline, &bind_group);
    }
}
