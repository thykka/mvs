//! Filter layers through the frame pipeline (`features/filter-layers.md`):
//! chains, `"below"` scope, pass-through, the mix, keyed params, unknown
//! filters, the color adjust shader against its CPU reference, the
//! kaleidoscope and its edge modes, blur, and render determinism (#5). Pixel checks, not reference images (guardrail #10).

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::{gpu, pixel};
use mvs_audio::data::AudioData;
use mvs_core::color::{linear_to_srgb, srgb_to_linear};
use mvs_core::determinism::hash_bytes;
use mvs_core::modulation::{Ease, Key, KeyValue};
use mvs_core::project::{
    BlendMode, Content, FilterContent, FilterScope, Fit, ImageContent, Layer, Project,
};
use mvs_core::time::Timing;
use mvs_render::filter::color_adjust::ColorAdjust;
use mvs_render::gpu::Gpu;
use mvs_render::image::ImageData;
use mvs_render::image_layer::ImageTexture;
use mvs_render::readback::{self, Frame};
use mvs_render::{FramePipeline, MediaSource, PreviewScale, Scene};
use serde_json::{Value, json};

static SILENT: AudioData = AudioData {
    track: None,
    decoded: None,
};

const W: u32 = 64;
const H: u32 = 36;

/// Images named by their color: `"#rrggbb"` is a solid 4×4 image of it.
struct Solids {
    textures: BTreeMap<String, Arc<ImageTexture>>,
    /// User shader files' text, by stored path.
    shaders: BTreeMap<String, Arc<str>>,
}

impl Solids {
    fn new(gpu: &Gpu, colors: &[[u8; 3]]) -> Self {
        let textures = colors
            .iter()
            .map(|&[r, g, b]| {
                let px = [r, g, b, 255].repeat(16);
                let data = ImageData::new([4, 4], px).unwrap();
                let texture = ImageTexture::new(&gpu.device, &gpu.queue, &data);
                (hex([r, g, b]), Arc::new(texture))
            })
            .collect();
        Self {
            textures,
            shaders: BTreeMap::new(),
        }
    }

    /// Adds a user shader file.
    fn with_shader(mut self, path: &str, text: &str) -> Self {
        self.shaders.insert(path.into(), Arc::from(text));
        self
    }

    /// Adds [`SPLIT`]: an image red on its left half, blue on its right.
    fn with_split(mut self, gpu: &Gpu) -> Self {
        let px = [
            [255, 0, 0, 255],
            [255, 0, 0, 255],
            [0, 0, 255, 255],
            [0, 0, 255, 255],
        ]
        .concat()
        .repeat(4);
        let data = ImageData::new([4, 4], px).unwrap();
        let texture = ImageTexture::new(&gpu.device, &gpu.queue, &data);
        self.textures.insert(SPLIT.into(), Arc::new(texture));
        self
    }
}

const SPLIT: &str = "split";
const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];

impl MediaSource for Solids {
    fn image(&self, path: &str) -> Option<Arc<ImageTexture>> {
        self.textures.get(path).cloned()
    }
    fn font(&self, _: &str) -> Option<Arc<Vec<u8>>> {
        None
    }
    fn shader(&self, path: &str) -> Option<Arc<str>> {
        self.shaders.get(path).cloned()
    }
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// A project of `layers`, with linear blending off unless `linear`, so
/// output bytes are the layer values × 255.
fn project(linear: bool, layers: Vec<Content>) -> Project {
    let mut p = Project::default();
    p.output.width = W;
    p.output.height = H;
    p.output.linear_blending = linear;
    for content in layers {
        let id = p.alloc_layer_id();
        p.layers.push(Layer::new(id, "l", 7, content));
    }
    p
}

fn image(rgb: [u8; 3]) -> Content {
    image_at(&hex(rgb))
}

fn image_at(path: &str) -> Content {
    Content::Image(ImageContent {
        path: path.into(),
        fit: Fit::Stretch,
        ..ImageContent::default()
    })
}

/// A color adjust filter.
fn filter(scope: FilterScope, params: Value) -> Content {
    filter_of("color_adjust", scope, params)
}

fn filter_of(id: &str, scope: FilterScope, params: Value) -> Content {
    let Value::Object(params) = params else {
        panic!("params are an object");
    };
    Content::Filter(FilterContent {
        filter: id.into(),
        scope,
        params: params.into_iter().collect(),
        ..FilterContent::default()
    })
}

fn draw(gpu: &Gpu, p: &Project, media: &Solids) -> Frame {
    let scene = Scene {
        project: p,
        end: 10.0,
        media,
        audio: &SILENT,
    };
    let mut pipeline = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let output = pipeline.draw(&mut encoder, &scene, 0, PreviewScale::Full);
    gpu.queue.submit([encoder.finish()]);
    readback::read_texture(&gpu.device, &gpu.queue, output).expect("readback")
}

fn rgb(f: &Frame, x: u32, y: u32) -> [u8; 3] {
    let [r, g, b, _] = pixel(f, x, y);
    [r, g, b]
}

/// The center pixel's red, green and blue.
fn center(f: &Frame) -> [u8; 3] {
    let [r, g, b, _] = pixel(f, W / 2, H / 2);
    [r, g, b]
}

fn near(got: [u8; 3], want: [u8; 3], tolerance: u8) -> bool {
    got.iter()
        .zip(want)
        .all(|(g, w)| g.abs_diff(w) <= tolerance)
}

const GREY: [u8; 3] = [128, 128, 128];

#[test]
fn layer_filters_chain_in_order_and_take_the_layers_transform() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[GREY]);
    let mut p = project(
        false,
        vec![
            image(GREY),
            filter(FilterScope::Layer, json!({ "exposure": 1.0 })),
            filter(FilterScope::Layer, json!({ "contrast": 0.5 })),
        ],
    );
    p.layers[0].compositing.transform.set_scale(0.5);
    let f = draw(&gpu, &p, &media);
    // Exposure first (0.502 → 1.004), then contrast around 0.5: 0.752.
    // The other order would give 1.0.
    assert!(near(center(&f), [192; 3], 1), "{:?}", center(&f));
    // The chain is composited once, with the image's scale: the corner
    // stays black, so neither the image nor a filter covers the canvas.
    assert_eq!(pixel(&f, 2, 2), [0, 0, 0, 255]);
}

#[test]
fn below_filters_leave_layers_above_them_alone() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[GREY]);
    let mut p = project(
        false,
        vec![
            image(GREY),
            filter(FilterScope::Below, json!({ "exposure": 1.0 })),
            image(GREY),
        ],
    );
    p.layers[2].compositing.transform.set_scale(0.5);
    let f = draw(&gpu, &p, &media);
    assert!(near(center(&f), GREY, 1), "{:?}", center(&f));
    let [r, g, b, _] = pixel(&f, 2, 2);
    assert_eq!([r, g, b], [255; 3]);
}

#[test]
fn filters_outside_their_time_pass_through() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[GREY]);
    let mut p = project(
        false,
        vec![
            image(GREY),
            filter(FilterScope::Layer, json!({ "exposure": 1.0 })),
        ],
    );
    p.layers[1].timing = Timing {
        in_: 5.0,
        ..Timing::default()
    };
    assert!(near(center(&draw(&gpu, &p, &media)), GREY, 1));
    p.layers[1].timing = Timing::default();
    p.layers[1].enabled = false;
    assert!(near(center(&draw(&gpu, &p, &media)), GREY, 1));
}

#[test]
fn opacity_mixes_filtered_and_unfiltered() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[GREY]);
    let mut p = project(
        false,
        vec![
            image(GREY),
            filter(FilterScope::Below, json!({ "exposure": 1.0 })),
        ],
    );
    p.layers[1].compositing.opacity = 0.5;
    // Halfway from 0.502 to 1.004.
    assert!(near(center(&draw(&gpu, &p, &media)), [192; 3], 1));
}

#[test]
fn blend_combines_the_result_with_the_input() {
    let gpu = gpu();
    let dark = [64, 64, 64];
    let media = Solids::new(&gpu, &[dark]);
    let mut p = project(
        false,
        vec![image(dark), filter(FilterScope::Layer, json!({}))],
    );
    p.layers[1].compositing.blend = BlendMode::Add;
    // An unchanged copy added to the input doubles it.
    assert!(near(center(&draw(&gpu, &p, &media)), [128; 3], 1));
}

#[test]
fn keyed_params_animate() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[GREY]);
    let mut p = project(
        false,
        vec![image(GREY), filter(FilterScope::Below, json!({}))],
    );
    p.layers[1].keyframes.insert(
        "content.params.exposure".into(),
        vec![Key {
            beat: 0.0,
            value: KeyValue::Number(1.0),
            ease: Ease::Hold,
        }],
    );
    p.validate().unwrap();
    assert!(near(center(&draw(&gpu, &p, &media)), [255; 3], 1));
}

#[test]
fn unknown_filters_change_nothing() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[GREY]);
    let plain = project(false, vec![image(GREY)]);
    let mut p = project(
        false,
        vec![
            image(GREY),
            filter(FilterScope::Layer, json!({ "exposure": 1.0 })),
            filter(FilterScope::Below, json!({ "exposure": 1.0 })),
        ],
    );
    for l in &mut p.layers[1..] {
        if let Content::Filter(f) = &mut l.content {
            f.filter = "from_the_future".into();
        }
    }
    let hash = |p: &Project| hash_bytes(&draw(&gpu, p, &media).pixels);
    assert_eq!(hash(&p), hash(&plain));
}

#[test]
fn color_adjust_matches_its_cpu_reference() {
    let gpu = gpu();
    let color = [200, 100, 50];
    let media = Solids::new(&gpu, &[color]);
    let tint = [0xff, 0xe0, 0xc0];
    let p = project(
        true,
        vec![
            image(color),
            filter(
                FilterScope::Below,
                json!({
                    "exposure": 0.3, "contrast": 1.2, "saturation": 0.6, "hue": 30.0,
                    "gamma": 1.1, "tint": hex(tint), "tint_amount": 0.3,
                }),
            ),
        ],
    );
    let lin = |c: u8| f64::from(srgb_to_linear(f32::from(c) / 255.0));
    let reference = ColorAdjust {
        exposure: 0.3,
        contrast: 1.2,
        saturation: 0.6,
        hue: 30.0,
        gamma: 1.1,
        tint: tint.map(lin),
        tint_amount: 0.3,
    };
    let want = reference
        .apply(color.map(lin), true)
        .map(|v| (linear_to_srgb(v as f32).clamp(0.0, 1.0) * 255.0).round() as u8);
    let got = center(&draw(&gpu, &p, &media));
    assert!(near(got, want, 2), "got {got:?}, want {want:?}");
}

#[test]
fn kaleidoscope_mirrors_the_frame_below() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[]).with_split(&gpu);
    let mut p = project(
        false,
        vec![
            image_at(SPLIT),
            filter_of("kaleidoscope", FilterScope::Below, json!({ "segments": 1 })),
        ],
    );
    let f = draw(&gpu, &p, &media);
    // One segment mirrors the right half onto the left.
    assert_eq!(rgb(&f, W / 4, H / 2), BLUE);
    assert_eq!(rgb(&f, W * 3 / 4, H / 2), BLUE);
    // Half a turn samples the left half instead.
    p.layers[1].content = filter_of(
        "kaleidoscope",
        FilterScope::Below,
        json!({ "segments": 1, "angle": 180.0 }),
    );
    let f = draw(&gpu, &p, &media);
    assert_eq!(rgb(&f, W / 4, H / 2), RED);
    assert_eq!(rgb(&f, W * 3 / 4, H / 2), RED);
}

#[test]
fn kaleidoscope_edge_modes() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[]).with_split(&gpu);
    // At zoom 0.1 the corner pixel (2, 2) samples 10× as far from the
    // center, mirrored to the right: x at u ≈ 5.11, far outside the input.
    // Mirror folds that to 0.89 and repeat wraps it to 0.11.
    let corner = |edge: &str| {
        let p = project(
            false,
            vec![
                image_at(SPLIT),
                filter_of(
                    "kaleidoscope",
                    FilterScope::Below,
                    json!({ "segments": 1, "zoom": 0.1, "edge": edge }),
                ),
            ],
        );
        rgb(&draw(&gpu, &p, &media), 2, 2)
    };
    assert_eq!(corner("transparent"), [0, 0, 0]);
    assert_eq!(corner("clamp"), BLUE);
    assert_eq!(corner("mirror"), BLUE);
    assert_eq!(corner("repeat"), RED);
}

const WHITE: [u8; 3] = [255, 255, 255];

/// A white image at a quarter of the canvas (16×9 pixels, centered), with
/// a `"layer"` blur of `radius` units. The blur works in the image's own
/// space, before its scale, where the image fills the canvas: clipping is
/// off, so it's surrounded by a transparent margin to blur into. A radius
/// is therefore a quarter as wide on screen.
fn blurred_square(radius: f64) -> Project {
    let mut p = project(
        false,
        vec![
            image(WHITE),
            filter_of("blur", FilterScope::Layer, json!({ "radius": radius })),
        ],
    );
    p.layers[0].compositing.transform.set_scale(0.25);
    p.layers[0].compositing.clip = false;
    p
}

#[test]
fn blur_spreads_a_layer_in_its_own_space() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[WHITE]);
    // 600 units is 20 pixels at 36 pixels high, 5 on screen.
    let f = draw(&gpu, &blurred_square(600.0), &media);
    let [r, ..] = rgb(&f, W / 2, H / 2);
    assert!((100..250).contains(&r), "the center dims: {r}");
    let [r, ..] = rgb(&f, W / 2 + 11, H / 2);
    assert!(r > 20, "light spreads 3 pixels past the edge: {r}");
    assert_eq!(rgb(&f, 2, 2), [0, 0, 0]);
    // Without the blur, the square's edge is sharp.
    let f = draw(&gpu, &blurred_square(0.0), &media);
    assert_eq!(rgb(&f, W / 2, H / 2), WHITE);
    assert_eq!(rgb(&f, W / 2 + 11, H / 2), [0, 0, 0]);
}

#[test]
fn blur_with_blend_add_glows() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[WHITE]);
    let mut p = blurred_square(600.0);
    p.layers[1].compositing.blend = BlendMode::Add;
    let f = draw(&gpu, &p, &media);
    assert_eq!(rgb(&f, W / 2, H / 2), WHITE, "the square stays whole");
    let [r, ..] = rgb(&f, W / 2 + 11, H / 2);
    assert!(r > 20, "with a glow around it: {r}");
}

/// A blur in units looks the same at any size, through the downscaled
/// path too (sigmas of 5 and 40 pixels in the layer here, twice that at
/// twice the size).
#[test]
fn blur_is_the_same_at_every_size() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[WHITE]);
    for radius in [150.0, 1200.0] {
        let small = draw(&gpu, &blurred_square(radius), &media);
        let mut p = blurred_square(radius);
        p.output.width = W * 2;
        p.output.height = H * 2;
        let large = draw(&gpu, &p, &media);
        for (x, y) in [(W / 2, H / 2), (W / 2 + 9, H / 2), (W / 2 + 4, H / 2 + 6)] {
            // Sample the large frame at the same place: the corner shared
            // by its four pixels there, averaged.
            let mut sum = 0u32;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                sum += u32::from(rgb(&large, 2 * x + dx, 2 * y + dy)[0]);
            }
            let big = (sum / 4) as u8;
            // The small frame's pixel center is that corner.
            let small = rgb(&small, x, y)[0];
            assert!(
                small.abs_diff(big) <= 3,
                "radius {radius} at ({x}, {y}): {small} vs {big}"
            );
        }
    }
}

#[test]
fn blur_edge_modes() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[]).with_split(&gpu);
    // A wide blur of the whole frame: 6 pixels. At the left edge, red is
    // all there is, unless the edge mode brings in something else.
    let left = |edge: &str| {
        let p = project(
            false,
            vec![
                image_at(SPLIT),
                filter_of(
                    "blur",
                    FilterScope::Below,
                    json!({ "radius": 180.0, "edge": edge }),
                ),
            ],
        );
        rgb(&draw(&gpu, &p, &media), 0, H / 2)
    };
    let [r, _, b] = left("clamp");
    assert!(r > 250 && b < 5, "clamp: {r} {b}");
    let [r, _, b] = left("mirror");
    assert!(r > 250 && b < 5, "mirror: {r} {b}");
    let [r, _, b] = left("transparent");
    assert!(
        (80..200).contains(&r) && b < 5,
        "transparent fades: {r} {b}"
    );
    let [r, _, b] = left("repeat");
    assert!(
        b > 40 && r > 40,
        "repeat brings in the right edge's blue: {r} {b}"
    );
}

/// #5 at render level: a scene with filters of both scopes renders the
/// same twice.
#[test]
fn filtered_frames_are_deterministic() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[GREY, [200, 100, 50]]);
    let mut p = project(
        true,
        vec![
            image(GREY),
            image([200, 100, 50]),
            filter(
                FilterScope::Layer,
                json!({ "hue": 90.0, "saturation": 1.5 }),
            ),
            filter(FilterScope::Below, json!({ "contrast": 1.4, "gamma": 0.8 })),
            filter_of(
                "kaleidoscope",
                FilterScope::Below,
                json!({ "segments": 5, "angle": 12.5, "center_x": 30.0, "zoom": 1.3 }),
            ),
            filter_of("blur", FilterScope::Below, json!({ "radius": 200.0 })),
        ],
    );
    p.layers[1].compositing.transform.set_scale(0.6);
    p.layers[1].compositing.transform.rotation = 20.0;
    let hash = || hash_bytes(&draw(&gpu, &p, &media).pixels);
    assert_eq!(hash(), hash());
}

/// A 1 kHz sine at half scale, analyzed as a project of `p`'s fps.
fn sine_audio(p: &Project) -> AudioData {
    use mvs_audio::DecodedAudio;
    use mvs_audio::analysis::{AnalysisParams, AnalysisTrack};
    use std::sync::atomic::{AtomicBool, AtomicU64};
    let rate = 48_000;
    let samples: Vec<f32> = (0..rate)
        .map(|i| {
            0.5 * (std::f64::consts::TAU * 1000.0 * f64::from(i) / f64::from(rate)).sin() as f32
        })
        .collect();
    let decoded = DecodedAudio::new(rate, samples.clone(), samples);
    let params = AnalysisParams::for_project(p, decoded.duration());
    let track = AnalysisTrack::compute(
        &decoded,
        &params,
        1,
        &AtomicBool::new(false),
        &AtomicU64::new(0),
    )
    .expect("analysis");
    AudioData {
        track: Some(Arc::new(track)),
        decoded: Some(Arc::new(decoded)),
    }
}

/// The prelude's globals and audio reach a user shader with the values the
/// host computed (`filter-layers.md` → The prelude): each quarter of the
/// frame shows a few of them as colors.
#[test]
fn the_prelude_sees_the_frame_and_the_audio() {
    use mvs_render::filter::gpu::{FilterAudio, FilterClock, FilterEffect};
    use mvs_render::{Compositor, FrameItem, FrameSettings, RenderSize};
    let def = mvs_render::filter::parse_user(
        r#"/* mvs-filter */
fn pixel(uv: vec2f) -> vec4f {
    if uv.x < 0.25 {
        return vec4f(fract(t), f32(frame) / 255.0, tempo.beat_phase, 1.0);
    }
    if uv.x < 0.5 {
        return vec4f(audio.rms, audio.bass, spectrum(0.5), 1.0);
    }
    if uv.x < 0.75 {
        return vec4f(band(900.0, 1100.0), f32(fps) / 255.0, dt * 10.0, 1.0);
    }
    return vec4f(waveform(0.25) * 0.5 + 0.5, spectrum_raw(0.0417), f32(seed) / 255.0, 1.0);
}
"#,
        "probe",
    )
    .unwrap();
    assert!(def.audio.raw && def.audio.waveform);
    let def = Arc::new(def);
    let p = project(false, vec![]);
    let audio = sine_audio(&p);
    let n = 15;
    let filter_audio = FilterAudio::at(&audio, n, def.audio);
    let clock = FilterClock {
        t: 2.25,
        frame: 42,
        fps: 30,
        bpm: 120.0,
        beat: 4.5,
        bar: 1.125,
        beat_phase: 0.5,
        bar_phase: 0.125,
        seed: 200,
    };
    let mut effect = FilterEffect {
        def: def.clone(),
        params: mvs_render::filter::pack(&def.params, &BTreeMap::new(), false),
        clock,
        audio: filter_audio.clone(),
        mix: 1.0,
        blend: BlendMode::Normal,
    };
    let gpu = gpu();
    let settings = FrameSettings {
        size: RenderSize::scaled(W, H, PreviewScale::Full),
        linear_blending: false,
    };
    let mut compositor = Compositor::new(&gpu.device);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    compositor.render(
        &gpu.device,
        &gpu.queue,
        &mut encoder,
        &settings,
        &mut [FrameItem::Filter(&mut effect)],
    );
    gpu.queue.submit([encoder.finish()]);
    let f = readback::read_texture(&gpu.device, &gpu.queue, compositor.output().unwrap()).unwrap();
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let levels = audio.levels(n);
    let raw = audio.spectrum_raw(&mut None, n);
    let wave = audio.waveform(n);
    // The entry at x on a table of `len`, interpolated as the prelude does.
    let at = |table: &[f32], x: f32| {
        let p = x * (table.len() - 1) as f32;
        let i = p.floor() as usize;
        table[i] + (table[i + 1] - table[i]) * (p - i as f32)
    };
    let band = audio.band(&raw, 900.0, 1100.0);
    assert!(band > 0.8, "the sine shows in its band: {band}");
    let cases = [
        (8, [byte(0.25), 42, byte(0.5)]),
        (
            24,
            [
                byte(levels.rms),
                byte(levels.bass),
                byte(at(&levels.spectrum, 0.5)),
            ],
        ),
        (40, [byte(band), 30, byte(10.0 / 30.0)]),
        (
            56,
            [
                byte(at(&wave, 0.25) * 0.5 + 0.5),
                byte(at(&raw, 0.0417)),
                200,
            ],
        ),
    ];
    // Near the sine's bin (1 kHz at 48 kHz / 2048 per bin), and off zero.
    assert!(cases[3].1[1] > 25, "{:?}", cases[3].1);
    assert!(cases[3].1[0].abs_diff(128) > 25, "{:?}", cases[3].1);
    for (x, want) in cases {
        let got = rgb(&f, x, H / 2);
        assert!(near(got, want, 2), "x {x}: got {got:?}, want {want:?}");
    }
}

// ---- user shader files (`filter-layers.md` → User shaders) ----

const INVERT: &str = "/* mvs-filter */\nfn pixel(uv: vec2f) -> vec4f {\n    let c = sample_input(uv);\n    return vec4f(1.0 - c.rgb, c.a);\n}\n";

/// A shader layer of one color, from its `color` param.
const FLAT: &str = "/* mvs-filter\n[[params]]\nname = \"color\"\ntype = \"color\"\ndefault = \"#00ff00\"\n*/\nfn pixel(uv: vec2f) -> vec4f {\n    return params.color;\n}\n";

const SPECTRUM_WARP: &str = include_str!("../../../docs/scripting/examples/spectrum_warp.wgsl");
const PLASMA: &str = include_str!("../../../docs/scripting/examples/plasma.wgsl");

fn user_filter(source: &str, scope: FilterScope) -> Content {
    Content::Filter(FilterContent {
        source: source.into(),
        scope,
        ..FilterContent::default()
    })
}

fn shader_layer(source: &str, params: Value) -> Content {
    let Value::Object(params) = params else {
        panic!("params are an object");
    };
    Content::Shader(mvs_core::project::ShaderContent {
        source: source.into(),
        params: params.into_iter().collect(),
    })
}

#[test]
fn a_user_filter_file_filters_like_a_built_in() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[RED]).with_shader("fx/invert.wgsl", INVERT);
    let p = project(
        false,
        vec![
            image(RED),
            user_filter("fx/invert.wgsl", FilterScope::Below),
        ],
    );
    assert_eq!(center(&draw(&gpu, &p, &media)), [0, 255, 255]);
}

/// A missing file, and one that has never compiled, pass the input
/// through.
#[test]
fn missing_and_broken_user_filters_pass_through() {
    let gpu = gpu();
    let broken = INVERT.replace("1.0 - c.rgb", "1.0 - c.rgbz");
    let media = Solids::new(&gpu, &[RED]).with_shader("fx/broken.wgsl", &broken);
    for source in ["fx/missing.wgsl", "fx/broken.wgsl"] {
        let p = project(
            false,
            vec![image(RED), user_filter(source, FilterScope::Below)],
        );
        assert_eq!(center(&draw(&gpu, &p, &media)), RED, "{source}");
    }
}

/// A `"layer"` filter at the bottom of the stack gets an empty, transparent
/// input, so a user filter that draws without it shows, and a `"layer"`
/// filter above chains onto it.
#[test]
fn a_layer_filter_at_the_bottom_draws_on_the_empty_frame() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[])
        .with_shader("fx/flat.wgsl", FLAT)
        .with_shader("fx/invert.wgsl", INVERT);
    let mut p = project(false, vec![user_filter("fx/flat.wgsl", FilterScope::Layer)]);
    assert_eq!(center(&draw(&gpu, &p, &media)), [0, 255, 0]);
    let id = p.alloc_layer_id();
    let chain = user_filter("fx/invert.wgsl", FilterScope::Layer);
    p.layers.push(Layer::new(id, "invert", 1, chain));
    assert_eq!(center(&draw(&gpu, &p, &media)), [255, 0, 255]);
}

/// A shader layer draws from nothing, composited with its own opacity,
/// and a `"layer"` filter above it filters it.
#[test]
fn a_shader_layer_draws_and_composites_like_a_layer() {
    let gpu = gpu();
    let media = Solids::new(&gpu, &[BLUE])
        .with_shader("fx/flat.wgsl", FLAT)
        .with_shader("fx/invert.wgsl", INVERT);
    let mut p = project(
        false,
        vec![
            image(BLUE),
            shader_layer("fx/flat.wgsl", json!({"color": "#ff0000"})),
        ],
    );
    assert_eq!(center(&draw(&gpu, &p, &media)), RED);
    p.layers[1].compositing.opacity = 0.5;
    assert!(near(center(&draw(&gpu, &p, &media)), [128, 0, 128], 1));
    p.layers[1].compositing.opacity = 1.0;
    let id = p.alloc_layer_id();
    let chain = user_filter("fx/invert.wgsl", FilterScope::Layer);
    p.layers.push(Layer::new(id, "invert", 1, chain));
    assert_eq!(center(&draw(&gpu, &p, &media)), [0, 255, 255]);
    // Missing: draws nothing.
    let p = project(
        false,
        vec![image(BLUE), shader_layer("fx/none.wgsl", json!({}))],
    );
    assert_eq!(center(&draw(&gpu, &p, &media)), BLUE);
}

/// The examples in `docs/scripting/examples` load, validate and draw.
#[test]
fn the_example_shaders_draw() {
    use mvs_render::filter::user::load;
    for (text, stem) in [(SPECTRUM_WARP, "spectrum_warp"), (PLASMA, "plasma")] {
        load(text, stem).unwrap_or_else(|e| panic!("{stem}: {e}"));
    }
    let gpu = gpu();
    let media = Solids::new(&gpu, &[RED])
        .with_split(&gpu)
        .with_shader("warp.wgsl", SPECTRUM_WARP)
        .with_shader("plasma.wgsl", PLASMA);
    // Silence: the spectrum is 0, so the warp moves nothing.
    let p = project(
        false,
        vec![
            image_at(SPLIT),
            user_filter("warp.wgsl", FilterScope::Below),
        ],
    );
    let f = draw(&gpu, &p, &media);
    assert_eq!(rgb(&f, 8, H / 2), RED);
    assert_eq!(rgb(&f, W - 8, H / 2), BLUE);
    // Plasma: opaque, between its two colors, and not the same everywhere.
    let p = project(
        false,
        vec![shader_layer(
            "plasma.wgsl",
            json!({"color_a": "#ff0000", "color_b": "#0000ff", "scale": 5.0}),
        )],
    );
    let f = draw(&gpu, &p, &media);
    let px: Vec<[u8; 3]> = (0..W).step_by(8).map(|x| rgb(&f, x, H / 2)).collect();
    assert!(
        px.iter()
            .all(|c| c[1] == 0 && c[0] as u16 + c[2] as u16 >= 250),
        "{px:?}"
    );
    assert!(px.iter().any(|c| *c != px[0]), "{px:?}");
}

/// `uv_to_canvas` measures from the canvas center with the canvas 1 wide,
/// also when a shader layer's input is larger than the canvas (clip off),
/// and `canvas_to_uv` is its inverse.
#[test]
fn uv_to_canvas_has_the_canvas_one_wide() {
    const PROBE: &str = "/* mvs-filter */\nfn pixel(uv: vec2f) -> vec4f {\n    let p = uv_to_canvas(uv);\n    let back = length(canvas_to_uv(p) - uv) * 1000.0;\n    return vec4f(p + 0.5, back, 1.0);\n}\n";
    let gpu = gpu();
    let media = Solids::new(&gpu, &[]).with_shader("probe.wgsl", PROBE);
    let mut p = project(false, vec![shader_layer("probe.wgsl", json!({}))]);
    // Pixel (48, 9)'s center, from the canvas center (32, 18), over 64.
    let want = |v: f64| ((v / 64.0 + 0.5) * 255.0).round() as u8;
    let want = [want(48.5 - 32.0), want(9.5 - 18.0), 0];
    for clip in [true, false] {
        p.layers[0].compositing.clip = clip;
        let got = rgb(&draw(&gpu, &p, &media), 48, 9);
        assert!(
            near(got, want, 1),
            "clip {clip}: got {got:?}, want {want:?}"
        );
    }
}
