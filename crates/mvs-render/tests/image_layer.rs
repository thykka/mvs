//! The image layer on the GPU (`features/compositor.md` → Image layer): each
//! fit mode puts the image where `fit_rect` says, and colors survive both
//! linear blending settings.

mod common;

use std::sync::Arc;

use common::{gpu, pixel, settings};
use mvs_core::project::{Compositing, Fit};
use mvs_render::gpu::Gpu;
use mvs_render::image::ImageData;
use mvs_render::image_layer::{Image, ImageTexture};
use mvs_render::readback::{self, Frame};
use mvs_render::{Compositor, FrameItem, LayerInput};

/// 16:9, so a 4:3 image gets bars at the sides.
const CANVAS: [u32; 2] = [64, 36];

const GREEN: [u8; 4] = [0, 255, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// A 16×12 (4:3) image: the top 3 rows green, below them red on the left
/// half and blue on the right.
fn test_image() -> ImageData {
    let (w, h) = (16, 12);
    let mut px = Vec::new();
    for y in 0..h {
        for x in 0..w {
            px.extend(if y < 3 {
                GREEN
            } else if x < w / 2 {
                RED
            } else {
                BLUE
            });
        }
    }
    ImageData::new([w, h], px).unwrap()
}

fn draw(gpu: &Gpu, data: &ImageData, fit: Fit, linear: bool) -> Frame {
    let mut compositor = Compositor::new(&gpu.device);
    let s = settings(CANVAS[0], CANVAS[1], linear);
    let mut image = Image {
        texture: Arc::new(ImageTexture::new(&gpu.device, &gpu.queue, data)),
        fit,
        blur: 40.0,
        dim: 0.6,
    };
    let compositing = Compositing::default();
    let mut layers = [FrameItem::from(LayerInput {
        compositing: &compositing,
        fade: 1.0,
        content: &mut image,
        effects: &mut [],
    })];
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    compositor.render(&gpu.device, &gpu.queue, &mut encoder, &s, &mut layers);
    gpu.queue.submit([encoder.finish()]);
    let output = compositor.output().expect("rendered");
    readback::read_texture(&gpu.device, &gpu.queue, output).expect("readback")
}

/// The strongest channel, or `'k'` for black.
fn hue(p: [u8; 4]) -> char {
    let [r, g, b, _] = p;
    if r.max(g).max(b) < 24 {
        'k'
    } else if r >= g && r >= b {
        'r'
    } else if g >= b {
        'g'
    } else {
        'b'
    }
}

/// Checks `(x, y, hue)` probes of one fit mode's frame.
fn check(fit: Fit, probes: &[(u32, u32, char)]) {
    let gpu = gpu();
    let frame = draw(&gpu, &test_image(), fit, true);
    for &(x, y, want) in probes {
        let got = pixel(&frame, x, y);
        assert_eq!(hue(got), want, "{fit:?}: pixel ({x}, {y}) is {got:?}");
    }
}

// The contain rectangle is 48×36 at x = 8..56, 3 canvas pixels per image
// pixel. Cover scales to 64×48 and crops 6 pixels (1.5 image rows) at the
// top and bottom.

#[test]
fn contain_leaves_transparent_bars() {
    check(
        Fit::Contain,
        &[
            (2, 18, 'k'),
            (61, 18, 'k'),
            (20, 4, 'g'),
            (20, 18, 'r'),
            (44, 18, 'b'),
        ],
    );
}

#[test]
fn cover_fills_and_crops() {
    // Row 7: the image's row 3.4 under cover (red), still green when stretched.
    check(
        Fit::Cover,
        &[(1, 18, 'r'), (62, 18, 'b'), (1, 1, 'g'), (20, 7, 'r')],
    );
}

#[test]
fn stretch_fills_without_cropping() {
    check(
        Fit::Stretch,
        &[(1, 18, 'r'), (62, 18, 'b'), (1, 1, 'g'), (20, 7, 'g')],
    );
}

#[test]
fn mirror_extend_fills_the_bars_with_a_reflection() {
    check(
        Fit::MirrorExtend,
        &[(1, 18, 'r'), (62, 18, 'b'), (1, 1, 'g'), (20, 18, 'r')],
    );
}

#[test]
fn blur_extend_fills_the_bars_with_a_dimmed_copy() {
    let gpu = gpu();
    let frame = draw(&gpu, &test_image(), Fit::BlurExtend, true);
    let bar = pixel(&frame, 1, 24);
    let center = pixel(&frame, 20, 24);
    assert_eq!(hue(bar), 'r', "{bar:?}");
    assert_eq!(center, RED, "the sharp image is on top");
    // Dimmed to 40%: linear 0.4 is about sRGB 170.
    assert!((120..220).contains(&bar[0]), "{bar:?}");
}

#[test]
fn colors_survive_both_blending_settings() {
    let gpu = gpu();
    let gray = [90, 140, 200, 255];
    let data = ImageData::new([4, 4], gray.repeat(16)).unwrap();
    for linear in [true, false] {
        let frame = draw(&gpu, &data, Fit::Stretch, linear);
        let got = pixel(&frame, 30, 18);
        assert!(
            got.iter().zip(gray).all(|(a, b)| a.abs_diff(b) <= 2),
            "linear {linear}: {got:?}"
        );
    }
}

#[test]
fn image_frames_are_deterministic() {
    // Guardrail #5 for image content: blur_extend runs every image pass
    // (mipmapped sampling, the blur, the dimmed backdrop).
    let gpu = gpu();
    let data = test_image();
    let a = draw(&gpu, &data, Fit::BlurExtend, true);
    let b = draw(&gpu, &data, Fit::BlurExtend, true);
    assert!(a.pixels == b.pixels);
}
