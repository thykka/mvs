// A textured quad drawn into a layer texture (`image_layer::ImagePipeline`).
// The source is an image (straight alpha) or a work texture (premultiplied);
// the result is premultiplied, scaled by `tint`.

struct Params {
    tint: vec4<f32>,
    // 1 if the source holds straight alpha.
    straight: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var src_sampler: sampler;

struct VertexIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
}

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.pos = vec4<f32>(v.pos, 0.0, 1.0);
    out.uv = v.uv;
    return out;
}

@fragment
fn fs_main(v: VertexOut) -> @location(0) vec4<f32> {
    var c = textureSample(src_tex, src_sampler, v.uv);
    if params.straight != 0u {
        c = vec4<f32>(c.rgb * c.a, c.a);
    }
    return c * params.tint;
}
