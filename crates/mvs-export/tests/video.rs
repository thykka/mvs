//! Guardrail #5 for video layers (`features/video-layer.md` → Guardrails and
//! tests): the export loop over a tiny clip that ffmpeg generates gives
//! identical frames on two runs, and frame N from a fresh start matches.
//! Skipped where ffmpeg isn't installed. Needs a GPU adapter.

use std::path::{Path, PathBuf};
use std::sync::MutexGuard;

use mvs_audio::data::AudioData;
use mvs_core::determinism::hash_bytes;
use mvs_core::project::{BlendMode, Content, Fit, Layer, LayerId, Project, VideoContent};
use mvs_core::time::Timing;
use mvs_export::render::{FrameSink, LoadedMedia, render_frames};
use mvs_render::Scene;
use mvs_render::gpu::Gpu;
use mvs_render::readback::Frame;
use mvs_video::process::command;

const FFMPEG: &str = "ffmpeg";
const FRAMES: u64 = 30;

fn gpu() -> MutexGuard<'static, Gpu> {
    Gpu::shared_for_tests()
}

#[derive(Default)]
struct Hashes(Vec<(u64, u64)>);

impl FrameSink for Hashes {
    fn write(&mut self, frame: &Frame) -> Result<(), String> {
        self.0.push((frame.tag, hash_bytes(&frame.pixels)));
        Ok(())
    }
}

/// A folder with a 2 s, 25 fps, 64×36 clip whose frames all differ, or
/// `None` without ffmpeg.
fn clip_dir() -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-video-export");
    std::fs::create_dir_all(&dir).unwrap();
    let made = command(Path::new(FFMPEG))
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .arg("color=s=64x36:r=25:d=2,geq=r='mod(N*7+X*4,256)':g='mod(N*13+Y*4,256)':b='mod(N*29,256)'")
        .args(["-c:v", "libx264", "-g", "10", "-bf", "2", "-pix_fmt", "yuv420p"])
        .arg(dir.join("clip.mp4"))
        .status()
        .is_ok_and(|s| s.success());
    if !made {
        eprintln!("skipped: no ffmpeg with libx264");
    }
    made.then_some(dir)
}

fn video(source_in: f64, fit: Fit) -> Content {
    Content::Video(VideoContent {
        path: "clip.mp4".into(),
        source_in,
        fit,
        ..VideoContent::default()
    })
}

/// Two clips of one file, as after a split: a blur-extended one from
/// 0.3 s into the source, and a screen-blended one, later in the source,
/// that starts halfway through. The output's 30 fps differs from the
/// source's 25.
fn project() -> Project {
    let mut p = Project::default();
    p.output.width = 160;
    p.output.height = 90;
    p.output.fps = 30;
    p.padding.tail = 2.0;
    let mut a = Layer::new(LayerId(1), "a", 1, video(0.3, Fit::BlurExtend));
    a.timing.out = Some(1.0);
    let mut b = Layer::new(LayerId(2), "b", 2, video(1.0, Fit::Contain));
    b.timing = Timing {
        in_: 0.5,
        out: Some(1.5),
        ..Timing::default()
    };
    b.compositing.blend = BlendMode::Screen;
    b.compositing.transform.set_scale(0.5);
    p.layers.extend([a, b]);
    p.next_layer_id = 3;
    p
}

fn run(gpu: &Gpu, project: &Project, dir: &Path, frames: std::ops::Range<u64>) -> Vec<(u64, u64)> {
    let media =
        LoadedMedia::load(&gpu.device, &gpu.queue, project, dir, Path::new(FFMPEG)).expect("load");
    let audio = AudioData::silent();
    let scene = Scene {
        project,
        end: project.duration(0.0),
        media: &media,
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
fn video_frames_are_deterministic() {
    let Some(dir) = clip_dir() else {
        return;
    };
    let gpu = gpu();
    let p = project();
    let a = run(&gpu, &p, &dir, 0..FRAMES);
    let b = run(&gpu, &p, &dir, 0..FRAMES);
    assert_eq!(a, b);
    assert_eq!(a.len(), FRAMES as usize);
    // The clips play, so frames differ, and a 25 fps source repeats a frame
    // now and then at 30 fps: 0.4 s and 0.433 s into the source are both its
    // frame 10.
    assert_ne!(a[3].1, a[5].1);
    assert_eq!(a[3].1, a[4].1);
    assert_ne!(a[20].1, a[22].1);
    // Frame N from a fresh start: the decoders seek straight there.
    for n in [17, 29] {
        assert_eq!(
            run(&gpu, &p, &dir, n..n + 1),
            vec![a[n as usize]],
            "frame {n}"
        );
    }
}

#[test]
fn a_missing_video_refuses_to_export() {
    let Some(dir) = clip_dir() else {
        return;
    };
    let gpu = gpu();
    let mut p = project();
    let Content::Video(v) = &mut p.layers[1].content else {
        unreachable!()
    };
    v.path = "gone.mp4".into();
    let err = LoadedMedia::load(&gpu.device, &gpu.queue, &p, &dir, Path::new(FFMPEG))
        .err()
        .expect("refused");
    assert!(err.contains("gone.mp4"), "{err}");
}
