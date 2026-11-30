//! Guardrail #5 at the export level (`features/export.md` → Guardrails): the
//! export render loop, with a hashing sink instead of ffmpeg, gives identical
//! frames on two runs, and a frame rendered from a fresh start matches the
//! same frame of a full run. Needs a GPU adapter (lavapipe in CI).

use std::collections::BTreeMap;
use std::sync::{Arc, MutexGuard};

use mvs_audio::analysis::{AnalysisParams, AnalysisTrack, FrameFeatures, SPECTRUM_BANDS};
use mvs_audio::data::AudioData;

use mvs_core::determinism::hash_bytes;
use mvs_core::modulation::{
    AudioFeature, Ease, Key, KeyValue, Lfo, Modulator, Random, Shape, Slew, Source,
};
use mvs_core::project::{
    BlendMode, Content, Fit, ImageContent, Layer, LayerId, Project, Shadow, TextContent,
};
use mvs_core::time::Timing;
use mvs_export::render::{FrameSink, LoadedMedia, render_frames};
use mvs_render::Scene;
use mvs_render::gpu::Gpu;
use mvs_render::image::ImageData;
use mvs_render::readback::Frame;

const FRAMES: u64 = 30;

/// The test process's one device ([`Gpu::shared_for_tests`]).
fn gpu() -> MutexGuard<'static, Gpu> {
    Gpu::shared_for_tests()
}

#[derive(Default)]
struct Hashes(Vec<(u64, u64)>);

impl FrameSink for Hashes {
    fn write(&mut self, frame: &Frame) -> Result<(), String> {
        assert_eq!((frame.width, frame.height), (160, 90));
        self.0.push((frame.tag, hash_bytes(&frame.pixels)));
        Ok(())
    }
}

fn gradient(w: u32, h: u32, tint: [u8; 3]) -> ImageData {
    let mut px = Vec::new();
    for y in 0..h {
        for x in 0..w {
            px.extend([
                (x * 255 / w) as u8 ^ tint[0],
                (y * 255 / h) as u8 ^ tint[1],
                tint[2],
                255,
            ]);
        }
    }
    ImageData::new([w, h], px).unwrap()
}

/// A stand-in analysis track: a kick every 8 frames, in every feature.
fn kicks() -> AudioData {
    let frames = (0..64)
        .map(|n| {
            let v = if n % 8 < 2 { 1.0 } else { 0.1 };
            FrameFeatures {
                spectrum: [v; SPECTRUM_BANDS],
                rms: v,
                bass: v,
                mid: v,
                treble: v,
            }
        })
        .collect();
    let track = AnalysisTrack {
        params: AnalysisParams::for_project(&project(), 64.0 / 30.0),
        frames,
    };
    AudioData {
        track: Some(Arc::new(track)),
        decoded: None,
    }
}

/// Two image layers: a blur-extended background whose dim follows the
/// audio, and a screen-blended layer that fades in over the 30 frames and
/// swings and drifts with an LFO and random; and a text layer with a shadow
/// that fades out. The slews warm up for longer than frame N, so a fresh
/// start at N is exact.
fn project() -> Project {
    let mut p = Project::default();
    p.output.width = 160;
    p.output.height = 90;
    p.output.fps = 30;
    p.padding.head = 0.0;
    p.padding.tail = 2.0;
    let image = |path: &str, fit| {
        Content::Image(ImageContent {
            path: path.into(),
            fit,
            ..ImageContent::default()
        })
    };
    let mut bg = Layer::new(LayerId(1), "bg", 1, image("bg.png", Fit::BlurExtend));
    let mut kick = Modulator::new(Source::Audio(AudioFeature::Bass), -0.5);
    kick.slew = Slew {
        attack: 0.02,
        release: 1.0,
    };
    bg.modulation.insert("content.dim".into(), kick);
    p.layers.push(bg);
    let mut top = Layer::new(LayerId(2), "top", 2, image("top.png", Fit::Contain));
    top.timing = Timing {
        fade_in: 1.0,
        ..Timing::default()
    };
    top.compositing.blend = BlendMode::Screen;
    top.compositing.transform.set_scale(0.6);
    top.compositing.transform.rotation = 15.0;
    let swing = Lfo {
        shape: Shape::Triangle,
        rate: 0.5,
        ..Lfo::default()
    };
    top.modulation.insert(
        "compositing.transform.rotation".into(),
        Modulator::new(Source::Lfo(swing), 20.0),
    );
    let mut drift = Modulator::new(
        Source::Random(Random {
            rate: 0.25,
            seed: 11,
            smooth: true,
        }),
        30.0,
    );
    drift.slew = Slew {
        attack: 0.5,
        release: 0.5,
    };
    top.modulation
        .insert("compositing.transform.x".into(), drift);
    // Keys (`keyframes.md`): an eased scale, the swing's amount keyed up,
    // the drift's rate keyed faster, and the layer hidden for a few frames.
    let key = |beat: f64, value, ease| Key { beat, value, ease };
    let num = KeyValue::Number;
    top.keyframes.insert(
        "compositing.transform.scale_x".into(),
        vec![
            key(
                0.0,
                num(0.4),
                Ease::try_from("cubic_in_out".to_string()).unwrap(),
            ),
            key(1.5, num(0.8), Ease::LINEAR),
        ],
    );
    top.keyframes.insert(
        "modulation.compositing.transform.rotation.amount".into(),
        vec![
            key(0.5, num(0.0), Ease::LINEAR),
            key(1.0, num(40.0), Ease::Hold),
        ],
    );
    top.keyframes.insert(
        "modulation.compositing.transform.x.source.rate".into(),
        vec![
            key(0.0, num(0.25), Ease::LINEAR),
            key(1.5, num(0.0625), Ease::LINEAR),
        ],
    );
    top.keyframes.insert(
        "enabled".into(),
        vec![
            key(0.4, KeyValue::Bool(false), Ease::Hold),
            key(0.6, KeyValue::Bool(true), Ease::Hold),
        ],
    );
    p.layers.push(top);
    let text = TextContent {
        text: "Title\nline two".into(),
        size: 220.0,
        shadow: Shadow {
            enabled: true,
            ..Shadow::default()
        },
        ..TextContent::default()
    };
    let mut title = Layer::new(LayerId(3), "title", 3, Content::Text(text));
    title.timing = Timing {
        out: Some(1.0),
        fade_out: 0.5,
        ..Timing::default()
    };
    title.compositing.transform.rotation = -5.0;
    title.keyframes.insert(
        "content.color".into(),
        vec![
            key(0.0, KeyValue::Color("#0050ff".into()), Ease::LINEAR),
            key(1.0, KeyValue::Color("#ffd000".into()), Ease::LINEAR),
        ],
    );
    p.layers.push(title);
    p.next_layer_id = 4;
    p
}

fn run(gpu: &Gpu, images: &LoadedMedia, frames: std::ops::Range<u64>) -> Vec<(u64, u64)> {
    let project = project();
    let audio = kicks();
    let scene = Scene {
        project: &project,
        end: project.duration(0.0),
        media: images,
        audio: &audio,
    };
    let mut sink = Hashes::default();
    let finished = render_frames(
        &gpu.device,
        &gpu.queue,
        &scene,
        frames,
        &mut sink,
        &mut |_| true,
    )
    .expect("render");
    assert!(finished);
    sink.0
}

#[test]
fn export_frames_are_deterministic() {
    let gpu = gpu();
    let data = BTreeMap::from([
        ("bg.png".to_string(), gradient(40, 30, [0, 0, 120])),
        ("top.png".to_string(), gradient(16, 16, [200, 40, 0])),
    ]);
    let images = LoadedMedia::from_data(&gpu.device, &gpu.queue, data);

    let a = run(&gpu, &images, 0..FRAMES);
    let b = run(&gpu, &images, 0..FRAMES);
    assert_eq!(a, b);
    let tags: Vec<u64> = a.iter().map(|(t, _)| *t).collect();
    assert_eq!(
        tags,
        (0..FRAMES).collect::<Vec<_>>(),
        "every frame, in order"
    );
    // The fade animates, so frames differ.
    assert_ne!(a[0].1, a[15].1);

    // Frame N from a fresh start matches frame N of the full run.
    let n = 17;
    assert_eq!(run(&gpu, &images, n..n + 1), vec![a[n as usize]]);
}

#[test]
fn cancel_stops_the_loop() {
    let gpu = gpu();
    let project = project();
    let images = LoadedMedia::default();
    let audio = kicks();
    let scene = Scene {
        project: &project,
        end: project.duration(0.0),
        media: &images,
        audio: &audio,
    };
    let mut sink = Hashes::default();
    let finished = render_frames(
        &gpu.device,
        &gpu.queue,
        &scene,
        0..FRAMES,
        &mut sink,
        &mut |written| written < 5,
    )
    .expect("render");
    assert!(!finished);
    assert!(sink.0.len() <= 6, "{}", sink.0.len());
}

#[test]
fn a_script_error_stops_the_export_with_its_layer_file_and_line() {
    let gpu = gpu();
    let mut project = project();
    let id = project.alloc_layer_id();
    let script = mvs_core::project::ScriptContent {
        path: "scripts/bad.lua".into(),
        ..Default::default()
    };
    project
        .layers
        .push(Layer::new(id, "bars", 1, Content::Script(script)));
    let mut media = LoadedMedia::default();
    media.insert_script(
        "scripts/bad.lua",
        "function update() if frame == 3 then error('no bars') end end",
    );
    let audio = kicks();
    let scene = Scene {
        project: &project,
        end: project.duration(0.0),
        media: &media,
        audio: &audio,
    };
    let mut sink = Hashes::default();
    let err = render_frames(
        &gpu.device,
        &gpu.queue,
        &scene,
        0..FRAMES,
        &mut sink,
        &mut |_| true,
    )
    .unwrap_err();
    assert!(
        err.starts_with("script error in layer \"bars\": scripts/bad.lua:1: no bars"),
        "{err}"
    );
    assert!(sink.0.len() <= 4);
}

/// A range that starts later (a still) simulates from frame 0 first, so a
/// stateful script's frame matches the full run's rather than restarting.
#[test]
fn a_later_range_simulates_stateful_scripts_from_frame_zero() {
    let gpu = gpu();
    let mut project = project();
    let id = project.alloc_layer_id();
    let script = mvs_core::project::ScriptContent {
        path: "scripts/count.lua".into(),
        ..Default::default()
    };
    project
        .layers
        .push(Layer::new(id, "count", 1, Content::Script(script)));
    let mut media = LoadedMedia::default();
    media.insert_script(
        "scripts/count.lua",
        "local n = 0\nfunction update() n = n + 1 end\n\
         function draw() cls() rectfill(0, 0, n * 20, 100, \"#ffffff\") end",
    );
    let audio = kicks();
    let scene = Scene {
        project: &project,
        end: project.duration(0.0),
        media: &media,
        audio: &audio,
    };
    let render = |frames: std::ops::Range<u64>| {
        let mut sink = Hashes::default();
        let finished = render_frames(
            &gpu.device,
            &gpu.queue,
            &scene,
            frames,
            &mut sink,
            &mut |_| true,
        )
        .expect("render");
        assert!(finished);
        sink.0
    };
    let all = render(0..12);
    let n = 9;
    assert_ne!(all[n as usize].1, all[1].1, "the script's state shows");
    assert_eq!(render(n..n + 1), vec![all[n as usize]]);
}

/// A still export writes the frame as an RGB PNG at the output size, the
/// same pixels the video export renders for that frame.
#[test]
fn a_still_export_writes_the_frame_as_a_png() {
    use mvs_export::job::{ExportJob, ExportRequest, Outcome, Target};
    let gpu = gpu();
    let mut project = project();
    project
        .layers
        .retain(|l| !matches!(l.content, Content::Image(_)));
    let dir = std::env::temp_dir().join(format!("mvs-still-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let output = dir.join("still.png");
    let request = ExportRequest {
        project: project.clone(),
        base_dir: dir.clone(),
        audio_len: 0.0,
        audio: kicks(),
        output: output.clone(),
        ffmpeg: "ffmpeg".into(),
        target: Target::Still { frame: 7 },
    };
    assert_eq!(request.frames(), 7..8);
    let job = ExportJob::spawn(gpu.device.clone(), gpu.queue.clone(), request);
    let result = loop {
        if let Some(result) = job.poll() {
            break result;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert_eq!(result, Ok(Outcome::Done));
    let png = image::open(&output).expect("a PNG").to_rgb8();
    assert_eq!(
        (png.width(), png.height()),
        (project.output.width, project.output.height)
    );
    let media = LoadedMedia::default();
    let audio = kicks();
    let scene = Scene {
        project: &project,
        end: project.duration(0.0),
        media: &media,
        audio: &audio,
    };
    let mut sink = Frames::default();
    render_frames(
        &gpu.device,
        &gpu.queue,
        &scene,
        0..8,
        &mut sink,
        &mut |_| true,
    )
    .unwrap();
    let rgb: Vec<u8> = sink.0[7]
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, _]| [r, g, b])
        .collect();
    assert_eq!(png.into_raw(), rgb);
    let _ = std::fs::remove_dir_all(&dir);
}

#[derive(Default)]
struct Frames(Vec<Frame>);

impl FrameSink for Frames {
    fn write(&mut self, frame: &Frame) -> Result<(), String> {
        self.0.push(frame.clone());
        Ok(())
    }
}
