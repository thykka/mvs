//! The original decoder (`features/video-layer.md` → Decoding): an ffmpeg
//! process per clip that seeks with `-ss`, decodes forward to the exact
//! frame and pipes raw RGBA frames out, with a small cache of recent frames
//! in front of it.
//!
//! ffmpeg seeks to the keyframe before `-ss` and drops the frames before
//! it, so its first frame is the one asked for (see
//! [`VideoInfo::seek_for`]); after that, frames come in timestamp order,
//! one per entry of [`VideoInfo::pts`].

use std::collections::VecDeque;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::Arc;

use crate::probe::{ColorTags, VideoInfo};
use crate::process::{StderrTail, command};
use crate::{VideoFrame, VideoSource};

/// Swscale's names for the matrices it converts from.
const MATRICES: [&str; 7] = [
    "bt709",
    "bt470bg",
    "smpte170m",
    "smpte240m",
    "fcc",
    "bt2020nc",
    "bt2020c",
];

/// The filter that turns decoded frames into `size` sRGB RGBA, following
/// the file's own matrix and range tags, and assuming BT.709 limited range
/// where they're missing. Then the transfer is taken as sRGB's.
pub fn rgba_filter(color: &ColorTags, size: [u32; 2]) -> String {
    let matrix = color
        .matrix
        .as_deref()
        .filter(|m| MATRICES.contains(m))
        .map_or("bt709", |m| match m {
            // Swscale's names for these.
            "bt470bg" | "smpte170m" => "bt601",
            "bt2020nc" | "bt2020c" => "bt2020",
            m => m,
        });
    let range = match color.range.as_deref() {
        Some("pc") => "pc",
        _ => "tv",
    };
    format!(
        "scale={}:{}:flags=bicubic:in_color_matrix={matrix}:in_range={range}:out_range=pc,format=rgba",
        size[0], size[1]
    )
}

/// The ffmpeg arguments that decode `file` from the frame at `index`
/// (`-ss` from [`VideoInfo::seek_for`]) into raw RGBA frames of `size` on
/// stdout, one per source frame, without audio.
pub fn decode_args(info: &VideoInfo, file: &str, index: usize, size: [u32; 2]) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin"]
        .map(String::from)
        .to_vec();
    a.extend(["-hwaccel", "auto", "-noautorotate"].map(String::from));
    if let Some(ss) = info.seek_for(index) {
        a.extend(["-ss".into(), format!("{ss:.6}")]);
    }
    a.extend(["-i".into(), file.into()]);
    a.extend(
        [
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-fps_mode",
            "passthrough",
        ]
        .map(String::from),
    );
    a.extend(["-vf".into(), rgba_filter(&info.color, size)]);
    a.extend(["-f", "rawvideo", "-pix_fmt", "rgba", "-"].map(String::from));
    a
}

/// What getting a frame takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Read and drop this many frames, then read the wanted one.
    Read { skip: usize },
    /// Start ffmpeg again at the wanted frame.
    Restart,
}

/// Decoding forward beats restarting up to this many frames ahead: about
/// a keyframe interval of a typical capture, where a restart decodes as
/// many frames plus the process start.
pub const READ_AHEAD: usize = 90;

/// How to get frame `wanted` when the running process (if any) delivers
/// `next` next.
pub fn plan(next: Option<usize>, wanted: usize) -> Plan {
    match next {
        Some(next) if wanted >= next && wanted - next <= READ_AHEAD => Plan::Read {
            skip: wanted - next,
        },
        _ => Plan::Restart,
    }
}

/// Recent frames kept in front of the process.
const CACHE: usize = 8;

struct Running {
    child: Child,
    stdout: BufReader<ChildStdout>,
    stderr: StderrTail,
    /// The index of the frame it delivers next.
    next: usize,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Decodes a source's frames at `size` through ffmpeg.
pub struct Original {
    ffmpeg: PathBuf,
    file: PathBuf,
    info: Arc<VideoInfo>,
    size: [u32; 2],
    running: Option<Running>,
    cache: VecDeque<VideoFrame>,
}

impl Original {
    /// A decoder at the source's own size.
    pub fn new(ffmpeg: &Path, file: &Path, info: Arc<VideoInfo>) -> Self {
        let size = [info.width, info.height];
        Self::with_size(ffmpeg, file, info, size)
    }

    pub fn with_size(ffmpeg: &Path, file: &Path, info: Arc<VideoInfo>, size: [u32; 2]) -> Self {
        Self {
            ffmpeg: ffmpeg.to_path_buf(),
            file: file.to_path_buf(),
            info,
            size,
            running: None,
            cache: VecDeque::with_capacity(CACHE),
        }
    }

    fn start(&mut self, index: usize) -> Result<(), String> {
        self.running = None;
        let args = decode_args(&self.info, &self.file.to_string_lossy(), index, self.size);
        let mut child = command(&self.ffmpeg)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("couldn't start {}: {e}", self.ffmpeg.display()))?;
        let stdout = child.stdout.take().ok_or("ffmpeg has no output")?;
        let stderr = child
            .stderr
            .take()
            .map(StderrTail::collect)
            .unwrap_or_default();
        self.running = Some(Running {
            child,
            stdout: BufReader::with_capacity(1 << 20, stdout),
            stderr,
            next: index,
        });
        Ok(())
    }

    /// Reads the next frame from the running process.
    fn read(&mut self) -> Result<VideoFrame, String> {
        let [w, h] = self.size;
        let running = self.running.as_mut().ok_or("ffmpeg isn't running")?;
        let mut pixels = vec![0; w as usize * h as usize * 4];
        if let Err(e) = running.stdout.read_exact(&mut pixels) {
            let _ = running.child.wait();
            let tail = running.stderr.text();
            let index = running.next;
            self.running = None;
            let why = if tail.is_empty() { e.to_string() } else { tail };
            return Err(format!("couldn't decode frame {index}: {why}"));
        }
        let frame = VideoFrame {
            index: running.next,
            size: self.size,
            pixels: Arc::new(pixels),
        };
        running.next += 1;
        if self.cache.len() == CACHE {
            self.cache.pop_front();
        }
        self.cache.push_back(frame.clone());
        Ok(frame)
    }
}

impl VideoSource for Original {
    fn frame(&mut self, index: usize) -> Result<VideoFrame, String> {
        let index = index.min(self.info.pts.len().saturating_sub(1));
        if let Some(f) = self.cache.iter().find(|f| f.index == index) {
            return Ok(f.clone());
        }
        let next = self.running.as_ref().map(|r| r.next);
        let skip = match plan(next, index) {
            Plan::Read { skip } => skip,
            Plan::Restart => {
                self.start(index)?;
                0
            }
        };
        let mut last = None;
        for _ in 0..=skip {
            match self.read() {
                Ok(f) => last = Some(f),
                // The file holds fewer frames than its packets said: the
                // last one decoded stands in for the rest.
                Err(_) if last.is_some() => break,
                Err(e) => return Err(e),
            }
        }
        last.ok_or_else(|| "no frame".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_follow_the_tags() {
        let tags = |m: Option<&str>, r: Option<&str>| ColorTags {
            matrix: m.map(String::from),
            range: r.map(String::from),
        };
        let f = rgba_filter(&tags(Some("smpte170m"), Some("tv")), [1920, 1080]);
        assert_eq!(
            f,
            "scale=1920:1080:flags=bicubic:in_color_matrix=bt601:in_range=tv:out_range=pc,format=rgba"
        );
        // Untagged: BT.709, limited range.
        let f = rgba_filter(&tags(None, None), [64, 36]);
        assert!(f.contains("in_color_matrix=bt709:in_range=tv"), "{f}");
        let f = rgba_filter(&tags(Some("gbr"), Some("pc")), [64, 36]);
        assert!(f.contains("in_color_matrix=bt709:in_range=pc"), "{f}");
        let f = rgba_filter(&tags(Some("bt2020nc"), None), [64, 36]);
        assert!(f.contains("in_color_matrix=bt2020:"), "{f}");
    }

    #[test]
    fn decode_args_seek_only_past_the_first_frame() {
        let info = VideoInfo {
            width: 64,
            height: 36,
            duration: 0.16,
            pts: vec![0.0, 0.04, 0.08, 0.12].into(),
            seek_offset: 0.0,
            color: ColorTags::default(),
        };
        let a = decode_args(&info, "a.mp4", 0, [64, 36]);
        assert!(!a.iter().any(|x| x == "-ss"));
        let a = decode_args(&info, "a.mp4", 2, [32, 18]);
        let ss = a.iter().position(|x| x == "-ss").unwrap();
        let input = a.iter().position(|x| x == "-i").unwrap();
        assert_eq!(a[ss + 1], "0.060000");
        assert!(ss < input, "an input seek");
        assert!(a.iter().any(|x| x.starts_with("scale=32:18:")));
        assert!(a.windows(2).any(|w| w == ["-hwaccel", "auto"]));
        assert!(a.windows(2).any(|w| w == ["-fps_mode", "passthrough"]));
        assert_eq!(a.last().map(String::as_str), Some("-"));
    }

    #[test]
    fn reads_forward_or_restarts() {
        assert_eq!(plan(None, 5), Plan::Restart);
        assert_eq!(plan(Some(5), 5), Plan::Read { skip: 0 });
        assert_eq!(plan(Some(5), 9), Plan::Read { skip: 4 });
        assert_eq!(plan(Some(5), 4), Plan::Restart, "behind it");
        assert_eq!(
            plan(Some(5), 5 + READ_AHEAD),
            Plan::Read { skip: READ_AHEAD }
        );
        assert_eq!(plan(Some(5), 6 + READ_AHEAD), Plan::Restart, "far ahead");
    }
}
