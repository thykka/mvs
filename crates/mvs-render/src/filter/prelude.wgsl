// The prelude every shader filter gets (`features/filter-layers.md` →
// Filter definitions). The host puts the generated `Params` struct before
// it, the filter's own code after it, and then `fs_main`, which calls
// `filter_pixel(uv)` and mixes its result with the input.
//
// `filter_pixel` returns straight (un-premultiplied) color. Colors are linear
// light with linear blending on, and sRGB-encoded numbers with it off.

struct Frame {
    // The input's size in pixels.
    size: vec2f,
    // The canvas center's position in the input, in pixels.
    center: vec2f,
    // Pixels per unit.
    unit: f32,
    // Project time in seconds, and the tempo, as the script globals.
    time: f32,
    beat: f32,
    bar: f32,
    beat_phase: f32,
    bar_phase: f32,
    frame: u32,
    // The layer's seed (its low 32 bits).
    seed: u32,
    // 1 when linear blending is on.
    linear: u32,
}

// The host's own: the mix of the filtered result with the input.
struct MvsMix {
    // Opacity × fade.
    amount: f32,
    // 0 normal (replace), 1 add, 2 screen, 3 multiply, 4 difference.
    blend: u32,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<uniform> mvs_mix: MvsMix;
@group(0) @binding(3) var mvs_input: texture_2d<f32>;
@group(0) @binding(4) var mvs_sampler: sampler;

const PI: f32 = 3.14159265358979;
const TAU: f32 = 6.28318530717959;

// Straight color from a premultiplied value.
fn unpremultiply(c: vec4f) -> vec4f {
    if c.a <= 0.0 {
        return vec4f(0.0);
    }
    return vec4f(c.rgb / c.a, c.a);
}

// The input at `uv` (texture coordinates, 0…1), as straight color, with
// the edge pixels repeated outside it.
fn sample_input(uv: vec2f) -> vec4f {
    return unpremultiply(textureSampleLevel(mvs_input, mvs_sampler, uv, 0.0));
}

// Edge modes, as `sample_edge`'s `mode`. A filter's `edge` choice param
// lists them in this order: ["transparent", "clamp", "mirror", "repeat"].
const EDGE_TRANSPARENT: u32 = 0u;
const EDGE_CLAMP: u32 = 1u;
const EDGE_MIRROR: u32 = 2u;
const EDGE_REPEAT: u32 = 3u;

// The texture coordinates sampled for `uv` in an edge mode other than
// transparent. The CPU copy is `Edge::map` in `edge.rs`.
fn mvs_edge_coord(uv: vec2f, mode: u32) -> vec2f {
    switch mode {
        case 2u: { return 1.0 - abs(1.0 - (uv - 2.0 * floor(uv * 0.5))); }
        case 3u: { return fract(uv); }
        default: { return clamp(uv, vec2f(0.0), vec2f(1.0)); }
    }
}

// The input at `uv`, as straight color, with `mode` saying what lies
// outside it: transparent, its edge pixels (clamp), its reflection
// (mirror) or itself again (repeat). In shader math, since hardware
// clamp-to-border isn't on every device.
fn sample_edge(uv: vec2f, mode: u32) -> vec4f {
    if mode == EDGE_TRANSPARENT && (any(uv < vec2f(0.0)) || any(uv > vec2f(1.0))) {
        return vec4f(0.0);
    }
    return sample_input(mvs_edge_coord(uv, mode));
}

// A position in the input → units from the canvas center, y down.
fn uv_to_units(uv: vec2f) -> vec2f {
    return (uv * frame.size - frame.center) / frame.unit;
}

// Units from the canvas center → a position in the input.
fn units_to_uv(p: vec2f) -> vec2f {
    return (p * frame.unit + frame.center) / frame.size;
}

fn mvs_decode(c: f32) -> f32 {
    let x = abs(c);
    let v = select(pow((x + 0.055) / 1.055, 2.4), x / 12.92, x <= 0.04045);
    return sign(c) * v;
}

fn mvs_encode(c: f32) -> f32 {
    let x = abs(c);
    let v = select(1.055 * pow(x, 1.0 / 2.4) - 0.055, x * 12.92, x <= 0.0031308);
    return sign(c) * v;
}

// The filter's color values → linear light, whatever the blending setting.
fn to_linear(rgb: vec3f) -> vec3f {
    if frame.linear == 1u {
        return rgb;
    }
    return vec3f(mvs_decode(rgb.r), mvs_decode(rgb.g), mvs_decode(rgb.b));
}

// Linear light → the filter's color values.
fn from_linear(rgb: vec3f) -> vec3f {
    if frame.linear == 1u {
        return rgb;
    }
    return vec3f(mvs_encode(rgb.r), mvs_encode(rgb.g), mvs_encode(rgb.b));
}

// Linear RGB → OKLab (Björn Ottosson's matrices).
fn linear_to_oklab(c: vec3f) -> vec3f {
    let l = 0.4122214708 * c.r + 0.5363325363 * c.g + 0.0514459929 * c.b;
    let m = 0.2119034982 * c.r + 0.6806995451 * c.g + 0.1073969566 * c.b;
    let s = 0.0883024619 * c.r + 0.2817188376 * c.g + 0.6299787005 * c.b;
    let lms = sign(vec3f(l, m, s)) * pow(abs(vec3f(l, m, s)), vec3f(1.0 / 3.0));
    return vec3f(
        0.2104542553 * lms.x + 0.7936177850 * lms.y - 0.0040720468 * lms.z,
        1.9779984951 * lms.x - 2.4285922050 * lms.y + 0.4505937099 * lms.z,
        0.0259040371 * lms.x + 0.7827717662 * lms.y - 0.8086757660 * lms.z,
    );
}

// OKLab → linear RGB, unclamped.
fn oklab_to_linear(lab: vec3f) -> vec3f {
    let l_ = lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z;
    let m_ = lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z;
    let s_ = lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z;
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;
    return vec3f(
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    );
}
