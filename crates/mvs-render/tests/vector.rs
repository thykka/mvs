//! Vector-mode script layers through the frame pipeline, on the GPU
//! (`features/script-drawing.md` → The buffer, Vector mode): coordinates in
//! buffer pixels, both origins, `rect` covering its corners, thin shapes,
//! the buffer's size, fit, filter and preview scale, blending,
//! `meta.persist` with `fade`, images (`load_image`, `image`, sprites
//! and their hot reload) and text. Pixel mode draws through the same
//! buffer: its tests are at the end.

mod common;

use std::path::{Path, PathBuf};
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

/// One script file, whose text a test can change (a hot reload), and
/// optionally its folder.
#[derive(Default)]
struct ScriptFile(Mutex<Option<Arc<str>>>, Option<PathBuf>);

impl ScriptFile {
    fn new(source: &str) -> Self {
        Self(Mutex::new(Some(source.into())), None)
    }

    fn in_dir(source: &str, dir: &Path) -> Self {
        Self(Mutex::new(Some(source.into())), Some(dir.to_path_buf()))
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
    fn script_dir(&self, _: &str) -> Option<PathBuf> {
        self.1.clone()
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
        ..Options::default()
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
        rotate(0.3) text('Same ÅÄÖ', -20, -8, '#ffffff80')\n\
      end";
    let a = run(source, 1);
    let b = run(source, 1);
    assert_eq!(hash_bytes(&a.pixels), hash_bytes(&b.pixels));
}

/// A fresh folder holding `a.png`: 4×2 pixels, the left half red and the
/// right half blue.
fn image_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mvs-vector-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    save_png(&dir.join("a.png"), [255, 0, 0, 255], [0, 0, 255, 255]);
    dir
}

/// A 4×2 PNG, `left` in the left half and `right` in the right.
fn save_png(path: &Path, left: [u8; 4], right: [u8; 4]) {
    let img = image::RgbaImage::from_fn(4, 2, |x, _| image::Rgba(if x < 2 { left } else { right }));
    img.save(path).unwrap();
}

fn is(p: [u8; 4], rgba: [u8; 4]) -> bool {
    p.iter().zip(rgba).all(|(a, b)| a.abs_diff(b) <= 2)
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
/// Nothing drawn: the output is composited over black.
const CLEAR: [u8; 4] = [0, 0, 0, 255];

#[test]
fn images_draw_at_their_pixels_and_sprites_crop() {
    let dir = image_dir("pixels");
    let source = "meta = { filter = 'nearest' }\n\
        local img = load_image('a.png')\n\
        local spr = img:sprite(2, 0, 2, 2)\n\
        function draw()\n\
          image(img, 10, 5)\n\
          image(spr, 30, 5)\n\
          image(img, 40, 20, 8, 4)\n\
          image(img, 24, 20, -4, 2)\n\
        end";
    let gpu = gpu();
    let media = ScriptFile::in_dir(source, &dir);
    let p = project();
    let scene = Scene {
        project: &p,
        end: 10.0,
        media: &media,
        audio: &SILENT,
    };
    let mut pipeline = pipeline(&gpu);
    pipeline.step(&scene, 0);
    let f = render(&gpu, &mut pipeline, &scene, 0);
    assert!(
        pipeline.script_problems(&p).is_empty(),
        "{:?}",
        pipeline.script_problems(&p)
    );
    // At its size: 4×2 pixels from (10, 5).
    for (x, y, want) in [
        (9, 5, CLEAR),
        (10, 5, RED),
        (11, 6, RED),
        (12, 5, BLUE),
        (13, 6, BLUE),
        (14, 5, CLEAR),
        (10, 7, CLEAR),
        // The sprite: the blue half alone.
        (29, 5, CLEAR),
        (30, 5, BLUE),
        (31, 6, BLUE),
        (32, 5, CLEAR),
        // Stretched to 8×4: 2×2 blocks.
        (40, 20, RED),
        (43, 23, RED),
        (44, 20, BLUE),
        (47, 23, BLUE),
        (48, 20, CLEAR),
        // A negative width flips it, drawn from x = 20 to 24.
        (20, 20, BLUE),
        (23, 21, RED),
        (24, 20, CLEAR),
    ] {
        assert!(is(px(&f, x, y), want), "({x}, {y}): {:?}", px(&f, x, y));
    }
    assert_eq!(
        pipeline.script_assets().into_iter().collect::<Vec<_>>(),
        [dir.join("a.png")]
    );

    // Saving the image reloads the script, which reads the new file.
    save_png(&dir.join("a.png"), [0, 255, 0, 255], [0, 255, 0, 255]);
    pipeline.script_assets_changed(&[dir.join("a.png")]);
    pipeline.step(&scene, 0);
    let f = render(&gpu, &mut pipeline, &scene, 0);
    assert!(is(px(&f, 10, 5), [0, 255, 0, 255]), "{:?}", px(&f, 10, 5));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn images_follow_the_transform_and_blend() {
    let dir = image_dir("transform");
    let source = "local img = load_image('a.png')\n\
        function draw()\n\
          cls('#ff0000')\n\
          translate(20, 10) scale(2) rotate(math.pi / 2)\n\
          blend('add')\n\
          image(img, 0, 0)\n\
        end";
    let gpu = gpu();
    let media = ScriptFile::in_dir(source, &dir);
    let p = project();
    let scene = Scene {
        project: &p,
        end: 10.0,
        media: &media,
        audio: &SILENT,
    };
    let mut pipeline = pipeline(&gpu);
    pipeline.step(&scene, 0);
    let f = render(&gpu, &mut pipeline, &scene, 0);
    assert!(
        pipeline.script_problems(&p).is_empty(),
        "{:?}",
        pipeline.script_problems(&p)
    );
    // A quarter turn clockwise then doubled: image x runs down from (20, 10)
    // and image y runs left, so the image covers x 16..20, y 10..18. Its red
    // half (y 10..14) adds to the red background; its blue half becomes
    // magenta.
    assert!(is(px(&f, 18, 12), RED), "{:?}", px(&f, 18, 12));
    assert!(
        is(px(&f, 18, 16), [255, 0, 255, 255]),
        "{:?}",
        px(&f, 18, 16)
    );
    assert!(is(px(&f, 22, 16), RED), "{:?}", px(&f, 22, 16));
    let _ = std::fs::remove_dir_all(dir);
}

/// The bounding box of pixels whose channel `c` is above `min`:
/// `x0, y0, x1, y1`, inclusive.
fn ink(f: &Frame, c: usize, min: u8) -> Option<[u32; 4]> {
    let mut b: Option<[u32; 4]> = None;
    for y in 0..f.height {
        for x in 0..f.width {
            if px(f, x, y)[c] > min {
                let [x0, y0, x1, y1] = b.unwrap_or([x, y, x, y]);
                b = Some([x0.min(x), y0.min(y), x1.max(x), y1.max(y)]);
            }
        }
    }
    b
}

#[test]
fn text_draws_inside_its_box_at_any_preview_scale() {
    // `text` returns its box; a blue outline drawn around it must hold the
    // red ink.
    let source = "function draw()\n\
          local w, h = text('Hi', 6, 4, '#ff0000')\n\
          rect(5, 3, 6 + w, 4 + h, '#0000ff')\n\
        end";
    let f = run(source, 0);
    let [x0, y0, x1, y1] = ink(&f, 0, 40).expect("ink");
    let [bx0, by0, bx1, by1] = ink(&f, 2, 40).expect("box");
    assert!(
        bx0 < x0 && by0 < y0 && x1 < bx1 && y1 < by1,
        "{:?} in {:?}",
        [x0, y0, x1, y1],
        [bx0, by0, bx1, by1]
    );
    // "Hi" at 16 pixels: about 12 pixels of cap height, 19.2 of line.
    assert!((10..=13).contains(&(y1 - y0 + 1)), "{y0}..{y1}");
    assert_eq!((bx0, by0), (5, 3));
    assert!((23..=24).contains(&by1), "19.2 tall from 4: {by1}");
    // Crisp: snapped glyphs have fully covered pixels.
    assert!(f.pixels.chunks(4).any(|p| p == [255, 0, 0, 255]));

    // A Half preview draws the same layout at half the size.
    let half = run_on(&project(), PreviewScale::Half, source, 0);
    let [hx0, hy0, hx1, hy1] = ink(&half, 0, 40).expect("ink");
    for (full, half) in [(x0, hx0), (y0, hy0), (x1, hx1), (y1, hy1)] {
        assert!(
            (full as i64 / 2 - half as i64).abs() <= 1,
            "{full} vs {half}"
        );
    }
}

#[test]
fn fonts_and_scale_change_the_text() {
    let dir = image_dir("fonts");
    std::fs::write(dir.join("f.ttf"), mvs_script::fonts::INTER).unwrap();
    let source = "local fnt = load_font('f.ttf', {weight = 900})\n\
        function draw()\n\
          text('I', 2, 0, '#ff0000')\n\
          font(fnt, 16)\n\
          text('I', 12, 0, '#00ff00')\n\
          translate(30, 0) scale(2)\n\
          font(nil, 8)\n\
          text('I', 0, 0, '#0000ff')\n\
        end";
    let gpu = gpu();
    let media = ScriptFile::in_dir(source, &dir);
    let p = project();
    let scene = Scene {
        project: &p,
        end: 10.0,
        media: &media,
        audio: &SILENT,
    };
    let mut pipeline = pipeline(&gpu);
    pipeline.step(&scene, 0);
    let f = render(&gpu, &mut pipeline, &scene, 0);
    let problems = pipeline.script_problems(&p);
    assert!(problems.is_empty(), "{problems:?}");
    let area = |c: usize| f.pixels.chunks(4).map(|p| u32::from(p[c])).sum::<u32>();
    let (regular, black, scaled) = (area(0), area(1), area(2));
    assert!(
        black > regular * 3 / 2,
        "weight 900 from the file: {regular} {black}"
    );
    // 8 pixels scaled 2× is about as large as 16; rasterized at 8 and
    // scaled up, it's softer by a pixel or so.
    let [_, y0, _, y1] = ink(&f, 2, 40).expect("ink");
    let [_, r0, _, r1] = ink(&f, 0, 40).expect("ink");
    assert!(
        ((y1 - y0) as i64 - (r1 - r0) as i64).abs() <= 2,
        "{y0}..{y1} vs {r0}..{r1}"
    );
    assert!(scaled > regular / 2);
    let _ = std::fs::remove_dir_all(dir);
}

// Pixel mode (`features/script-drawing.md` → Pixel mode).

#[test]
fn pixel_mode_coordinates_are_output_pixels_and_crisp() {
    let f = run(
        "meta = { mode = 'pixel' }\n\
         function draw() cls() pset(0, 0, '#00ffff') pset(63, 35, '#00ffff') \
         rect(0, 0, W - 1, H - 1, '#ff0000') circfill(32, 18, 8, '#ffffff') end",
        0,
    );
    assert_eq!(px(&f, 0, 0), [255, 0, 0, 255]);
    assert_eq!(px(&f, 63, 35), [255, 0, 0, 255]);
    assert_eq!(lit(&f, 0, 0).len(), 64);
    assert_eq!(lit(&f, 1, 0), [0, 63]);
    // No anti-aliasing: every pixel of the circle is fully covered or not.
    for y in 9..28 {
        for x in 23..42 {
            let v = px(&f, x, y)[1];
            assert!(v == 0 || v == 255, "({x}, {y}) {v}");
        }
    }
    assert_eq!(px(&f, 32, 18), [255, 255, 255, 255]);
    // The same calls in vector mode are smooth.
    let v = run("function draw() circfill(32, 18, 8) end", 0);
    let row: Vec<u8> = (0..64).map(|x| px(&v, x, 18)[0]).collect();
    assert!(row.iter().any(|v| *v > 0 && *v < 255), "{row:?}");
}

#[test]
fn a_small_pixel_buffer_shows_as_nearest_blocks_at_any_preview_scale() {
    // 16×9 on 64×36: each buffer pixel is a 4×4 block.
    let source = "meta = { mode = 'pixel', resolution = {16, 9} }\n\
                  function draw() pset(1, 1, '#ffffff') end";
    let f = run(source, 0);
    for (x, y) in [(4, 4), (7, 4), (4, 7), (7, 7)] {
        assert_eq!(px(&f, x, y), [255, 255, 255, 255], "({x}, {y})");
    }
    for (x, y) in [(3, 4), (8, 4), (4, 3), (4, 8)] {
        assert_eq!(px(&f, x, y)[0], 0, "({x}, {y})");
    }
    // Half preview: the same block, at half the size.
    let half = run_on(&project(), PreviewScale::Half, source, 0);
    assert_eq!(px(&half, 2, 2), [255, 255, 255, 255]);
    assert_eq!(px(&half, 3, 3), [255, 255, 255, 255]);
    assert_eq!(px(&half, 1, 2)[0], 0);
    assert_eq!(px(&half, 4, 2)[0], 0);
}

#[test]
fn the_pixel_buffer_persists_and_the_palette_swaps() {
    // Never cleared: every frame's pixel stays.
    let f = run(
        "meta = { mode = 'pixel' }\nfunction draw() pset(frame * 2, 3, '#ff0000') end",
        3,
    );
    assert_eq!(lit(&f, 3, 0), [0, 2, 4, 6]);
    let f = run(
        "meta = { mode = 'pixel', palette = true }\n\
         function draw() if frame == 0 then cls(1) end pal(1, frame == 2 and '#00ff00' or '#0000ff') end",
        2,
    );
    assert_eq!(px(&f, 10, 10), [0, 255, 0, 255]);
    assert_eq!(px(&f, 63, 35), [0, 255, 0, 255]);
}

#[test]
fn pixel_rendering_is_deterministic() {
    let source = "meta = { mode = 'pixel', resolution = {32, 18}, origin = 'center' }\n\
      function draw()\n\
        for i = 1, 60 do\n\
          local a = i * 0.7 + frame\n\
          circ(math.cos(a) * i * 0.3, math.sin(a) * i * 0.2, i % 5, hsv(i / 60, 1, 1))\n\
        end\n\
        line(-16, -9, 15, 8) text('Hi', -10, -6, '#ffffff')\n\
      end";
    let a = run(source, 2);
    let b = run(source, 2);
    assert_eq!(hash_bytes(&a.pixels), hash_bytes(&b.pixels));
}
