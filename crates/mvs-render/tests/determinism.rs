//! Guardrail #5 at the render level: the same scene rendered twice from a
//! fresh compositor gives bit-identical frames.

mod common;

use common::{TestLayer, gpu, px_rect, record, settings};
use mvs_core::determinism::hash_bytes;
use mvs_core::project::BlendMode;
use mvs_render::Compositor;
use mvs_render::readback::Readback;

const FRAMES: u64 = 4;

/// Renders an animated 2-layer scene at 160×90, reading frames back through
/// the double-buffered [`Readback`], and returns one hash per frame.
fn run() -> Vec<u64> {
    let gpu = gpu();
    let mut compositor = Compositor::new(&gpu.device);
    let mut readback = Readback::new();
    let s = settings(160, 90, true);
    let mut layers = vec![
        TestLayer::new(vec![
            px_rect(&s, 0.0, 0.0, 160.0, 90.0, [0.1, 0.2, 0.4, 1.0]),
            px_rect(&s, 20.0, 10.0, 90.0, 70.0, [0.9, 0.3, 0.2, 0.6]),
        ]),
        TestLayer::new(vec![px_rect(
            &s,
            50.0,
            20.0,
            130.0,
            80.0,
            [0.2, 0.9, 0.5, 0.8],
        )]),
    ];
    layers[1].compositing.blend = BlendMode::Screen;
    layers[1].compositing.clip = false;

    let mut frames = Vec::new();
    for n in 0..FRAMES {
        let t = &mut layers[1].compositing.transform;
        t.rotation = n as f64 * 13.0;
        t.set_scale(0.7 + n as f64 * 0.1);
        t.x = n as f64 * 31.0;
        layers[1].compositing.opacity = 1.0 - n as f64 * 0.15;

        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        record(&gpu, &mut compositor, &mut encoder, &s, &mut layers);
        let output = compositor.output().expect("rendered");
        let done = readback
            .copy(&gpu.device, &mut encoder, output, n)
            .expect("copy");
        readback.submitted(gpu.queue.submit([encoder.finish()]));
        frames.extend(done);
    }
    frames.extend(readback.finish(&gpu.device).expect("finish"));

    let tags: Vec<u64> = frames.iter().map(|f| f.tag).collect();
    assert_eq!(
        tags,
        (0..FRAMES).collect::<Vec<_>>(),
        "frames come back in order"
    );
    assert!(frames.iter().all(|f| f.pixels.len() == 160 * 90 * 4));
    frames.iter().map(|f| hash_bytes(&f.pixels)).collect()
}

#[test]
fn rendering_is_deterministic() {
    let a = run();
    let b = run();
    assert_eq!(a, b);
    // The scene animates, so the frames differ from each other.
    assert!(a.windows(2).all(|w| w[0] != w[1]), "{a:?}");
}
