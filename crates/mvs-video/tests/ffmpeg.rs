//! The decoders against a real ffmpeg, on a tiny clip it generates
//! (`features/video-layer.md` → Guardrails and tests). Skipped where ffmpeg
//! isn't installed. Not tested: ffmpeg's decoding itself, or JPEG quality.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};

use mvs_video::decoder::Original;
use mvs_video::probe::probe;
use mvs_video::process::{command, ffprobe_for};
use mvs_video::proxy::{ProxyReader, make_proxy};
use mvs_video::{VideoInfo, VideoSource};

const FFMPEG: &str = "ffmpeg";

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-video")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A 2 s, 25 fps, 64×36 H.264 clip whose frames all differ, with B-frames and a keyframe every 10
/// frames, or `None` without ffmpeg.
fn clip(dir: &Path) -> Option<(PathBuf, VideoInfo)> {
    let file = dir.join("clip.mp4");
    let made = command(Path::new(FFMPEG))
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
        .args(["-i", "color=s=64x36:r=25:d=2,geq=r='mod(N*7+X*4,256)':g='mod(N*13+Y*4,256)':b='mod(N*29,256)'"])
        .args([
            "-c:v", "libx264", "-g", "10", "-bf", "2", "-pix_fmt", "yuv420p",
        ])
        .arg(&file)
        .status()
        .is_ok_and(|s| s.success());
    if !made {
        eprintln!("skipped: no ffmpeg with libx264");
        return None;
    }
    let info = probe(&ffprobe_for(Path::new(FFMPEG)), &file).unwrap();
    Some((file, info))
}

#[test]
fn probes_every_frame() {
    let Some((_, info)) = clip(&scratch("probe")) else {
        return;
    };
    assert_eq!((info.width, info.height), (64, 36));
    assert_eq!(info.pts.len(), 50);
    assert!((info.duration - 2.0).abs() < 1e-6, "{}", info.duration);
    assert!((info.pts[7] - 0.28).abs() < 1e-6);
}

#[test]
fn seeking_gives_the_frame_decoding_forward_does() {
    let Some((file, info)) = clip(&scratch("seek")) else {
        return;
    };
    let info = Arc::new(info);
    let ffmpeg = Path::new(FFMPEG);
    let mut forward = Original::new(ffmpeg, &file, info.clone());
    let all: Vec<_> = (0..50).map(|i| forward.frame(i).unwrap()).collect();
    assert!(all.windows(2).all(|w| w[0].pixels != w[1].pixels));
    // Fresh decoders seeking to frames inside and at GOP starts, and one
    // decoder jumping back and far ahead.
    for i in [0, 7, 10, 13, 49] {
        let mut fresh = Original::new(ffmpeg, &file, info.clone());
        assert_eq!(fresh.frame(i).unwrap(), all[i], "frame {i}");
    }
    let mut jumping = Original::new(ffmpeg, &file, info.clone());
    for i in [30, 5, 6, 40, 2] {
        assert_eq!(jumping.frame(i).unwrap(), all[i], "frame {i}");
    }
    // Past the end: the last frame.
    assert_eq!(jumping.frame(500).unwrap(), all[49]);
}

#[test]
fn proxies_hold_every_frame_at_half_size() {
    let dir = scratch("proxy");
    let Some((file, info)) = clip(&dir) else {
        return;
    };
    let out = dir.join("clip.mvsproxy");
    let progress = AtomicU64::new(0);
    let cancel = AtomicBool::new(false);
    assert!(make_proxy(Path::new(FFMPEG), &file, &info, &out, &progress, &cancel).unwrap());
    assert_eq!(progress.into_inner(), 50);
    let mut r = ProxyReader::open(&out).unwrap();
    assert_eq!(r.size(), [32, 18]);
    assert_eq!(&r.pts()[..], &info.pts[..]);
    let f = r.frame(13).unwrap();
    assert_eq!((f.index, f.size), (13, [32, 18]));
    // A proxy frame looks like the original at half size: compare the
    // average colour, which survives the scaling and JPEG.
    let original = Original::with_size(Path::new(FFMPEG), &file, Arc::new(info), [32, 18])
        .frame(13)
        .unwrap();
    let mean = |px: &[u8]| -> [f64; 3] {
        let n = (px.len() / 4) as f64;
        [0, 1, 2].map(|c| {
            px.iter()
                .skip(c)
                .step_by(4)
                .map(|&v| f64::from(v))
                .sum::<f64>()
                / n
        })
    };
    let (a, b) = (mean(&f.pixels), mean(&original.pixels));
    for c in 0..3 {
        assert!((a[c] - b[c]).abs() < 6.0, "{a:?} vs {b:?}");
    }
}

#[test]
fn a_cancelled_proxy_leaves_nothing() {
    let dir = scratch("cancel");
    let Some((file, info)) = clip(&dir) else {
        return;
    };
    let out = dir.join("clip.mvsproxy");
    let cancel = AtomicBool::new(true);
    let made = make_proxy(
        Path::new(FFMPEG),
        &file,
        &info,
        &out,
        &AtomicU64::new(0),
        &cancel,
    );
    assert_eq!(made, Ok(false));
    assert!(
        std::fs::read_dir(&dir).unwrap().count() == 1,
        "only the clip"
    );
}
