//! Vector-mode script layers through the frame pipeline, on the GPU
//! (`features/script-drawing.md` → The buffer, Vector mode): coordinates in
//! buffer pixels, both origins, `rect` covering its corners, thin shapes,
//! the buffer's size, fit, filter and preview scale, blending, and
//! `meta.persist` with `fade`.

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

/// 64×36 pixels, so with `meta.resolution` unset a script draws in those
/// pixels.
fn project() -> Project {
    sized(64, 36)
}

fn sized(width: u32, height: u32) -> Project {
    let mut p = Project::default();
    p.output.width = width;
    p.output.height = height;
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

fn render_at(
    gpu: &Gpu,
    pipeline: &mut FramePipeline,
    scene: &Scene,
    n: u64,
    scale: PreviewScale,
) -> Frame {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let output = pipeline.draw(&mut encoder, scene, n, scale);
    gpu.queue.submit([encoder.finish()]);
    readback::read_texture(&gpu.device, &gpu.queue, output).expect("readback")
}

fn render(gpu: &Gpu, pipeline: &mut FramePipeline, scene: &Scene, n: u64) -> Frame {
    render_at(gpu, pipeline, scene, n, PreviewScale::Full)
}

/// Renders frames `0..=last` of a script on `p` at `scale`, stepping and
/// drawing each, and returns the last.
fn run_on(p: &Project, scale: PreviewScale, source: &str, last: u64) -> Frame {
    let gpu = gpu();
    let media = ScriptFile::new(source);
    let scene = Scene {
        project: p,
        end: 10.0,
        media: &media,
        audio: &SILENT,
    };
    let mut pipeline = pipeline(&gpu);
    let mut frame = None;
    for n in 0..=last {
        pipeline.step(&scene, n);
        frame = Some(render_at(&gpu, &mut pipeline, &scene, n, scale));
    }
    let problems = pipeline.script_problems(p);
    assert!(problems.is_empty(), "{problems:?}");
    frame.expect("at least one frame")
}

/// [`run_on`] the 64×36 project at full scale.
fn run(source: &str, last: u64) -> Frame {
    run_on(&project(), PreviewScale::Full, source, last)
}

fn px(f: &Frame, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * f.width + x) * 4) as usize;
    f.pixels[i..i + 4].try_into().unwrap()
}

/// The `x`s in row `y` whose channel `c` is above zero.
fn lit(f: &Frame, y: u32, c: usize) -> Vec<u32> {
    (0..f.width).filter(|&x| px(f, x, y)[c] > 0).collect()
}

#[test]
fn a_circle_at_the_origin_is_centered_in_both_origins() {
    let center = run(
        "meta = { origin = 'center' }\nfunction draw() circfill(0, 0, 10, '#ff0000') end",
        0,
    );
    let topleft = run(
        "function draw() circfill(W / 2, H / 2, 10, '#ff0000') end",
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
fn coordinates_are_output_pixels_at_any_project_size() {
    // The case that drew nothing at 640×480 when coordinates were units.
    let f = run_on(
        &sized(640, 480),
        PreviewScale::Full,
        "function draw() boxfill(6, 11, 48, 1, '#00ffff') end",
        0,
    );
    assert_eq!(lit(&f, 11, 1), (6..54).collect::<Vec<_>>());
    assert_eq!(px(&f, 6, 11), [0, 255, 255, 255]);
    assert!(lit(&f, 10, 1).is_empty() && lit(&f, 12, 1).is_empty());
    let f = run_on(
        &sized(64, 64),
        PreviewScale::Full,
        "function draw() pset(0, 0, '#00ffff') pset(63, 63, '#00ffff') end",
        0,
    );
    assert_eq!(px(&f, 0, 0), [0, 255, 255, 255]);
    assert_eq!(px(&f, 63, 63), [0, 255, 255, 255]);
    assert_eq!(px(&f, 1, 0)[1], 0);
}

#[test]
fn lines_rects_and_polygons_draw() {
    let f = run(
        "function draw()\n\
           polyfill({2, 1, 62, 1, 32, 35}, '#00ff00')\n\
           stroke(2) line(0, 31, 64, 31, '#0000ff')\n\
           rect(20, 8, 44, 27, '#ff0000')\n\
         end",
        0,
    );
    assert_eq!(px(&f, 32, 12), [0, 255, 0, 255], "inside the triangle");
    assert_eq!(
        px(&f, 2, 34),
        [0, 0, 0, 255],
        "outside the triangle, below the line"
    );
    assert_eq!(px(&f, 5, 31)[2], 255, "on the line");
    // The outline's 2-pixel stroke is inside the box: columns 20 and 21.
    // Row 12 is inside the triangle from x = 13 on.
    assert_eq!(px(&f, 19, 12), [0, 255, 0, 255], "left of the outline");
    for x in [20, 21] {
        assert_eq!(px(&f, x, 12), [255, 0, 0, 255], "outline at {x}");
    }
    assert_eq!(px(&f, 22, 12), [0, 255, 0, 255], "inside the outline");
}

#[test]
fn a_rect_from_the_top_left_to_w_h_minus_one_outlines_the_canvas() {
    let f = run("function draw() rect(0, 0, W - 1, H - 1, '#ff0000') end", 0);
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
    // A third of a pixel tall, stepped by a sixth of a pixel past the GPU's
    // 2×2 pixel blocks: some of the column is always covered (one sample per
    // pixel overcounts a sliver, so not exactly a third).
    for step in 0..12 {
        let y = 60 + step;
        let f = run(
            &format!("function draw() scale(1, 1 / 6) boxfill(0, {y}, W, 2) end"),
            0,
        );
        let linear: f64 = (0..36)
            .map(|row| (f64::from(px(&f, 32, row)[0]) / 255.0).powf(2.2))
            .sum();
        assert!((0.15..0.9).contains(&linear), "y = {y} / 6: {linear}");
    }
}

#[test]
fn a_smaller_buffer_is_stretched_by_default_and_nearest_keeps_blocks() {
    // A 32×18 buffer on 64×36: each buffer pixel is 2×2 output pixels.
    let nearest = run(
        "meta = { resolution = {32, 18}, filter = 'nearest' }\n\
         function draw() pset(1, 1, '#ffffff') rectfill(0, H - 1, W - 1, H - 1, '#ffffff') end",
        0,
    );
    for (x, y) in [(2, 2), (3, 2), (2, 3), (3, 3)] {
        assert_eq!(px(&nearest, x, y), [255, 255, 255, 255], "({x}, {y})");
    }
    for (x, y) in [(1, 2), (4, 2), (2, 1), (2, 4)] {
        assert_eq!(px(&nearest, x, y)[0], 0, "({x}, {y})");
    }
    // The bottom buffer row covers the bottom two output rows edge to edge.
    assert_eq!(lit(&nearest, 34, 0).len(), 64);
    assert_eq!(lit(&nearest, 35, 0).len(), 64);
    assert!(lit(&nearest, 33, 0).is_empty());

    // Smooth, the vector default, interpolates into the neighbors.
    let smooth = run(
        "meta = { resolution = {32, 18} }\nfunction draw() pset(8, 8, '#ffffff') end",
        0,
    );
    let (inside, beside) = (px(&smooth, 16, 16)[0], px(&smooth, 15, 16)[0]);
    assert!(inside > 0 && beside > 0, "{inside} {beside}");
    assert!(lit(&smooth, 16, 0).len() > 2, "{:?}", lit(&smooth, 16, 0));
}

#[test]
fn fit_places_the_buffer_like_an_image() {
    let filled = |fit: &str| {
        run(
            &format!(
                "meta = {{ resolution = {{18, 18}}, fit = '{fit}', filter = 'nearest' }}\n\
                 function draw() boxfill(0, 0, W, H, '#ffffff') end"
            ),
            0,
        )
    };
    // A square buffer on 64×36. Contain: 36×36, centered, at x 14..50.
    let contain = filled("contain");
    assert_eq!(lit(&contain, 18, 0), (14..50).collect::<Vec<_>>());
    assert_eq!(lit(&contain, 0, 0).len(), 36);
    // Cover and stretch both fill the whole canvas.
    for fit in ["cover", "stretch"] {
        let f = filled(fit);
        for y in [0, 18, 35] {
            assert_eq!(lit(&f, y, 0).len(), 64, "{fit}, row {y}");
        }
    }
    // Cover crops: the buffer's middle row lands on the canvas's middle,
    // scaled to 64 / 18 output pixels a row, so its top rows are cut off.
    let cover = run(
        "meta = { resolution = {18, 18}, fit = 'cover', filter = 'nearest' }\n\
         function draw() boxfill(0, 0, W, 1, '#ffffff') end",
        0,
    );
    assert!(
        (0..36).all(|y| lit(&cover, y, 0).is_empty()),
        "row 0 is cropped"
    );
}

#[test]
fn preview_scale_keeps_the_layout() {
    let source = "function draw() boxfill(6, 12, 8, 2, '#ffffff') end";
    let half = run_on(&project(), PreviewScale::Half, source, 0);
    assert_eq!((half.width, half.height), (32, 18));
    assert_eq!(lit(&half, 6, 0), (3..7).collect::<Vec<_>>());
    assert_eq!(px(&half, 3, 6), [255, 255, 255, 255]);
    assert!(lit(&half, 5, 0).is_empty() && lit(&half, 7, 0).is_empty());
    // An explicit resolution keeps its size: the buffer is shrunk to fit.
    let fixed = run_on(
        &project(),
        PreviewScale::Half,
        &("meta = { resolution = {64, 36}, filter = 'nearest' }\n".to_owned() + source),
        0,
    );
    assert_eq!(lit(&fixed, 6, 0), (3..7).collect::<Vec<_>>());
}

#[test]
fn a_larger_smooth_buffer_is_averaged_when_shrunk() {
    // At 4× the canvas, one lit column in every four (x = 0, 4, 8…).
    // Mipmaps average it to an even 25 % gray. Plain bilinear sampling would
    // read between columns 4n + 1 and 4n + 2, both dark, and show nothing.
    let f = run(
        "meta = { resolution = {256, 144} }\n\
         function draw() for x = 0, W - 1, 4 do boxfill(x, 0, 1, H, '#ffffff') end end",
        0,
    );
    // 25 % linear is sRGB 137.
    for (x, y) in [(5, 5), (20, 9), (40, 30), (63, 0)] {
        let v = px(&f, x, y)[0];
        assert!((115..160).contains(&v), "({x}, {y}): {v}");
    }
}

#[test]
fn add_blending_brightens_overlaps() {
    let body = |mode: &str| {
        format!(
            "function draw() blend('{mode}') circfill(W / 2, H / 2, 10, '#800000') \
             circfill(W / 2, H / 2, 10, '#800000') end"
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
const TRAIL: &str = "meta = { persist = true }\n\
    function draw() fade(0.5) circfill(12 + frame * 10, 18, 2, '#ffffff') end";

#[test]
fn persist_keeps_the_canvas_and_fade_dims_it() {
    let f = run(TRAIL, 2);
    // Frame 2's dot at x = 32, frame 1's at 22, frame 0's at 12, each half
    // as bright in linear light.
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
          circ(math.cos(a) * i * 0.15, math.sin(a) * i * 0.07, 0.7 + i / 30, hsv(i / 200, 1, 1, 0.5))\n\
        end\n\
      end";
    let a = run(source, 1);
    let b = run(source, 1);
    assert_eq!(hash_bytes(&a.pixels), hash_bytes(&b.pixels));
}
