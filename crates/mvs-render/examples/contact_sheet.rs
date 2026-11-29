//! Renders a contact sheet of the compositor for a visual check by eye:
//! `cargo run -p mvs-render --example contact_sheet -- [out.png]`. Without a
//! path, it writes `target/contact_sheet.png` in the workspace.
//!
//! Rows, top to bottom:
//! 1-5. Blend modes (normal, add, screen, multiply, difference). Left: linear
//!      blending on; right: off. The background has gray steps (top) and
//!      red, green, blue and white blocks (bottom); the layer on top holds
//!      three overlapping opaque squares and a half-transparent bar, rotated.
//! 6.   Transforms: clipping on, clipping off (both scaled to 50%, with a
//!      frame drawn just outside the canvas), opacity 0.5 × fade 0.5, and
//!      rotation around the top-left anchor plus a move.
//! 7.   Units: one layout at 16:9, at ½ preview scale (shown 2× enlarged),
//!      and at 9:16.
//! 8-9. Image fit modes (contain, cover, stretch, blur-extend, mirror-extend)
//!      of a 4:3 test image at 16:9, then at 9:16. The image has a white
//!      border, a grid, a red circle in the middle and a corner marker
//!      (yellow, top left), so crops and reflections are easy to see.
//! 10.  Text over the cover-fitted image: centered, two lines, with outline
//!      and shadow; a bold italic caption anchored bottom left with a margin;
//!      the same at ½ preview scale (shown 2× enlarged); and at 9:16.
//! 11.  Color adjust filters on the cover-fitted image: unfiltered; a
//!      `"layer"` chain (saturation 0, then a warm tint) on the image scaled
//!      to 60% and rotated; a `"below"` filter (hue +120°) with an
//!      unfiltered copy at 40% above it; exposure −1 and contrast 1.5 at a
//!      50% mix; and an unchanged copy with blend add, which brightens.
//! 12.  Kaleidoscopes on the cover-fitted image: the defaults (6 segments,
//!      mirror edges) as `"below"`; 3 segments turned 20° around a center
//!      moved right, as `"layer"` on the image scaled to 60% and rotated;
//!      then zoom 0.4 with each edge mode: transparent, clamp, mirror and
//!      repeat.
//! 13.  Blurs on the cover-fitted image: 40 units, `"below"`, clamp edges;
//!      the same with transparent edges (a dark rim); a `"layer"` chain
//!      (blur 30, then a warm tint) on the image scaled to 60%, rotated, with
//!      clipping off; a 60-unit blur with blend add on the same (a glow);
//!      and the first at ½ preview scale (shown 2× enlarged), which should
//!      match it.

// Guardrail #18: a tool that owns its process opens its own device.
#![allow(clippy::disallowed_methods)]

use std::path::{Path, PathBuf};

use std::sync::Arc;

use mvs_core::project::{BlendMode, Compositing, Fit, Outline, Shadow, TextAnchor, TextContent};
use mvs_render::content::{Effect, Fill, FillRect, LayerContent};
use mvs_render::filter::{self, gpu::FilterAudio, gpu::FilterClock, gpu::FilterEffect};
use mvs_render::gpu::Gpu;
use mvs_render::image::ImageData;
use mvs_render::image_layer::{Image, ImageTexture};
use mvs_render::readback::{self, Frame};
use mvs_render::text_layer::{Text, TextRenderer};
use mvs_render::{Compositor, FrameItem, FrameSettings, LayerInput, PreviewScale, RenderSize};
use mvs_script::decl::ParamValue;

const GAP: u32 = 10;

struct Layer {
    compositing: Compositing,
    fade: f64,
    fill: Fill,
}

fn layer(rects: Vec<FillRect>) -> Layer {
    Layer {
        compositing: Compositing::default(),
        fade: 1.0,
        fill: Fill { rects },
    }
}

fn r(x: f64, y: f64, w: f64, h: f64, color: [f32; 4]) -> FillRect {
    FillRect { x, y, w, h, color }
}

fn render(gpu: &Gpu, compositor: &mut Compositor, s: FrameSettings, layers: &mut [Layer]) -> Frame {
    let inputs: Vec<LayerInput> = layers
        .iter_mut()
        .map(|l| LayerInput {
            compositing: &l.compositing,
            fade: l.fade,
            content: &mut l.fill,
            effects: &mut [],
        })
        .collect();
    render_inputs(gpu, compositor, s, inputs)
}

/// A color adjust filter with these params (the rest at their defaults).
fn color_adjust(params: &[(&str, ParamValue)], mix: f64, blend: BlendMode) -> Box<dyn Effect> {
    shader_filter("color_adjust", params, mix, blend)
}

/// The built-in filter `id` with these params (the rest at their defaults).
fn shader_filter(
    id: &str,
    params: &[(&str, ParamValue)],
    mix: f64,
    blend: BlendMode,
) -> Box<dyn Effect> {
    let def = filter::find(id).expect("a built-in");
    let values = params
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect();
    Box::new(FilterEffect {
        def: def.clone(),
        params: filter::pack(&def.params, &values, true),
        clock: FilterClock::default(),
        audio: FilterAudio::default(),
        mix,
        blend,
    })
}

/// Row 11: see the module docs.
fn filter_row(
    gpu: &Gpu,
    compositor: &mut Compositor,
    texture: &Arc<ImageTexture>,
    s: FrameSettings,
) -> Vec<Frame> {
    let image = || Image {
        texture: texture.clone(),
        fit: Fit::Cover,
        blur: 40.0,
        dim: 0.6,
    };
    let num = ParamValue::Number;
    let plain = Compositing::default();
    let mut small = Compositing::default();
    small.transform.set_scale(0.6);
    small.transform.rotation = 15.0;
    let mut tiny = Compositing::default();
    tiny.transform.set_scale(0.4);
    let mut draw = |items: &mut [FrameItem]| {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        compositor.render(&gpu.device, &gpu.queue, &mut encoder, &s, items);
        gpu.queue.submit([encoder.finish()]);
        let output = compositor.output().expect("rendered");
        readback::read_texture(&gpu.device, &gpu.queue, output).expect("readback")
    };
    let layer = |compositing, content, effects| {
        FrameItem::Layer(LayerInput {
            compositing,
            fade: 1.0,
            content,
            effects,
        })
    };
    let (mut a, mut b, mut b2, mut d, mut e, mut f) =
        (image(), image(), image(), image(), image(), image());
    let mut chain = vec![
        color_adjust(&[("saturation", num(0.0))], 1.0, BlendMode::Normal),
        color_adjust(
            &[
                ("tint", ParamValue::Text("#ffb060".into())),
                ("tint_amount", num(1.0)),
            ],
            1.0,
            BlendMode::Normal,
        ),
    ];
    let mut hue = color_adjust(&[("hue", num(120.0))], 1.0, BlendMode::Normal);
    let mut grade = vec![color_adjust(
        &[("exposure", num(-1.0)), ("contrast", num(1.5))],
        0.5,
        BlendMode::Normal,
    )];
    let mut add = vec![color_adjust(&[], 1.0, BlendMode::Add)];
    vec![
        draw(&mut [layer(&plain, &mut a, &mut [])]),
        draw(&mut [layer(&small, &mut b, &mut chain)]),
        draw(&mut [
            layer(&plain, &mut b2, &mut []),
            FrameItem::Filter(hue.as_mut()),
            layer(&tiny, &mut d, &mut []),
        ]),
        draw(&mut [layer(&plain, &mut e, &mut grade)]),
        draw(&mut [layer(&plain, &mut f, &mut add)]),
    ]
}

/// Row 12: see the module docs.
fn kaleidoscope_row(
    gpu: &Gpu,
    compositor: &mut Compositor,
    texture: &Arc<ImageTexture>,
    s: FrameSettings,
) -> Vec<Frame> {
    let image = || Image {
        texture: texture.clone(),
        fit: Fit::Cover,
        blur: 40.0,
        dim: 0.6,
    };
    let num = ParamValue::Number;
    let text = |v: &str| ParamValue::Text(v.into());
    let kaleidoscope = |params: &[(&str, ParamValue)]| {
        shader_filter("kaleidoscope", params, 1.0, BlendMode::Normal)
    };
    let plain = Compositing::default();
    let mut small = Compositing::default();
    small.transform.set_scale(0.6);
    small.transform.rotation = 15.0;
    let mut draw = |items: &mut [FrameItem]| {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        compositor.render(&gpu.device, &gpu.queue, &mut encoder, &s, items);
        gpu.queue.submit([encoder.finish()]);
        let output = compositor.output().expect("rendered");
        readback::read_texture(&gpu.device, &gpu.queue, output).expect("readback")
    };
    let mut frames = Vec::new();
    let mut a = image();
    let mut k = kaleidoscope(&[]);
    frames.push(draw(&mut [
        FrameItem::Layer(LayerInput {
            compositing: &plain,
            fade: 1.0,
            content: &mut a,
            effects: &mut [],
        }),
        FrameItem::Filter(k.as_mut()),
    ]));
    let mut b = image();
    let mut chain = vec![kaleidoscope(&[
        ("segments", num(3.0)),
        ("angle", num(20.0)),
        ("center_x", num(60.0)),
    ])];
    frames.push(draw(&mut [FrameItem::Layer(LayerInput {
        compositing: &small,
        fade: 1.0,
        content: &mut b,
        effects: &mut chain,
    })]));
    for edge in ["transparent", "clamp", "mirror", "repeat"] {
        let mut c = image();
        let mut k = kaleidoscope(&[("zoom", num(0.4)), ("edge", text(edge))]);
        frames.push(draw(&mut [
            FrameItem::Layer(LayerInput {
                compositing: &plain,
                fade: 1.0,
                content: &mut c,
                effects: &mut [],
            }),
            FrameItem::Filter(k.as_mut()),
        ]));
    }
    frames
}

/// Row 13: see the module docs.
fn blur_row(
    gpu: &Gpu,
    compositor: &mut Compositor,
    texture: &Arc<ImageTexture>,
    [w, h]: [u32; 2],
) -> Vec<Frame> {
    let image = || Image {
        texture: texture.clone(),
        fit: Fit::Cover,
        blur: 40.0,
        dim: 0.6,
    };
    let num = ParamValue::Number;
    let text = |v: &str| ParamValue::Text(v.into());
    let blur = |params: &[(&str, ParamValue)], blend| shader_filter("blur", params, 1.0, blend);
    let plain = Compositing::default();
    let mut small = Compositing::default();
    small.transform.set_scale(0.6);
    small.transform.rotation = 15.0;
    small.clip = false;
    let mut draw = |s: &FrameSettings, items: &mut [FrameItem]| {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        compositor.render(&gpu.device, &gpu.queue, &mut encoder, s, items);
        gpu.queue.submit([encoder.finish()]);
        let output = compositor.output().expect("rendered");
        readback::read_texture(&gpu.device, &gpu.queue, output).expect("readback")
    };
    let full = settings(w, h, PreviewScale::Full, true);
    let half = settings(w, h, PreviewScale::Half, true);
    let mut below = |s: &FrameSettings, params: &[(&str, ParamValue)]| {
        let mut a = image();
        let mut f = blur(params, BlendMode::Normal);
        draw(
            s,
            &mut [
                FrameItem::Layer(LayerInput {
                    compositing: &plain,
                    fade: 1.0,
                    content: &mut a,
                    effects: &mut [],
                }),
                FrameItem::Filter(f.as_mut()),
            ],
        )
    };
    let mut frames = vec![
        below(&full, &[("radius", num(40.0))]),
        below(
            &full,
            &[("radius", num(40.0)), ("edge", text("transparent"))],
        ),
    ];
    let half_frame = below(&half, &[("radius", num(40.0))]);
    let chains = [
        vec![
            blur(&[("radius", num(30.0))], BlendMode::Normal),
            color_adjust(
                &[("tint", text("#ffb060")), ("tint_amount", num(1.0))],
                1.0,
                BlendMode::Normal,
            ),
        ],
        vec![blur(&[("radius", num(60.0))], BlendMode::Add)],
    ];
    for mut chain in chains {
        let mut b = image();
        frames.push(draw(
            &full,
            &mut [FrameItem::Layer(LayerInput {
                compositing: &small,
                fade: 1.0,
                content: &mut b,
                effects: &mut chain,
            })],
        ));
    }
    frames.push(enlarge(&half_frame, 2));
    frames
}

fn render_content(
    gpu: &Gpu,
    compositor: &mut Compositor,
    s: FrameSettings,
    content: &mut dyn LayerContent,
) -> Frame {
    let compositing = Compositing::default();
    let inputs = [LayerInput {
        compositing: &compositing,
        fade: 1.0,
        content,
        effects: &mut [],
    }];
    render_inputs(gpu, compositor, s, inputs)
}

fn render_inputs<'a>(
    gpu: &Gpu,
    compositor: &mut Compositor,
    s: FrameSettings,
    inputs: impl IntoIterator<Item = LayerInput<'a>>,
) -> Frame {
    let mut items: Vec<FrameItem> = inputs.into_iter().map(FrameItem::from).collect();
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    compositor.render(&gpu.device, &gpu.queue, &mut encoder, &s, &mut items);
    gpu.queue.submit([encoder.finish()]);
    readback::read_texture(
        &gpu.device,
        &gpu.queue,
        compositor.output().expect("rendered"),
    )
    .expect("readback")
}

fn settings(w: u32, h: u32, scale: PreviewScale, linear: bool) -> FrameSettings {
    FrameSettings {
        size: RenderSize::scaled(w, h, scale),
        linear_blending: linear,
    }
}

/// The blend-mode scene, in units on a 1920×1080-unit canvas.
fn blend_scene(mode: BlendMode) -> Vec<Layer> {
    let mut bg = Vec::new();
    for i in 0..8 {
        let v = i as f32 / 7.0;
        bg.push(r(
            -960.0 + i as f64 * 240.0,
            -540.0,
            240.0,
            540.0,
            [v, v, v, 1.0],
        ));
    }
    let blocks = [
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [1.0; 4],
    ];
    for (i, c) in blocks.into_iter().enumerate() {
        bg.push(r(-960.0 + i as f64 * 480.0, 0.0, 480.0, 540.0, c));
    }
    let mut top = layer(vec![
        r(-500.0, -380.0, 420.0, 420.0, [0.9, 0.2, 0.2, 1.0]),
        r(-200.0, -200.0, 420.0, 420.0, [0.2, 0.8, 0.3, 1.0]),
        r(100.0, -380.0, 420.0, 420.0, [0.2, 0.4, 0.9, 1.0]),
        r(-800.0, 250.0, 1600.0, 140.0, [1.0, 0.8, 0.2, 0.5]),
    ]);
    top.compositing.blend = mode;
    top.compositing.transform.rotation = 12.0;
    vec![layer(bg), top]
}

/// A frame just outside the canvas, a cross through the center and a dark
/// backdrop, so clipping shows at 50% scale.
fn clip_scene(clip: bool) -> Vec<Layer> {
    let c = [1.0, 0.85, 0.2, 1.0];
    let mut l = layer(vec![
        r(-960.0, -540.0, 1920.0, 1080.0, [0.15, 0.2, 0.35, 1.0]),
        r(-1060.0, -640.0, 2120.0, 60.0, c),
        r(-1060.0, 580.0, 2120.0, 60.0, c),
        r(-1060.0, -640.0, 60.0, 1280.0, c),
        r(1000.0, -640.0, 60.0, 1280.0, c),
        r(-20.0, -540.0, 40.0, 1080.0, [1.0; 4]),
        r(-960.0, -20.0, 1920.0, 40.0, [1.0; 4]),
    ]);
    l.compositing.clip = clip;
    l.compositing.transform.set_scale(0.5);
    vec![l]
}

/// Content placed in units: a centered 600-unit square with a 100-unit
/// square on each side, 500 units from the center.
fn units_scene() -> Vec<Layer> {
    let mut rects = vec![r(-300.0, -300.0, 600.0, 600.0, [0.9, 0.5, 0.2, 1.0])];
    for (x, y) in [(-500.0, 0.0), (500.0, 0.0), (0.0, -500.0), (0.0, 500.0)] {
        rects.push(r(x - 50.0, y - 50.0, 100.0, 100.0, [1.0; 4]));
    }
    vec![
        layer(vec![r(
            -2000.0,
            -2000.0,
            4000.0,
            4000.0,
            [0.15, 0.2, 0.35, 1.0],
        )]),
        layer(rects),
    ]
}

/// Nearest-neighbor enlargement.
/// A 400×300 test image: a blue-to-purple gradient with a grid, a white
/// border, a red circle in the middle and a yellow marker in the top-left
/// corner.
fn test_image() -> ImageData {
    let (w, h) = (400u32, 300u32);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f64 - 200.0, y as f64 - 150.0);
            let c: [u8; 3] = if x < 6 || y < 6 || x >= w - 6 || y >= h - 6 {
                [255, 255, 255]
            } else if x < 60 && y < 60 {
                [255, 220, 0]
            } else if dx * dx + dy * dy < 80.0 * 80.0 {
                [220, 30, 40]
            } else if x % 50 < 2 || y % 50 < 2 {
                [200, 200, 220]
            } else {
                [(40 + x * 120 / w) as u8, 40, (200 - y * 100 / h) as u8]
            };
            px.extend([c[0], c[1], c[2], 255]);
        }
    }
    ImageData::new([w, h], px).expect("valid image")
}

fn enlarge(f: &Frame, k: u32) -> Frame {
    let (w, h) = (f.width * k, f.height * k);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let i = (((y / k) * f.width + x / k) * 4) as usize;
            pixels.extend_from_slice(&f.pixels[i..i + 4]);
        }
    }
    Frame {
        tag: f.tag,
        width: w,
        height: h,
        pixels,
    }
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/contact_sheet.png")
        });
    let gpu = Gpu::headless().expect("GPU adapter");
    eprintln!(
        "adapter: {} ({:?})",
        gpu.adapter_info.name, gpu.adapter_info.backend
    );
    let mut c = Compositor::new(&gpu.device);
    let (w, h) = (480, 270);
    let full = PreviewScale::Full;

    let mut rows: Vec<Vec<Frame>> = Vec::new();
    for mode in [
        BlendMode::Normal,
        BlendMode::Add,
        BlendMode::Screen,
        BlendMode::Multiply,
        BlendMode::Difference,
    ] {
        rows.push(
            [true, false]
                .map(|linear| {
                    render(
                        &gpu,
                        &mut c,
                        settings(w, h, full, linear),
                        &mut blend_scene(mode),
                    )
                })
                .into(),
        );
    }

    let mut transforms = Vec::new();
    for clip in [true, false] {
        transforms.push(render(
            &gpu,
            &mut c,
            settings(w, h, full, true),
            &mut clip_scene(clip),
        ));
    }
    let mut faded = vec![layer(vec![r(-600.0, -300.0, 1200.0, 600.0, [1.0; 4])])];
    faded[0].compositing.opacity = 0.5;
    faded[0].fade = 0.5;
    transforms.push(render(
        &gpu,
        &mut c,
        settings(w, h, full, false),
        &mut faded,
    ));
    let mut rotated = vec![layer(vec![
        r(-960.0, -540.0, 600.0, 300.0, [0.9, 0.3, 0.6, 1.0]),
        r(-960.0, -540.0, 100.0, 100.0, [1.0; 4]),
    ])];
    let t = &mut rotated[0].compositing.transform;
    (t.anchor_x, t.anchor_y, t.rotation, t.x, t.y) = (0.0, 0.0, 30.0, 300.0, 150.0);
    transforms.push(render(
        &gpu,
        &mut c,
        settings(w, h, full, true),
        &mut rotated,
    ));
    rows.push(transforms);

    let half = render(
        &gpu,
        &mut c,
        settings(w, h, PreviewScale::Half, true),
        &mut units_scene(),
    );
    rows.push(vec![
        render(&gpu, &mut c, settings(w, h, full, true), &mut units_scene()),
        enlarge(&half, 2),
        render(&gpu, &mut c, settings(h, w, full, true), &mut units_scene()),
    ]);

    let texture = Arc::new(ImageTexture::new(&gpu.device, &gpu.queue, &test_image()));
    let fits = [
        Fit::Contain,
        Fit::Cover,
        Fit::Stretch,
        Fit::BlurExtend,
        Fit::MirrorExtend,
    ];
    for (fw, fh) in [(w * 3 / 5, h * 3 / 5), (h * 3 / 5, w * 3 / 5)] {
        let row = fits.map(|fit| {
            let mut image = Image {
                texture: texture.clone(),
                fit,
                blur: 40.0,
                dim: 0.6,
            };
            render_content(&gpu, &mut c, settings(fw, fh, full, true), &mut image)
        });
        rows.push(row.into());
    }

    let mut text = TextRenderer::default();
    let title = TextContent {
        text: "mvs\nText layer".into(),
        size: 180.0,
        line_height: 1.1,
        outline: Outline {
            enabled: true,
            width: 6.0,
            color: "#202060".into(),
        },
        shadow: Shadow {
            enabled: true,
            x: 12.0,
            y: 12.0,
            blur: 10.0,
            color: "#000000c0".into(),
        },
        ..TextContent::default()
    };
    let caption = TextContent {
        text: "Artist — Track title".into(),
        size: 96.0,
        weight: 700,
        italic: true,
        color: "#fff4d0".into(),
        anchor: TextAnchor::BottomLeft,
        offset_x: 60.0,
        offset_y: -60.0,
        shadow: Shadow {
            enabled: true,
            ..Shadow::default()
        },
        ..TextContent::default()
    };
    let mut text_frame = |s: FrameSettings, content: &TextContent| {
        let mut back = Image {
            texture: texture.clone(),
            fit: Fit::Cover,
            blur: 0.0,
            dim: 0.0,
        };
        let tex = text
            .texture(&gpu.device, &gpu.queue, content, s.size.unit(), &|_| None)
            .expect("text draws");
        let mut front = Text::new(tex, content);
        let compositing = Compositing::default();
        let inputs = [
            LayerInput {
                compositing: &compositing,
                fade: 1.0,
                content: &mut back,
                effects: &mut [],
            },
            LayerInput {
                compositing: &compositing,
                fade: 1.0,
                content: &mut front,
                effects: &mut [],
            },
        ];
        render_inputs(&gpu, &mut c, s, inputs)
    };
    let half_caption = text_frame(settings(w, h, PreviewScale::Half, true), &caption);
    rows.push(vec![
        text_frame(settings(w, h, full, true), &title),
        text_frame(settings(w, h, full, true), &caption),
        enlarge(&half_caption, 2),
        text_frame(settings(h, w, full, true), &title),
    ]);

    rows.push(filter_row(
        &gpu,
        &mut c,
        &texture,
        settings(w * 3 / 5, h * 3 / 5, full, true),
    ));
    rows.push(kaleidoscope_row(
        &gpu,
        &mut c,
        &texture,
        settings(w * 3 / 5, h * 3 / 5, full, true),
    ));
    rows.push(blur_row(&gpu, &mut c, &texture, [w * 3 / 5, h * 3 / 5]));

    let sheet_w = rows
        .iter()
        .map(|row| row.iter().map(|f| f.width + GAP).sum::<u32>() + GAP)
        .max()
        .unwrap_or(0);
    let sheet_h = rows
        .iter()
        .map(|row| row.iter().map(|f| f.height).max().unwrap_or(0) + GAP)
        .sum::<u32>()
        + GAP;
    let mut sheet = image::RgbaImage::from_pixel(sheet_w, sheet_h, image::Rgba([40, 40, 40, 255]));
    let mut y = GAP;
    for row in &rows {
        let mut x = GAP;
        for f in row {
            for (i, px) in f.pixels.chunks(4).enumerate() {
                let (fx, fy) = (i as u32 % f.width, i as u32 / f.width);
                sheet.put_pixel(x + fx, y + fy, image::Rgba([px[0], px[1], px[2], px[3]]));
            }
            x += f.width + GAP;
        }
        y += row.iter().map(|f| f.height).max().unwrap_or(0) + GAP;
    }
    sheet.save(&out).expect("write the contact sheet");
    let shown = std::fs::canonicalize(&out).unwrap_or(out);
    eprintln!("wrote {}", shown.display());
}
