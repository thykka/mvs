//! The frame pipeline's protocol: reset, step and draw. Preview and export
//! both drive it, so these tests pin what both rely on
//! (`features/preview-playback.md` → Equivalence).

mod common;

use std::sync::Arc;

use common::gpu;
use mvs_audio::data::AudioData;
use mvs_core::determinism::hash_bytes;
use mvs_core::modulation::{Lfo, Modulator, Random, Slew, Source};
use mvs_core::project::{Content, Layer, LayerId, Project, TextContent};
use mvs_core::time::Timing;
use mvs_render::gpu::Gpu;
use mvs_render::image_layer::ImageTexture;
use mvs_render::readback;
use mvs_render::{FramePipeline, MediaSource, PreviewScale, Scene};

/// No audio. A static, so scenes can borrow it.
static SILENT: AudioData = AudioData {
    track: None,
    decoded: None,
};

struct NoMedia;

impl MediaSource for NoMedia {
    fn image(&self, _: &str) -> Option<Arc<ImageTexture>> {
        None
    }
    fn font(&self, _: &str) -> Option<Arc<Vec<u8>>> {
        None
    }
}

/// A tiny project whose text fades in over its first second, so frames
/// differ.
fn project() -> Project {
    let mut p = Project::default();
    p.output.width = 64;
    p.output.height = 36;
    p.output.fps = 30;
    let mut layer = Layer::new(
        LayerId(1),
        "text",
        1,
        Content::Text(TextContent {
            text: "Hi".into(),
            ..TextContent::default()
        }),
    );
    layer.timing = Timing {
        fade_in: 1.0,
        ..Timing::default()
    };
    p.layers.push(layer);
    p.next_layer_id = 2;
    p
}

fn scene(p: &Project) -> Scene<'_> {
    Scene {
        project: p,
        end: 2.0,
        media: &NoMedia,
        audio: &SILENT,
    }
}

fn draw_hash(gpu: &Gpu, pipeline: &mut FramePipeline, scene: &Scene, frame: u64) -> u64 {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let output = pipeline.draw(&mut encoder, scene, frame, PreviewScale::Full);
    gpu.queue.submit([encoder.finish()]);
    let f = readback::read_texture(&gpu.device, &gpu.queue, output).expect("readback");
    hash_bytes(&f.pixels)
}

#[test]
fn steps_and_resets_track_the_simulated_frame() {
    let gpu = gpu();
    let p = project();
    let scene = scene(&p);
    let mut pipeline = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    assert_eq!(pipeline.simulated(), None);
    pipeline.step(&scene, 4);
    pipeline.step(&scene, 5);
    assert_eq!(pipeline.simulated(), Some(5));
    draw_hash(&gpu, &mut pipeline, &scene, 5);
    assert_eq!(pipeline.simulated(), Some(5), "drawing doesn't step");
    pipeline.reset();
    assert_eq!(pipeline.simulated(), None);
}

#[test]
fn drawing_only_some_frames_matches_drawing_every_frame() {
    // Export draws every frame; the preview steps every frame but draws only
    // some. Drawing must not change what later frames look like.
    let gpu = gpu();
    let p = project();
    let scene = scene(&p);
    let mut export = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    let mut every = Vec::new();
    for n in 0..20 {
        export.step(&scene, n);
        every.push(draw_hash(&gpu, &mut export, &scene, n));
    }
    assert_ne!(every[0], every[19], "the fade animates");

    let mut preview = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    for n in 0..20 {
        preview.step(&scene, n);
        if n % 7 == 6 {
            assert_eq!(draw_hash(&gpu, &mut preview, &scene, n), every[n as usize]);
        }
    }
}

/// [`project`] with its text swinging (an LFO on rotation) and its scale
/// drifting through a slew whose warm-up covers the whole test.
fn modulated() -> Project {
    let mut p = project();
    let layer = &mut p.layers[0];
    layer.modulation.insert(
        "compositing.transform.rotation".into(),
        Modulator::new(Source::Lfo(Lfo::default()), 25.0),
    );
    let mut drift = Modulator::new(
        Source::Random(Random {
            rate: 0.5,
            seed: 3,
            smooth: false,
        }),
        0.4,
    );
    drift.slew = Slew {
        attack: 0.3,
        release: 0.3,
    };
    layer
        .modulation
        .insert("compositing.transform.scale_x".into(), drift);
    p
}

#[test]
fn modulation_moves_frames_and_a_seek_matches_a_straight_run() {
    let gpu = gpu();
    let still = project();
    let p = modulated();
    let scene = scene(&p);
    let mut straight = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    let mut frames = Vec::new();
    for n in 0..40 {
        straight.step(&scene, n);
        frames.push(draw_hash(&gpu, &mut straight, &scene, n));
    }
    let mut plain = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    let plain_scene = self::scene(&still);
    plain.step(&plain_scene, 35);
    assert_ne!(
        draw_hash(&gpu, &mut plain, &plain_scene, 35),
        frames[35],
        "modulation changes the frame"
    );
    // A seek: reset, then one step. The slew's warm-up (1.5 s) reaches back
    // to frame 0, so the frame matches exactly.
    let mut seeked = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    seeked.step(&scene, 3);
    seeked.reset();
    seeked.step(&scene, 35);
    assert_eq!(draw_hash(&gpu, &mut seeked, &scene, 35), frames[35]);
}

/// One script file, for the script layer below.
struct ScriptFile(Arc<str>);

impl MediaSource for ScriptFile {
    fn image(&self, _: &str) -> Option<Arc<ImageTexture>> {
        None
    }
    fn font(&self, _: &str) -> Option<Arc<Vec<u8>>> {
        None
    }
    fn script(&self, _: &str) -> Option<Arc<str>> {
        Some(self.0.clone())
    }
}

/// `keyframes.md` → Script layers: a keyed `enabled` only skips drawing,
/// so the script comes back mid-animation; keyed params reach `params`
/// with the declared range, and a mismatched type is ignored.
#[test]
fn a_script_hidden_by_keys_keeps_updating_and_sees_keyed_params() {
    use mvs_core::modulation::{Ease, Key, KeyValue};
    let gpu = gpu();
    let mut p = project();
    let id = p.alloc_layer_id();
    let mut layer = Layer::new(
        id,
        "count",
        5,
        Content::Script(mvs_core::project::ScriptContent {
            path: "count.lua".into(),
            ..Default::default()
        }),
    );
    // Stored off, keyed off between beats 1 and 2 (frames 15 to 29 at
    // 120 bpm and 30 fps), on otherwise.
    layer.enabled = false;
    let key = |beat, value, ease| Key { beat, value, ease };
    layer.keyframes.insert(
        "enabled".into(),
        vec![
            key(0.0, KeyValue::Bool(true), Ease::Hold),
            key(1.0, KeyValue::Bool(false), Ease::Hold),
            key(2.0, KeyValue::Bool(true), Ease::Hold),
        ],
    );
    layer.keyframes.insert(
        "content.params.speed".into(),
        vec![
            key(0.0, KeyValue::Number(0.0), Ease::LINEAR),
            key(2.0, KeyValue::Number(30.0), Ease::LINEAR),
        ],
    );
    layer.keyframes.insert(
        "content.params.tint".into(),
        vec![key(0.0, KeyValue::Number(3.0), Ease::Hold)],
    );
    p.layers.push(layer);
    let media = ScriptFile(
        "params = { speed = {1, min = 0, max = 20}, tint = {\"#ff0000\"} }\n\
         function init() n = 0 end\n\
         function update() n = n + 1 end\n\
         function draw() print(n .. ' ' .. params.speed .. ' ' .. params.tint) end"
            .into(),
    );
    let scene = Scene {
        project: &p,
        end: 30.0,
        media: &media,
        audio: &SILENT,
    };
    let mut pipeline = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    let last = |pipeline: &mut FramePipeline, n| {
        pipeline.step(&scene, n);
        draw_hash(&gpu, pipeline, &scene, n);
        pipeline.script_view(id).unwrap().log.back().cloned()
    };
    for n in 0..15 {
        last(&mut pipeline, n);
    }
    // Speed is keyed up a unit per frame, and clamped to its max of 20 at
    // frame 30; the tint's number keys don't fit a color param: ignored.
    assert_eq!(last(&mut pipeline, 14).as_deref(), Some("15 14 #ff0000"));
    for n in 15..30 {
        assert_eq!(
            last(&mut pipeline, n).as_deref(),
            Some("15 14 #ff0000"),
            "hidden"
        );
    }
    assert_eq!(
        last(&mut pipeline, 30).as_deref(),
        Some("31 20 #ff0000"),
        "back, as if it had run all along"
    );
}

#[test]
fn a_resimulating_script_seeked_through_the_pipeline_matches_a_straight_run() {
    // Guardrail #16, script half, through the pipeline's own protocol:
    // reset, one step, then `settle` each tick until resimulation is done.
    // Modulation warm-up matches only within ε this far in, so the
    // project has none: the frame must match exactly.
    let gpu = gpu();
    let mut p = project();
    let script = mvs_core::project::ScriptContent {
        path: "walk.lua".into(),
        seek: mvs_core::project::SeekChoice::Resimulate,
        ..Default::default()
    };
    let id = p.alloc_layer_id();
    p.layers
        .push(Layer::new(id, "walk", 5, Content::Script(script)));
    let media = ScriptFile(
        "function init() x = 0 end\n\
         function update() x = x + math.random() - 0.5 end\n\
         function draw() print(string.format('%.12f', x)) end"
            .into(),
    );
    let scene = Scene {
        project: &p,
        end: 30.0,
        media: &media,
        audio: &SILENT,
    };
    let target = 600;
    let mut straight = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    for n in 0..=target {
        straight.step(&scene, n);
    }
    let frame = draw_hash(&gpu, &mut straight, &scene, target);
    let state = straight.script_view(id).unwrap().log.back().cloned();
    assert!(state.is_some());

    let mut seeked = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    seeked.step(&scene, 3);
    seeked.reset();
    seeked.step(&scene, target);
    let mut ticks = 0;
    while seeked.resimulating().is_some() {
        seeked.settle(&scene);
        ticks += 1;
    }
    assert!(ticks > 0, "resimulated in chunks");
    assert_eq!(draw_hash(&gpu, &mut seeked, &scene, target), frame);
    assert_eq!(seeked.script_view(id).unwrap().log.back().cloned(), state);
}
