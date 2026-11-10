//! ffmpeg (`features/export.md` → ffmpeg command): the command line, finding
//! ffmpeg and its encoders, and the running process that takes raw frames on
//! stdin.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::thread::JoinHandle;

use mvs_core::project::{Encoder, Quality};
use mvs_render::readback::Frame;

use crate::render::FrameSink;

/// How many lines of ffmpeg's stderr a failure shows.
pub const STDERR_LINES: usize = 20;

/// The audio stream of the export.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioInput {
    /// The audio file, as ffmpeg should open it.
    pub path: String,
    /// Head padding in seconds: the audio starts this late.
    pub head: f64,
    /// Copy the stream unchanged instead of encoding AAC.
    pub copy: bool,
}

impl AudioInput {
    /// MP3 sources with no head padding are copied unchanged; FLAC sources,
    /// and any source with head padding, are encoded as AAC (a copied stream
    /// can't be shifted reliably).
    pub fn new(path: &str, head: f64) -> Self {
        let mp3 = Path::new(path)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp3"));
        Self {
            path: path.to_string(),
            head,
            copy: mp3 && head <= 0.0,
        }
    }
}

/// Everything the ffmpeg command line depends on.
#[derive(Clone, Debug, PartialEq)]
pub struct FfmpegSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The exact number of frames written to stdin.
    pub frames: u64,
    pub encoder: Encoder,
    pub quality: Quality,
    pub audio: Option<AudioInput>,
    pub output: String,
}

/// The constant-quality target: NVENC's `-cq` and x264's `-crf`. Lower is
/// better and bigger.
pub fn quality_level(encoder: Encoder, quality: Quality) -> u32 {
    match (encoder, quality) {
        (Encoder::Nvenc, Quality::Standard) => 23,
        (Encoder::Nvenc, Quality::High) => 19,
        (Encoder::Nvenc, Quality::Maximum) => 15,
        (Encoder::X264, Quality::Standard) => 20,
        (Encoder::X264, Quality::High) => 18,
        (Encoder::X264, Quality::Maximum) => 16,
    }
}

/// The bitrate ceiling for busy content: `(maxrate, bufsize)`, higher above
/// 30 fps.
pub fn rate_cap(fps: u32) -> (&'static str, &'static str) {
    if fps > 30 {
        ("90M", "120M")
    } else {
        ("60M", "80M")
    }
}

fn strs(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// The ffmpeg arguments for an export: raw RGBA frames on stdin, BT.709
/// H.264 in an MP4, with the audio mapped explicitly.
pub fn ffmpeg_args(s: &FfmpegSettings) -> Vec<String> {
    let mut a = strs(&["-hide_banner", "-loglevel", "error", "-y"]);
    a.extend(strs(&["-f", "rawvideo", "-pix_fmt", "rgba", "-s"]));
    a.push(format!("{}x{}", s.width, s.height));
    a.extend(["-r".into(), s.fps.to_string(), "-i".into(), "-".into()]);
    if let Some(audio) = &s.audio {
        a.extend(["-i".into(), audio.path.clone()]);
    }
    a.extend(strs(&["-map", "0:v:0"]));
    if s.audio.is_some() {
        a.extend(strs(&["-map", "1:a:0"]));
    }
    a.extend(strs(&[
        "-vf",
        "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p",
        "-colorspace",
        "bt709",
        "-color_primaries",
        "bt709",
        "-color_trc",
        "bt709",
    ]));
    match s.encoder {
        Encoder::Nvenc => {
            // Constant quality (`-b:v 0` lifts the default average target),
            // capped for busy content.
            let (max, buf) = rate_cap(s.fps);
            a.extend(strs(&[
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p7",
                "-tune",
                "hq",
                "-rc",
                "vbr",
                "-cq",
            ]));
            a.push(quality_level(s.encoder, s.quality).to_string());
            a.extend(strs(&[
                "-b:v",
                "0",
                "-maxrate",
                max,
                "-bufsize",
                buf,
                "-profile:v",
                "high",
            ]));
        }
        Encoder::X264 => {
            a.extend(strs(&["-c:v", "libx264", "-preset", "slow", "-crf"]));
            a.push(quality_level(s.encoder, s.quality).to_string());
            a.extend(strs(&["-profile:v", "high"]));
        }
    }
    a.extend(["-g".into(), (s.fps / 2).max(1).to_string()]);
    a.extend(strs(&["-bf", "2"]));
    if let Some(audio) = &s.audio {
        if audio.copy {
            a.extend(strs(&["-c:a", "copy"]));
        } else {
            a.extend(strs(&["-c:a", "aac", "-b:a", "384k"]));
            if audio.head > 0.0 {
                let ms = (audio.head * 1000.0).round() as u64;
                a.extend(["-af".into(), format!("adelay={ms}:all=1")]);
            }
        }
    }
    // The video is exactly the `frames` frames written to stdin. Encoded
    // audio is cut at the video's end. A copied MP3 isn't: cutting (with `-t`
    // or `-frames:v`, which ends the whole file) drops its last packet, which
    // holds the end of the song plus encoder padding, so the stream would no
    // longer be the original. It can outlast the video by that packet.
    if !s.audio.as_ref().is_some_and(|audio| audio.copy) {
        let seconds = s.frames as f64 / f64::from(s.fps.max(1));
        a.extend(["-t".into(), format!("{seconds:.6}")]);
    }
    a.extend(strs(&["-movflags", "+faststart"]));
    a.push(s.output.clone());
    a
}

/// Whether `ffmpeg -encoders` output lists `name`.
pub fn lists_encoder(encoders: &str, name: &str) -> bool {
    encoders
        .lines()
        .any(|line| line.split_whitespace().nth(1) == Some(name))
}

fn command(ffmpeg: &Path) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(ffmpeg);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console window flashes up.
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// What ffmpeg can do here.
#[derive(Clone, Debug, PartialEq)]
pub struct Detected {
    pub path: PathBuf,
    pub nvenc: bool,
    pub x264: bool,
}

/// Runs `ffmpeg -encoders`. `ffmpeg` is a path or a name looked up on PATH.
pub fn detect(ffmpeg: &Path) -> Result<Detected, String> {
    let out = command(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("couldn't run {}: {e}", ffmpeg.display()))?;
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(Detected {
        path: ffmpeg.to_path_buf(),
        // Builds list NVENC even without an NVIDIA GPU or driver, so it must
        // also open.
        nvenc: lists_encoder(&text, "h264_nvenc") && encodes(ffmpeg, "h264_nvenc"),
        x264: lists_encoder(&text, "libx264"),
    })
}

/// Whether `encoder` can encode a few frames of a generated test image.
fn encodes(ffmpeg: &Path, encoder: &str) -> bool {
    command(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi"])
        .args(["-i", "color=c=black:s=256x256:r=30:d=0.1"])
        .args(["-c:v", encoder, "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A running ffmpeg encoding the frames written to it.
pub struct FfmpegProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    /// The last [`STDERR_LINES`] lines of stderr, once ffmpeg exits.
    stderr: Option<JoinHandle<VecDeque<String>>>,
}

impl FfmpegProcess {
    pub fn spawn(ffmpeg: &Path, args: &[String]) -> Result<Self, String> {
        let mut child = command(ffmpeg)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("couldn't start {}: {e}", ffmpeg.display()))?;
        let stderr = child.stderr.take().map(|err| {
            std::thread::spawn(move || {
                let mut tail = VecDeque::with_capacity(STDERR_LINES);
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    if tail.len() == STDERR_LINES {
                        tail.pop_front();
                    }
                    tail.push_back(line);
                }
                tail
            })
        });
        Ok(Self {
            stdin: child.stdin.take(),
            child,
            stderr,
        })
    }

    fn stderr_tail(&mut self) -> String {
        let lines = self
            .stderr
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        lines.into_iter().collect::<Vec<_>>().join("\n")
    }

    /// Closes stdin and waits for ffmpeg to finish the file. On failure, the
    /// error holds the end of ffmpeg's stderr.
    pub fn finish(mut self) -> Result<(), String> {
        self.stdin = None;
        let status = self.child.wait().map_err(|e| e.to_string())?;
        let tail = self.stderr_tail();
        if status.success() {
            Ok(())
        } else {
            Err(format!("ffmpeg failed ({status}):\n{tail}"))
        }
    }

    /// Stops ffmpeg without finishing the file.
    pub fn kill(mut self) {
        self.stdin = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = self.stderr_tail();
    }
}

impl FrameSink for FfmpegProcess {
    fn write(&mut self, frame: &Frame) -> Result<(), String> {
        let stdin = self.stdin.as_mut().ok_or("ffmpeg's input is closed")?;
        stdin
            .write_all(&frame.pixels)
            .map_err(|e| format!("writing to ffmpeg: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> FfmpegSettings {
        FfmpegSettings {
            width: 1920,
            height: 1080,
            fps: 30,
            frames: 300,
            encoder: Encoder::Nvenc,
            quality: Quality::High,
            audio: Some(AudioInput::new("C:/music/track.mp3", 0.0)),
            output: "C:/out/song.mp4".into(),
        }
    }

    /// The value after `flag`.
    fn value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        let i = args.iter().position(|a| a == flag)?;
        args.get(i + 1).map(String::as_str)
    }

    fn has(args: &[String], seq: &[&str]) -> bool {
        args.windows(seq.len())
            .any(|w| w.iter().zip(seq).all(|(a, b)| a == b))
    }

    #[test]
    fn video_comes_from_stdin_as_raw_rgba() {
        let a = ffmpeg_args(&settings());
        assert!(has(
            &a,
            &[
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                "1920x1080",
                "-r",
                "30",
                "-i",
                "-"
            ]
        ));
        assert!(has(&a, &["-map", "0:v:0"]));
        assert_eq!(a.last().map(String::as_str), Some("C:/out/song.mp4"));
    }

    #[test]
    fn colors_are_tagged_bt709() {
        let a = ffmpeg_args(&settings());
        assert_eq!(
            value(&a, "-vf"),
            Some("scale=out_color_matrix=bt709:out_range=tv,format=yuv420p")
        );
        for flag in ["-colorspace", "-color_primaries", "-color_trc"] {
            assert_eq!(value(&a, flag), Some("bt709"), "{flag}");
        }
    }

    #[test]
    fn mp3_without_padding_is_copied() {
        let a = ffmpeg_args(&settings());
        assert!(has(&a, &["-i", "C:/music/track.mp3"]));
        assert!(has(&a, &["-map", "1:a:0"]));
        assert_eq!(value(&a, "-c:a"), Some("copy"));
        assert_eq!(value(&a, "-af"), None);
        // Upper-case extensions too.
        assert!(AudioInput::new("A.MP3", 0.0).copy);
    }

    #[test]
    fn flac_is_encoded_as_aac() {
        let mut s = settings();
        s.audio = Some(AudioInput::new("track.flac", 0.0));
        let a = ffmpeg_args(&s);
        assert_eq!(value(&a, "-c:a"), Some("aac"));
        assert_eq!(value(&a, "-b:a"), Some("384k"));
        assert_eq!(value(&a, "-af"), None);
    }

    #[test]
    fn head_padding_delays_and_reencodes() {
        let mut s = settings();
        s.audio = Some(AudioInput::new("track.mp3", 1.5));
        let a = ffmpeg_args(&s);
        assert_eq!(value(&a, "-c:a"), Some("aac"));
        assert_eq!(value(&a, "-af"), Some("adelay=1500:all=1"));
    }

    #[test]
    fn no_audio_maps_no_audio() {
        let mut s = settings();
        s.audio = None;
        let a = ffmpeg_args(&s);
        assert!(!a.iter().any(|x| x == "1:a:0" || x == "-c:a"));
        assert_eq!(a.iter().filter(|x| *x == "-i").count(), 1);
    }

    #[test]
    fn nvenc_uses_constant_quality_with_a_cap() {
        let a = ffmpeg_args(&settings());
        assert_eq!(value(&a, "-c:v"), Some("h264_nvenc"));
        assert!(has(
            &a,
            &[
                "-preset", "p7", "-tune", "hq", "-rc", "vbr", "-cq", "19", "-b:v", "0"
            ]
        ));
        assert!(has(&a, &["-maxrate", "60M", "-bufsize", "80M"]));
        assert!(!a.iter().any(|x| x == "-crf"));
    }

    #[test]
    fn the_cap_scales_with_fps() {
        let mut s = settings();
        s.fps = 60;
        let a = ffmpeg_args(&s);
        assert!(has(&a, &["-maxrate", "90M", "-bufsize", "120M"]));
        assert_eq!(value(&a, "-g"), Some("30"));
    }

    #[test]
    fn x264_uses_crf() {
        let mut s = settings();
        s.encoder = Encoder::X264;
        let a = ffmpeg_args(&s);
        assert!(has(
            &a,
            &["-c:v", "libx264", "-preset", "slow", "-crf", "18"]
        ));
        assert!(!a.iter().any(|x| x == "-b:v" || x == "-cq"));
        assert_eq!(value(&a, "-profile:v"), Some("high"));
    }

    #[test]
    fn quality_sets_the_level() {
        for (encoder, flag, levels) in [
            (Encoder::Nvenc, "-cq", ["23", "19", "15"]),
            (Encoder::X264, "-crf", ["20", "18", "16"]),
        ] {
            for (quality, want) in [Quality::Standard, Quality::High, Quality::Maximum]
                .into_iter()
                .zip(levels)
            {
                let mut s = settings();
                (s.encoder, s.quality) = (encoder, quality);
                assert_eq!(
                    value(&ffmpeg_args(&s), flag),
                    Some(want),
                    "{encoder:?} {quality:?}"
                );
            }
        }
    }

    #[test]
    fn gop_and_b_frames() {
        let a = ffmpeg_args(&settings());
        assert_eq!(value(&a, "-g"), Some("15"));
        assert_eq!(value(&a, "-bf"), Some("2"));
        assert_eq!(value(&a, "-movflags"), Some("+faststart"));
        let mut s = settings();
        s.fps = 1;
        assert_eq!(value(&ffmpeg_args(&s), "-g"), Some("1"));
    }

    #[test]
    fn length_is_exactly_the_frame_count() {
        let mut s = settings();
        s.audio = Some(AudioInput::new("track.flac", 0.0));
        let a = ffmpeg_args(&s);
        assert_eq!(value(&a, "-t"), Some("10.000000"));
        s.audio = None;
        assert_eq!(value(&ffmpeg_args(&s), "-t"), Some("10.000000"));
    }

    #[test]
    fn copied_audio_is_not_cut() {
        let a = ffmpeg_args(&settings());
        assert_eq!(value(&a, "-t"), None);
        assert_eq!(value(&a, "-frames:v"), None);
    }

    #[test]
    fn encoder_list_parsing() {
        let out = " V....D libx264              libx264 H.264 / AVC\n \
                   V....D h264_nvenc           NVIDIA NVENC H.264 encoder (codec h264)\n";
        assert!(lists_encoder(out, "h264_nvenc"));
        assert!(lists_encoder(out, "libx264"));
        assert!(!lists_encoder(out, "hevc_nvenc"));
        // Mentions in descriptions don't count.
        assert!(!lists_encoder(
            " V..... libx265  uses h264_nvenc",
            "h264_nvenc"
        ));
    }
}
