// A text mask colored and drawn into a layer texture (`text_layer`). The mask
// is placed on whole texels and read 1:1: red is glyph coverage, green the
// glyphs plus outline, blue the shadow. Colors are premultiplied, prepared for
// the layer texture; the shadow goes under the outline, the outline under the
// glyphs.

struct Params {
    fill: vec4<f32>,
    outline: vec4<f32>,
    shadow: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var mask: texture_2d<f32>;

struct VertexIn {
    @location(0) pos: vec2<f32>,
    // Mask texel coordinates.
    @location(1) texel: vec2<f32>,
}

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) texel: vec2<f32>,
}

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.pos = vec4<f32>(v.pos, 0.0, 1.0);
    out.texel = v.texel;
    return out;
}

@fragment
fn fs_main(v: VertexOut) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(mask));
    let p = clamp(vec2<i32>(floor(v.texel)), vec2<i32>(0), size - 1);
    let m = textureLoad(mask, p, 0);
    var c = params.shadow * m.b;
    let o = params.outline * m.g;
    c = o + c * (1.0 - o.a);
    let f = params.fill * m.r;
    return f + c * (1.0 - f.a);
}
