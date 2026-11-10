//! Compositing math on the GPU (`features/compositor.md`).
//!
//! Guardrail #10: tiny 64×64 reference images of each blend mode, with linear
//! blending on and off, in `tests/reference/`. Each render is compared with
//! its committed image and with a CPU model of the spec's formulas, so a
//! reference image can't silently bless a wrong result. Regenerate the images
//! with `MVS_BLESS=1 cargo test -p mvs-render --test compositing`.

mod common;

use std::path::PathBuf;

use common::{TestLayer, gpu, pixel, px_rect, render, settings};
use mvs_core::project::BlendMode;
use mvs_render::Compositor;
use mvs_render::color::{linear_to_srgb, prepare};
use mvs_render::content::FillRect;
use mvs_render::readback::Frame;

const SIZE: u32 = 64;
/// Allowed difference per channel, in 8-bit levels: RGBA16F intermediates
/// and GPU rounding differ slightly between drivers.
const TOLERANCE: u8 = 2;

const BG: [f32; 4] = [0.2, 0.4, 0.8, 1.0];
const BG_HALF: [f32; 4] = [0.9, 0.2, 0.3, 0.5];
const TOP: [f32; 4] = [0.9, 0.6, 0.1, 0.75];
const TOP_OPACITY: f64 = 0.8;

/// Pixel-aligned rectangles, `(x0, y0, x1, y1)` in pixels, so every pixel is
/// either fully inside or fully outside each one.
const BG_RECT: (u32, u32, u32, u32) = (0, 0, 32, 64);
const BG_HALF_RECT: (u32, u32, u32, u32) = (32, 0, 64, 32);
const TOP_RECT: (u32, u32, u32, u32) = (16, 8, 48, 56);

fn rect(s: &mvs_render::FrameSettings, r: (u32, u32, u32, u32), color: [f32; 4]) -> FillRect {
    px_rect(s, r.0.into(), r.1.into(), r.2.into(), r.3.into(), color)
}

fn inside(r: (u32, u32, u32, u32), x: u32, y: u32) -> bool {
    r.0 <= x && x < r.2 && r.1 <= y && y < r.3
}

/// The background layer covers an opaque region, a half-transparent region
/// and an empty one, so every blend mode is seen over `da` = 1, 0.5 and 0.
fn scene(mode: BlendMode, linear: bool) -> (mvs_render::FrameSettings, Vec<TestLayer>) {
    let s = settings(SIZE, SIZE, linear);
    let bg = TestLayer::new(vec![rect(&s, BG_RECT, BG), rect(&s, BG_HALF_RECT, BG_HALF)]);
    let mut top = TestLayer::new(vec![rect(&s, TOP_RECT, TOP)]);
    top.compositing.blend = mode;
    top.compositing.opacity = TOP_OPACITY;
    (s, vec![bg, top])
}

fn blend(s: [f32; 4], d: [f32; 4], mode: BlendMode) -> [f32; 4] {
    let (sa, da) = (s[3], d[3]);
    let c = |i: usize| match mode {
        BlendMode::Normal => s[i] + d[i] * (1.0 - sa),
        BlendMode::Add => s[i] + d[i],
        BlendMode::Screen => s[i] + d[i] - s[i] * d[i],
        BlendMode::Multiply => s[i] * d[i] + s[i] * (1.0 - da) + d[i] * (1.0 - sa),
        BlendMode::Difference => s[i] + d[i] - 2.0 * (s[i] * da).min(d[i] * sa),
    };
    [c(0), c(1), c(2), sa + da * (1.0 - sa)]
}

/// The CPU model of the frame: the spec's formulas, composited over black.
fn expected(mode: BlendMode, linear: bool, x: u32, y: u32) -> [u8; 4] {
    let mut acc = [0.0; 4];
    if inside(BG_RECT, x, y) {
        acc = blend(prepare(BG, linear), acc, BlendMode::Normal);
    }
    if inside(BG_HALF_RECT, x, y) {
        acc = blend(prepare(BG_HALF, linear), acc, BlendMode::Normal);
    }
    if inside(TOP_RECT, x, y) {
        let s = prepare(TOP, linear).map(|c| c * TOP_OPACITY as f32);
        acc = blend(s, acc, mode);
    }
    let out = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        let c = if linear { linear_to_srgb(c) } else { c };
        (c * 255.0).round() as u8
    };
    [out(acc[0]), out(acc[1]), out(acc[2]), 255]
}

fn name(mode: BlendMode, linear: bool) -> String {
    let mode = match mode {
        BlendMode::Normal => "normal",
        BlendMode::Add => "add",
        BlendMode::Screen => "screen",
        BlendMode::Multiply => "multiply",
        BlendMode::Difference => "difference",
    };
    format!("{mode}_{}.png", if linear { "linear" } else { "srgb" })
}

fn reference_path(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/reference")
        .join(file)
}

fn close(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= TOLERANCE)
}

fn check_against_model(frame: &Frame, mode: BlendMode, linear: bool) {
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (got, want) = (pixel(frame, x, y), expected(mode, linear, x, y));
            assert!(
                close(got, want),
                "{}: pixel ({x}, {y}) is {got:?}, the spec's formulas give {want:?}",
                name(mode, linear)
            );
        }
    }
}

fn check_against_reference(frame: &Frame, file: &str) {
    let path = reference_path(file);
    if std::env::var_os("MVS_BLESS").is_some() {
        image::save_buffer(
            &path,
            &frame.pixels,
            SIZE,
            SIZE,
            image::ExtendedColorType::Rgba8,
        )
        .expect("write reference image");
        return;
    }
    let reference = image::open(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (bless with MVS_BLESS=1)", path.display()))
        .into_rgba8();
    assert_eq!(reference.dimensions(), (SIZE, SIZE), "{file}");
    for (i, (got, want)) in frame
        .pixels
        .chunks(4)
        .zip(reference.as_raw().chunks(4))
        .enumerate()
    {
        let (x, y) = (i as u32 % SIZE, i as u32 / SIZE);
        assert!(
            got.iter()
                .zip(want)
                .all(|(a, b)| a.abs_diff(*b) <= TOLERANCE),
            "{file}: pixel ({x}, {y}) is {got:?}, the reference has {want:?}"
        );
    }
}

#[test]
fn blend_modes_match_reference_images() {
    let gpu = gpu();
    let mut compositor = Compositor::new(&gpu.device);
    let modes = [
        BlendMode::Normal,
        BlendMode::Add,
        BlendMode::Screen,
        BlendMode::Multiply,
        BlendMode::Difference,
    ];
    for mode in modes {
        for linear in [true, false] {
            let (s, mut layers) = scene(mode, linear);
            let frame = render(&gpu, &mut compositor, &s, &mut layers);
            check_against_model(&frame, mode, linear);
            check_against_reference(&frame, &name(mode, linear));
        }
    }
}

#[test]
fn linear_blending_changes_add_and_screen_over_opaque_content() {
    // Over the opaque background, normal blending of an opaque layer is the
    // same either way, while add and screen change visibly.
    let gpu = gpu();
    let mut compositor = Compositor::new(&gpu.device);
    let mut probe = |mode, linear| {
        let (s, mut layers) = scene(mode, linear);
        layers[1].fill.rects[0].color[3] = 1.0;
        layers[1].compositing.opacity = 1.0;
        pixel(&render(&gpu, &mut compositor, &s, &mut layers), 20, 20)
    };
    assert!(close(
        probe(BlendMode::Normal, true),
        probe(BlendMode::Normal, false)
    ));
    for mode in [BlendMode::Add, BlendMode::Screen] {
        let (on, off) = (probe(mode, true), probe(mode, false));
        assert!(
            on.iter().zip(off).any(|(a, b)| a.abs_diff(b) > 10),
            "{mode:?}: {on:?} vs {off:?}"
        );
    }
}

/// A white layer over black, linear blending off: the output is its alpha.
fn white(s: &mvs_render::FrameSettings, x0: f64, y0: f64, x1: f64, y1: f64) -> TestLayer {
    TestLayer::new(vec![px_rect(s, x0, y0, x1, y1, [1.0; 4])])
}

#[test]
fn opacity_is_multiplied_by_the_fade() {
    let gpu = gpu();
    let mut compositor = Compositor::new(&gpu.device);
    let s = settings(SIZE, SIZE, false);
    let mut layer = white(&s, 0.0, 0.0, 64.0, 64.0);
    layer.compositing.opacity = 0.5;
    layer.fade = 0.5;
    let frame = render(&gpu, &mut compositor, &s, &mut [layer]);
    assert!(close(pixel(&frame, 10, 10), [64, 64, 64, 255]));
}

#[test]
fn transforms_move_rotate_and_scale_content() {
    let gpu = gpu();
    let mut compositor = Compositor::new(&gpu.device);
    let s = settings(SIZE, SIZE, false);
    let lit = |f: &Frame, x, y| pixel(f, x, y)[0] > 200;
    let dark = |f: &Frame, x, y| pixel(f, x, y)[0] < 20;

    // Position is in units: 16 px to the right.
    let mut layer = white(&s, 0.0, 0.0, 8.0, 8.0);
    layer.compositing.transform.x = 16.0 / s.size.unit();
    let f = render(&gpu, &mut compositor, &s, &mut [layer]);
    assert!(lit(&f, 20, 4) && dark(&f, 4, 4));

    // Rotation is clockwise around the anchor: right of center → below it.
    let mut layer = white(&s, 40.0, 28.0, 48.0, 36.0);
    layer.compositing.transform.rotation = 90.0;
    let f = render(&gpu, &mut compositor, &s, &mut [layer]);
    assert!(lit(&f, 32, 44) && dark(&f, 44, 32));

    // Scale is around the anchor: the top-left corner.
    let mut layer = white(&s, 8.0, 8.0, 16.0, 16.0);
    let t = &mut layer.compositing.transform;
    (t.anchor_x, t.anchor_y) = (0.0, 0.0);
    t.set_scale(2.0);
    let f = render(&gpu, &mut compositor, &s, &mut [layer]);
    assert!(lit(&f, 17, 17) && lit(&f, 30, 30) && dark(&f, 12, 12) && dark(&f, 33, 33));

    // Unlinked, X and Y scale apart: flipped horizontally around the
    // center, at full height.
    let mut layer = white(&s, 8.0, 8.0, 16.0, 56.0);
    let t = &mut layer.compositing.transform;
    (t.scale_x, t.scale_y, t.scale_linked) = (-1.0, 1.0, false);
    let f = render(&gpu, &mut compositor, &s, &mut [layer]);
    assert!(lit(&f, 52, 12) && lit(&f, 52, 52) && dark(&f, 12, 12));
}

#[test]
fn unclipped_layers_keep_content_from_outside_the_canvas() {
    let gpu = gpu();
    let mut compositor = Compositor::new(&gpu.device);
    let s = settings(SIZE, SIZE, false);
    let probe = |clip: bool, compositor: &mut Compositor| {
        // Entirely right of the canvas at 100%; at 50% around the center it
        // lands at x 51..61, y 28..36.
        let mut layer = white(&s, 70.0, 24.0, 90.0, 40.0);
        layer.compositing.clip = clip;
        layer.compositing.transform.set_scale(0.5);
        pixel(&render(&gpu, compositor, &s, &mut [layer]), 56, 32)[0]
    };
    assert!(probe(false, &mut compositor) > 200);
    assert!(probe(true, &mut compositor) < 20);
}
