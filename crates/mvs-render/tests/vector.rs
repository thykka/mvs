//! Vector-mode script layers through the frame pipeline, on the GPU
//! (`features/script-drawing.md` → Vector mode): placement in both origins,
//! `rect` covering its corners, blending, and `meta.persist` with `fade`.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::gpu;
use mvs_audio::data::AudioData;
use mvs_core::determinism::hash_bytes;
use mvs_core::project::{Content, Layer, Project, ScriptContent};
use mvs_render::gpu::Gpu;
use mvs_render::image_layer::ImageTexture;
use mvs_render::readback::{self, Frame};
use mvs_render::{FramePipeline, MediaSource, PreviewScale, Scene};
use mvs_script::Options;

static SILENT: AudioData = AudioData {
    track: None,
    decoded: None,
};

/// One script file, whose text a test can change (a hot reload).
#[derive(Default)]
struct ScriptFile(Mutex<Option<Arc<str>>>);

impl ScriptFile {
    fn new(source: &str) -> Self {
        Self(Mutex::new(Some(source.into())))
    }

    fn save(&self, source: &str) {
        *self.0.lock().unwrap() = Some(source.into());
    }
}

impl MediaSource for ScriptFile {
    fn image(&self, _: &str) -> Option<Arc<ImageTexture>> {
        None
    }
    fn font(&self, _: &str) -> Option<Arc<Vec<u8>>> {
        None
    }
    fn script(&self, _: &str) -> Option<Arc<str>> {
        self.0.lock().unwrap().clone()
    }
}

/// 64×36 pixels: one pixel is 30 units (the canvas is 1920×1080 units).
fn project() -> Project {
    let mut p = Project::default();
    p.output.width = 64;
    p.output.height = 36;
    p.output.fps = 30;
    let id = p.alloc_layer_id();
    let script = ScriptContent {
        path: "s.lua".into(),
        ..Default::default()
    };
    p.layers
        .push(Layer::new(id, "script", 1, Content::Script(script)));
    p
}

fn pipeline(gpu: &Gpu) -> FramePipeline {
    let options = Options {
        jit_off: true,
        cancel: Some(Arc::default()),
    };
    FramePipeline::new(gpu.device.clone(), gpu.queue.clone())
        .with_scripts(Duration::from_secs(5), options)
}

fn render(gpu: &Gpu, pipeline: &mut FramePipeline, scene: &Scene, n: u64) -> Frame {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let output = pipeline.draw(&mut encoder, scene, n, PreviewScale::Full);
    gpu.queue.submit([encoder.finish()]);
    readback::read_texture(&gpu.device, &gpu.queue, output).expect("readback")
}

/// Renders frames `0..=last` of a script, stepping and drawing each, and
/// returns the last.
fn run(source: &str, last: u64) -> Frame {
    let gpu = gpu();
    let p = project();
    let media = ScriptFile::new(source);
    let scene = Scene {
        project: &p,
        end: 10.0,
        media: &media,
        audio: &SILENT,
    };
    let mut pipeline = pipeline(&gpu);
    let mut frame = None;
    for n in 0..=last {
        pipeline.step(&scene, n);
        frame = Some(render(&gpu, &mut pipeline, &scene, n));
    }
    let problems = pipeline.script_problems(&p);
    assert!(problems.is_empty(), "{problems:?}");
    frame.expect("at least one frame")
}

fn px(f: &Frame, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * f.width + x) * 4) as usize;
    f.pixels[i..i + 4].try_into().unwrap()
}

#[test]
fn a_circle_at_the_origin_is_centered_in_both_origins() {
    let center = run(
        "meta = { origin = 'center' }\nfunction draw() circfill(0, 0, 300, '#ff0000') end",
        0,
    );
    let topleft = run(
        "meta = { origin = 'topleft' }\nfunction draw() circfill(W / 2, H / 2, 300, '#ff0000') end",
        0,
    );
    assert_eq!(hash_bytes(&center.pixels), hash_bytes(&topleft.pixels));
    // A radius of 10 pixels around the canvas center, (32, 18).
    assert_eq!(px(&center, 32, 18)[0], 255);
    assert_eq!(px(&center, 1, 1)[0], 0);
    for i in 0..14 {
        assert_eq!(px(&center, 31 - i, 17), px(&center, 32 + i, 17), "row {i}");
        assert_eq!(
            px(&center, 31, 17 - i),
            px(&center, 31, 18 + i),
            "column {i}"
        );
    }
    // The edge is anti-aliased: some pixel is partly covered.
    let row: Vec<u8> = (0..64).map(|x| px(&center, x, 18)[0]).collect();
    assert!(row.iter().any(|v| *v > 0 && *v < 255), "{row:?}");
}

#[test]
fn lines_rects_and_polygons_draw() {
    let f = run(
        "meta = { origin = 'center' }\n\
         function draw()\n\
           polyfill({-900, -500, 900, -500, 0, 500}, '#00ff00')\n\
           stroke(60) line(-960, 400, 960, 400, '#0000ff')\n\
           rect(-600, -300, 600, 300, '#ff0000')\n\
         end",
        0,
    );
    assert_eq!(px(&f, 32, 10), [0, 255, 0, 255], "inside the triangle");
    assert_eq!(
        px(&f, 2, 33),
        [0, 0, 0, 255],
        "outside the triangle, below the line"
    );
    assert_eq!(px(&f, 5, 31)[2], 255, "on the line (y = 400 is row 31.3)");
    // The rectangle outline: x = −600 is pixel 12, the inside stays green.
    assert!(px(&f, 12, 18)[0] > 200, "{:?}", px(&f, 12, 18));
    assert_eq!(px(&f, 32, 18), [0, 255, 0, 255]);
}

#[test]
fn a_rect_from_the_top_left_to_w_h_minus_one_outlines_the_canvas() {
    // The default origin is the top-left. One pixel is 30 units, so a
    // stroke of 30 covers exactly the canvas's edge pixels.
    let f = run(
        "function draw() stroke(30) rect(0, 0, W - 1, H - 1, '#ff0000') end",
        0,
    );
    for (x, y) in [(0, 0), (63, 0), (0, 35), (63, 35), (32, 0), (0, 18)] {
        assert_eq!(px(&f, x, y), [255, 0, 0, 255], "edge ({x}, {y})");
    }
    for (x, y) in [
        (1, 1),
        (62, 1),
        (1, 34),
        (62, 34),
        (32, 1),
        (1, 18),
        (32, 18),
    ] {
        assert_eq!(px(&f, x, y)[0], 0, "inside ({x}, {y})");
    }
}

#[test]
fn a_line_thinner_than_a_pixel_shows_wherever_it_falls() {
    // 10 units is a third of a pixel. Wherever it lands against the GPU's
    // 2×2 pixel blocks, some of the column is covered (one sample per pixel
    // overcounts a sliver, so not exactly a third).
    for y in (300..360).step_by(5) {
        let f = run(&format!("function draw() boxfill(0, {y}, W, 10) end"), 0);
        let linear: f64 = (0..36)
            .map(|row| (f64::from(px(&f, 32, row)[0]) / 255.0).powf(2.2))
            .sum();
        assert!((0.15..0.9).contains(&linear), "y = {y}: {linear}");
    }
}

#[test]
fn add_blending_brightens_overlaps() {
    let body = |mode: &str| {
        format!(
            "meta = {{ origin = 'center' }}\nfunction draw() blend('{mode}') circfill(0, 0, 300, '#800000') circfill(0, 0, 300, '#800000') end"
        )
    };
    let normal = px(&run(&body("normal"), 0), 32, 18)[0];
    let add = px(&run(&body("add"), 0), 32, 18)[0];
    let screen = px(&run(&body("screen"), 0), 32, 18)[0];
    assert_eq!(normal, 128);
    assert!(add > screen && screen > normal, "{add} {screen} {normal}");
}

/// A white dot that moves right 10 pixels a frame, over a canvas that fades
/// by half each frame.
const TRAIL: &str = "meta = { origin = 'center', persist = true }\n\
    function draw() fade(0.5) circfill(-600 + frame * 300, 0, 60, '#ffffff') end";

#[test]
fn persist_keeps_the_canvas_and_fade_dims_it() {
    let f = run(TRAIL, 2);
    // Frame 2's dot at x = 0 (pixel 32), frame 1's at pixel 22, frame 0's
    // at pixel 12, each half as bright in linear light.
    let [now, before, first] = [32, 22, 12].map(|x| px(&f, x, 18)[0]);
    assert_eq!(now, 255);
    assert!((100..200).contains(&before), "{before}");
    assert!(first > 0 && first < before, "{first}");

    let plain = run(&TRAIL.replace("persist = true", "persist = false"), 2);
    assert_eq!(px(&plain, 32, 18)[0], 255);
    assert_eq!(px(&plain, 22, 18)[0], 0, "no trail without persist");
}

#[test]
fn drawing_a_frame_again_replaces_it_on_a_persisted_canvas() {
    let gpu = gpu();
    let p = project();
    let media = ScriptFile::new(TRAIL);
    let scene = Scene {
        project: &p,
        end: 10.0,
        media: &media,
        audio: &SILENT,
    };
    let mut pipeline = pipeline(&gpu);
    let mut last = None;
    for n in 0..=2 {
        pipeline.step(&scene, n);
        last = Some(render(&gpu, &mut pipeline, &scene, n));
    }
    let last = last.unwrap();
    // Rendering again without a new draw shows the same canvas.
    assert_eq!(render(&gpu, &mut pipeline, &scene, 2).pixels, last.pixels);
    // A hot reload that makes the dot red draws frame 2 again: it replaces
    // frame 2's drawing instead of fading the canvas a second time.
    media.save(&TRAIL.replace("#ffffff", "#ff0000"));
    pipeline.settle(&scene);
    let again = render(&gpu, &mut pipeline, &scene, 2);
    assert_eq!(px(&again, 32, 18), [255, 0, 0, 255], "redrawn");
    for x in [12, 22] {
        assert_eq!(px(&again, x, 18), px(&last, x, 18), "trail at {x}");
    }
    // A reset starts from a clear canvas.
    pipeline.reset();
    pipeline.step(&scene, 2);
    let fresh = render(&gpu, &mut pipeline, &scene, 2);
    assert_eq!(px(&fresh, 32, 18)[0], 255);
    assert_eq!(px(&fresh, 22, 18)[0], 0, "the trail is gone");
}

#[test]
fn rendering_is_deterministic() {
    let source = "meta = { origin = 'center' }\n\
      function draw()\n\
        for i = 1, 200 do\n\
          local a = i * 0.7\n\
          blend(i % 3 == 0 and 'add' or 'normal')\n\
          circ(math.cos(a) * i * 4, math.sin(a) * i * 2, 20 + i, hsv(i / 200, 1, 1, 0.5))\n\
        end\n\
      end";
    let a = run(source, 1);
    let b = run(source, 1);
    assert_eq!(hash_bytes(&a.pixels), hash_bytes(&b.pixels));
}
