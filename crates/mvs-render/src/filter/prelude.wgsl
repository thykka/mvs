// The prelude every shader gets: format v1 (`features/filter-layers.md` →
// The prelude). The host puts the generated `Params` struct before it, the
// shader's own code after it, and then `fs_main`, which calls `mvs_init()`
// and `pixel(uv)` and mixes its result with the input.
//
// Its names match the Lua API (`docs/scripting/API.md`). They and every
// `mvs_` name are reserved. `pixel` returns straight (un-premultiplied)
// color. Colors are linear light with linear blending on, and sRGB-encoded
// numbers with it off.

// What the host uploads each frame. Read through the globals below.
struct MvsGlobals {
    size: vec2f,
    center: vec2f,
    canvas: vec2f,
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
    // The raw spectrum's sample rate; 0 without audio.
    sample_rate: f32,
    frame: u32,
    fps: u32,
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

@group(0) @binding(0) var<uniform> mvs_globals: MvsGlobals;
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<uniform> mvs_mix: MvsMix;
@group(0) @binding(3) var mvs_input: texture_2d<f32>;
@group(0) @binding(4) var mvs_sampler: sampler;
// The spectrum (128), the raw spectrum (1024) and the waveform (1024), in
// that order. The raw spectrum and the waveform read 0 unless the shader's
// code names them (or `band`).
@group(0) @binding(5) var<storage, read> mvs_audio: array<f32>;

struct MvsInput {
    // The input's size in pixels.
    size: vec2f,
    // The canvas center's position in the input, in pixels.
    center: vec2f,
    px_per_unit: f32,
    // The canvas's size in the input's pixels: the same as `size`, except
    // for a `"layer"` input or a shader layer with clip off, whose margin
    // makes `size` larger.
    canvas: vec2f,
}

struct MvsTempo {
    bpm: f32,
    beat: f32,
    bar: f32,
    beat_phase: f32,
    bar_phase: f32,
}

struct MvsAudio {
    rms: f32,
    bass: f32,
    mid: f32,
    treble: f32,
}

// Layer time in seconds, and the frame counted from the layer's first.
var<private> t: f32;
var<private> frame: u32;
var<private> fps: u32;
var<private> dt: f32;
// The layer's seed (its low 32 bits).
var<private> seed: u32;
var<private> tempo: MvsTempo;
var<private> audio: MvsAudio;
var<private> input: MvsInput;
// Whether linear blending is on: colors are linear light when true, and
// sRGB-encoded numbers when false.
var<private> linear_blending: bool;

// Fills the globals; `fs_main` calls it before `pixel`.
fn mvs_init() {
    let g = mvs_globals;
    t = g.t;
    frame = g.frame;
    fps = g.fps;
    dt = g.dt;
    seed = g.seed;
    tempo = MvsTempo(g.bpm, g.beat, g.bar, g.beat_phase, g.bar_phase);
    audio = MvsAudio(g.rms, g.bass, g.mid, g.treble);
    input = MvsInput(g.size, g.center, g.px_per_unit, g.canvas);
    linear_blending = g.linear == 1u;
}

// `len` entries of `mvs_audio` from `start`, at `x` from 0 (the first) to 1
// (the last), interpolated linearly.
fn mvs_audio_at(start: u32, len: u32, x: f32) -> f32 {
    let p = clamp(x, 0.0, 1.0) * f32(len - 1u);
    let i = min(u32(p), len - 2u);
    return mix(mvs_audio[start + i], mvs_audio[start + i + 1u], p - f32(i));
}

const MVS_SPECTRUM_BANDS: u32 = 128u;
const MVS_RAW_BINS: u32 = 1024u;
const MVS_WAVEFORM_LEN: u32 = 1024u;

// Lua's `audio.spectrum`: 128 log-spaced bands, 0…1.
fn spectrum(x: f32) -> f32 {
    return mvs_audio_at(0u, MVS_SPECTRUM_BANDS, x);
}

// Lua's `audio.spectrum_raw`: 1024 linear FFT magnitudes.
fn spectrum_raw(x: f32) -> f32 {
    return mvs_audio_at(MVS_SPECTRUM_BANDS, MVS_RAW_BINS, x);
}

// Lua's `audio.waveform`: mono samples centered on the frame.
fn waveform(x: f32) -> f32 {
    return mvs_audio_at(MVS_SPECTRUM_BANDS + MVS_RAW_BINS, MVS_WAVEFORM_LEN, x);
}

// Lua's `audio.band`: the level between two frequencies, 0…1. The CPU
// version is `mvs_audio::analysis::band`; keep them in step.
fn band(lo_hz: f32, hi_hz: f32) -> f32 {
    let rate = mvs_globals.sample_rate;
    if rate <= 0.0 || !(lo_hz < hi_hz) {
        return 0.0;
    }
    let bin_hz = rate / 2048.0;
    let lo = max(lo_hz, 0.0);
    let hi = max(hi_hz, lo);
    let bins = f32(MVS_RAW_BINS);
    // Bin k is in the band when lo <= k * bin_hz < hi.
    let start = u32(min(ceil(lo / bin_hz), bins));
    let end = u32(min(ceil(hi / bin_hz), bins));
    var level = 0.0;
    if start < end {
        var power = 0.0;
        for (var k = start; k < end; k++) {
            let m = mvs_audio[MVS_SPECTRUM_BANDS + k];
            power += m * m;
        }
        // The Hann window's equivalent noise bandwidth.
        level = sqrt(power / 1.5);
    } else {
        // No bin center in the band: between the two nearest bins.
        let x = sqrt(lo * hi) / bin_hz;
        if x + 1.0 < bins {
            let i = u32(x);
            let a = mvs_audio[MVS_SPECTRUM_BANDS + i];
            let b = mvs_audio[MVS_SPECTRUM_BANDS + i + 1u];
            level = mix(a, b, x - f32(i));
        }
    }
    if level <= 0.0 {
        return 0.0;
    }
    // -80…0 dB → 0…1, as the spectrum.
    let db = 20.0 * log2(level) / log2(10.0);
    return clamp((db + 80.0) / 80.0, 0.0, 1.0);
}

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
    return (uv * input.size - input.center) / input.px_per_unit;
}

// Units from the canvas center → a position in the input.
fn units_to_uv(p: vec2f) -> vec2f {
    return (p * input.px_per_unit + input.center) / input.size;
}

// A position in the input → a point from the canvas center, y down, where
// the canvas is 1 wide: x runs from -0.5 to 0.5 across it, and y by the
// same scale (-0.28…0.28 on a 16:9 canvas), so shapes keep their aspect
// ratio at every output size and preview scale.
fn uv_to_canvas(uv: vec2f) -> vec2f {
    return (uv * input.size - input.center) / input.canvas.x;
}

// A point from the canvas center, the canvas 1 wide → a position in the
// input.
fn canvas_to_uv(p: vec2f) -> vec2f {
    return (p * input.canvas.x + input.center) / input.size;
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
    if linear_blending {
        return rgb;
    }
    return vec3f(mvs_decode(rgb.r), mvs_decode(rgb.g), mvs_decode(rgb.b));
}

// Linear light → the filter's color values.
fn from_linear(rgb: vec3f) -> vec3f {
    if linear_blending {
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
