//! Drawing filters: compiling a shader filter's definition into a
//! pipeline, and [`FilterEffect`], the [`Effect`] that runs any filter
//! (shader or native) with its params and mix.
//!
//! A filter's shader is its generated `Params` struct, the prelude
//! (`prelude.wgsl`), the filter's own code and [`MAIN`]. The fragment
//! stage calls `pixel(uv)` once per output pixel and mixes its result with
//! the input pixel, so a filter is one full-target pass.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use mvs_audio::analysis::{RAW_BINS, SPECTRUM_BANDS, WAVEFORM_LEN};
use mvs_audio::data::AudioData;

use mvs_core::project::BlendMode;
use wgpu::util::DeviceExt;

use super::blur::{Blur, BlurPipelines};
use super::edge::Edge;
use super::{AudioUse, FilterDef, Kind, builtins, params_struct, unpack};
use crate::compositor::{
    blend_index, fullscreen_pass, fullscreen_pipeline, texture_entry, uniform_entry,
};
use crate::content::{DrawContext, Effect, LAYER_FORMAT, LayerContent, LayerTarget};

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
    mvs_init();
    let d = textureLoad(mvs_input, vec2i(pos.xy), 0);
    let f = pixel(pos.xy / input.size);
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
    shader_module(def).0
}

/// The whole WGSL module for a shader filter, and the module's line
/// (1-based) that the filter's own code starts on.
pub fn shader_module(def: &FilterDef) -> (String, usize) {
    let head = format!(
        "{}\n{PRELUDE}\n// ---- {} ----\n",
        params_struct(&def.params),
        def.name.replace(['\n', '\r'], " ")
    );
    let line = head.matches('\n').count() + 1;
    let module = format!("{head}{}\n{BLEND}\n{MAIN}", def.shader);
    (module, line)
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GlobalsUniform {
    size: [f32; 2],
    center: [f32; 2],
    canvas: [f32; 2],
    px_per_unit: f32,
    t: f32,
    dt: f32,
    bpm: f32,
    beat: f32,
    bar: f32,
    beat_phase: f32,
    bar_phase: f32,
    rms: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    sample_rate: f32,
    frame: u32,
    fps: u32,
    seed: u32,
    linear: u32,
    _pad: [u32; 1],
}

/// The audio buffer's length: the spectrum, the raw spectrum and the
/// waveform, as the prelude's `mvs_audio`.
pub const AUDIO_LEN: usize = SPECTRUM_BANDS + RAW_BINS + WAVEFORM_LEN;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MixUniform {
    amount: f32,
    blend: u32,
    _pad: [u32; 2],
}

/// Shader filters' pipelines, by their whole WGSL module: the built-ins'
/// compiled when the compositor is made, any other on first use.
pub struct FilterPipelines {
    layout: wgpu::BindGroupLayout,
    pipelines: Mutex<BTreeMap<String, Arc<wgpu::RenderPipeline>>>,
    sampler: wgpu::Sampler,
    /// A transparent 1×1 input, for shader layers.
    empty: wgpu::TextureView,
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
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipelines = builtins()
            .iter()
            .filter(|def| def.kind == Kind::Shader)
            .map(|def| {
                let source = shader_source(def);
                let pipeline = compile(device, &layout, &def.name, &source);
                (source, pipeline)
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
        // wgpu zero-initializes a texture that's never written.
        let empty = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("shader layer input"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: LAYER_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            layout,
            pipelines: Mutex::new(pipelines),
            sampler,
            empty,
            blur: BlurPipelines::new(device),
        }
    }

    /// The pipeline for a shader filter, compiled on first use.
    fn pipeline(&self, device: &wgpu::Device, def: &FilterDef) -> Arc<wgpu::RenderPipeline> {
        let source = shader_source(def);
        let mut pipelines = self.pipelines.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = pipelines.get(&source) {
            return p.clone();
        }
        let pipeline = compile(device, &self.layout, &def.name, &source);
        pipelines.insert(source, pipeline.clone());
        pipeline
    }
}

fn compile(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    label: &str,
    source: &str,
) -> Arc<wgpu::RenderPipeline> {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    Arc::new(fullscreen_pipeline(
        device,
        label,
        &shader,
        layout,
        LAYER_FORMAT,
    ))
}

/// The time and tempo a filter sees at a frame (the prelude's globals), as
/// the script globals: `t` and `frame` count from the layer's in point.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FilterClock {
    pub t: f64,
    pub frame: u64,
    pub fps: u32,
    pub bpm: f64,
    pub beat: f64,
    pub bar: f64,
    pub beat_phase: f64,
    pub bar_phase: f64,
    pub seed: u64,
}

/// The audio a filter sees at a frame: the prelude's `audio` and its
/// buffer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterAudio {
    pub rms: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    /// The raw spectrum's sample rate; `None` without samples.
    pub sample_rate: Option<u32>,
    /// [`AUDIO_LEN`] values, or empty for silence.
    pub data: Vec<f32>,
}

impl FilterAudio {
    /// Project frame `n`'s audio: the stored features, and the raw spectrum
    /// and waveform only when `uses` says the shader reads them.
    pub fn at(audio: &AudioData, n: u64, uses: AudioUse) -> Self {
        let levels = audio.levels(n);
        let mut data = Vec::with_capacity(AUDIO_LEN);
        data.extend_from_slice(&levels.spectrum);
        if uses.raw {
            data.extend(audio.spectrum_raw(&mut None, n));
        } else {
            data.resize(SPECTRUM_BANDS + RAW_BINS, 0.0);
        }
        if uses.waveform {
            data.extend(audio.waveform(n));
        } else {
            data.resize(AUDIO_LEN, 0.0);
        }
        Self {
            rms: levels.rms,
            bass: levels.bass,
            mid: levels.mid,
            treble: levels.treble,
            sample_rate: audio.sample_rate(),
            data,
        }
    }
}

/// One filter at one frame: a filter layer in a chain, or a `"below"`
/// filter on the accumulator.
pub struct FilterEffect {
    pub def: Arc<FilterDef>,
    /// The `Params` uniform ([`super::pack`]).
    pub params: Vec<u8>,
    pub clock: FilterClock,
    pub audio: FilterAudio,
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

/// A shader layer's content: its user shader's effect, run on a
/// transparent input.
pub struct ShaderLayer(pub FilterEffect);

impl LayerContent for ShaderLayer {
    fn draw(
        &mut self,
        ctx: &DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        target: &LayerTarget,
    ) {
        let empty = &ctx.filters.empty;
        self.0.apply(ctx, encoder, empty, target);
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
        let pipeline = filters.pipeline(ctx.device, &self.def);
        let (c, a) = (&self.clock, &self.audio);
        let center = dst.texel_from_units(0.0, 0.0);
        let globals = GlobalsUniform {
            size: dst.space.size.map(|v| v as f32),
            center: center.map(|v| v as f32),
            canvas: dst.canvas.map(|v| v as f32),
            px_per_unit: dst.unit as f32,
            t: c.t as f32,
            dt: 1.0 / c.fps.max(1) as f32,
            bpm: c.bpm as f32,
            beat: c.beat as f32,
            bar: c.bar as f32,
            beat_phase: c.beat_phase as f32,
            bar_phase: c.bar_phase as f32,
            rms: a.rms,
            bass: a.bass,
            mid: a.mid,
            treble: a.treble,
            sample_rate: a.sample_rate.unwrap_or(0) as f32,
            frame: c.frame as u32,
            fps: c.fps,
            seed: c.seed as u32,
            linear: u32::from(ctx.linear_blending),
            _pad: [0; 1],
        };
        let mut audio = a.data.clone();
        audio.resize(AUDIO_LEN, 0.0);
        let mix = MixUniform {
            amount: self.mix.clamp(0.0, 1.0) as f32,
            blend: blend_index(self.blend),
            _pad: [0; 2],
        };
        let buffer = |label: &str, contents: &[u8], usage| {
            ctx.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage,
                })
        };
        let uniform = wgpu::BufferUsages::UNIFORM;
        let globals = buffer("filter globals", bytemuck::bytes_of(&globals), uniform);
        let params = buffer("filter params", &self.params, uniform);
        let mix = buffer("filter mix", bytemuck::bytes_of(&mix), uniform);
        let audio = buffer(
            "filter audio",
            bytemuck::cast_slice(&audio),
            wgpu::BufferUsages::STORAGE,
        );
        let bind_group = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("filter"),
            layout: &filters.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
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
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: audio.as_entire_binding(),
                },
            ],
        });
        fullscreen_pass(encoder, &self.def.name, dst.view, &pipeline, &bind_group);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};
    use wgpu::naga;

    /// `GlobalsUniform` lays out as the prelude's `MvsGlobals`, member by
    /// member, so each value lands in the field of its name.
    #[test]
    fn globals_match_the_prelude() {
        let source = shader_source(&builtins()[0]);
        let module = naga::front::wgsl::parse_str(&source).unwrap();
        let (members, span) = module
            .types
            .iter()
            .find_map(|(_, ty)| match (&ty.name, &ty.inner) {
                (Some(name), naga::TypeInner::Struct { members, span }) if name == "MvsGlobals" => {
                    Some((members.clone(), *span))
                }
                _ => None,
            })
            .expect("MvsGlobals");
        let rust = [
            ("size", offset_of!(GlobalsUniform, size)),
            ("center", offset_of!(GlobalsUniform, center)),
            ("canvas", offset_of!(GlobalsUniform, canvas)),
            ("px_per_unit", offset_of!(GlobalsUniform, px_per_unit)),
            ("t", offset_of!(GlobalsUniform, t)),
            ("dt", offset_of!(GlobalsUniform, dt)),
            ("bpm", offset_of!(GlobalsUniform, bpm)),
            ("beat", offset_of!(GlobalsUniform, beat)),
            ("bar", offset_of!(GlobalsUniform, bar)),
            ("beat_phase", offset_of!(GlobalsUniform, beat_phase)),
            ("bar_phase", offset_of!(GlobalsUniform, bar_phase)),
            ("rms", offset_of!(GlobalsUniform, rms)),
            ("bass", offset_of!(GlobalsUniform, bass)),
            ("mid", offset_of!(GlobalsUniform, mid)),
            ("treble", offset_of!(GlobalsUniform, treble)),
            ("sample_rate", offset_of!(GlobalsUniform, sample_rate)),
            ("frame", offset_of!(GlobalsUniform, frame)),
            ("fps", offset_of!(GlobalsUniform, fps)),
            ("seed", offset_of!(GlobalsUniform, seed)),
            ("linear", offset_of!(GlobalsUniform, linear)),
        ];
        let wgsl: Vec<_> = members
            .iter()
            .map(|m| (m.name.as_deref().unwrap_or(""), m.offset as usize))
            .collect();
        assert_eq!(wgsl, rust);
        assert!(size_of::<GlobalsUniform>() >= span as usize);
        assert_eq!(size_of::<GlobalsUniform>() % 16, 0);
    }

    #[test]
    fn silence_fills_the_audio_buffer() {
        let audio = FilterAudio::at(
            &AudioData::silent(),
            3,
            AudioUse {
                raw: true,
                waveform: true,
            },
        );
        assert_eq!(audio.data, vec![0.0; AUDIO_LEN]);
        assert_eq!(audio.sample_rate, None);
        let audio = FilterAudio::at(&AudioData::silent(), 3, AudioUse::default());
        assert_eq!(audio.data.len(), AUDIO_LEN);
    }
}
