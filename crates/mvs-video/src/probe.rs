//! Probing a video source with ffprobe (`features/video-layer.md` → Data
//! model): its size, color tags, and every frame's timestamp. Nothing of it
//! is saved; the app probes each source when it's used.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use serde_json::Value;

use crate::process::command;

/// The color tags that decide the conversion to RGB.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColorTags {
    /// ffprobe's `color_space` (the matrix), such as `bt709`, if tagged.
    pub matrix: Option<String>,
    /// ffprobe's `color_range`: `tv` (limited) or `pc` (full), if tagged.
    pub range: Option<String>,
}

/// What mvs needs to know about a source.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    /// Seconds from the first frame to the end of the last.
    pub duration: f64,
    /// Every frame's timestamp, sorted, in seconds from the first frame.
    pub pts: Arc<[f64]>,
    /// The first frame's timestamp minus the file's start time: where source
    /// time 0 is for ffmpeg's `-ss`.
    pub seek_offset: f64,
    pub color: ColorTags,
}

impl VideoInfo {
    /// The `-ss` value that makes ffmpeg's first output frame the frame at
    /// `index`: halfway between it and the frame before, so neither float
    /// rounding nor a variable frame rate makes it start a frame off. `None`
    /// for the first frame: no seek.
    pub fn seek_for(&self, index: usize) -> Option<f64> {
        let index = index.min(self.pts.len().checked_sub(1)?);
        if index == 0 {
            return None;
        }
        let mid = (self.pts[index - 1] + self.pts[index]) / 2.0;
        Some(mid + self.seek_offset)
    }
}

/// The ffprobe arguments: the first video stream's size and color tags,
/// the file's start time, and every packet's timestamp.
pub fn ffprobe_args(file: &str) -> Vec<String> {
    [
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height,color_space,color_range:format=start_time:packet=pts_time,duration_time",
        "-of",
        "json",
        file,
    ]
    .map(String::from)
    .to_vec()
}

/// Why a source couldn't be probed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeError {
    /// ffprobe couldn't be started: it isn't installed, or not on PATH.
    NoFfprobe(String),
    /// The file is missing or isn't a usable video.
    Failed(String),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoFfprobe(e) | Self::Failed(e) => f.write_str(e),
        }
    }
}

/// Runs ffprobe on `file`.
pub fn probe(ffprobe: &Path, file: &Path) -> Result<VideoInfo, ProbeError> {
    if !file.is_file() {
        return Err(ProbeError::Failed(format!(
            "{} doesn't exist",
            file.display()
        )));
    }
    let out = command(ffprobe)
        .args(ffprobe_args(&file.to_string_lossy()))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| ProbeError::NoFfprobe(format!("couldn't run {}: {e}", ffprobe.display())))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(ProbeError::Failed(format!(
            "ffprobe failed: {}",
            err.trim()
        )));
    }
    parse(&String::from_utf8_lossy(&out.stdout)).map_err(ProbeError::Failed)
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
    .filter(|x: &f64| x.is_finite())
}

fn tag(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| !s.is_empty() && *s != "unknown" && *s != "unspecified")
        .map(String::from)
}

/// Reads ffprobe's JSON output.
pub fn parse(json: &str) -> Result<VideoInfo, String> {
    let root: Value =
        serde_json::from_str(json).map_err(|e| format!("unreadable ffprobe output: {e}"))?;
    let stream = root["streams"]
        .get(0)
        .ok_or("the file has no video stream")?;
    let side = |key: &str| {
        stream[key]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| *v > 0)
    };
    let (Some(width), Some(height)) = (side("width"), side("height")) else {
        return Err("the video stream has no size".into());
    };
    let mut frames: Vec<(f64, Option<f64>)> = root["packets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some((number(&p["pts_time"])?, number(&p["duration_time"]))))
        .collect();
    if frames.is_empty() {
        return Err("the video stream has no frames".into());
    }
    frames.sort_by(|a, b| a.0.total_cmp(&b.0));
    frames.dedup_by(|b, a| b.0 == a.0);
    let first = frames[0].0;
    let pts: Vec<f64> = frames.iter().map(|(t, _)| t - first).collect();
    let duration = pts[pts.len() - 1] + last_frame_length(&frames);
    let start = number(&root["format"]["start_time"]).unwrap_or(first);
    Ok(VideoInfo {
        width,
        height,
        duration,
        pts: pts.into(),
        seek_offset: first - start,
        color: ColorTags {
            matrix: tag(&stream["color_space"]),
            range: tag(&stream["color_range"]),
        },
    })
}

/// How long the last frame shows: its packet's duration, else the median
/// gap between frames, else a 30th of a second.
fn last_frame_length(frames: &[(f64, Option<f64>)]) -> f64 {
    if let Some(d) = frames[frames.len() - 1].1.filter(|d| *d > 0.0) {
        return d;
    }
    let mut gaps: Vec<f64> = frames.windows(2).map(|w| w[1].0 - w[0].0).collect();
    gaps.sort_by(f64::total_cmp);
    gaps.get(gaps.len() / 2).copied().unwrap_or(1.0 / 30.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: &str = r#"{
        "packets": [
            {"pts_time": "1.000000", "duration_time": "0.040000"},
            {"pts_time": "1.120000", "duration_time": "0.040000"},
            {"pts_time": "1.040000", "duration_time": "0.040000"},
            {"pts_time": "N/A"},
            {"pts_time": "1.080000", "duration_time": "0.040000"}
        ],
        "streams": [{"width": 1920, "height": 1080, "color_space": "smpte170m", "color_range": "tv"}],
        "format": {"start_time": "0.900000"}
    }"#;

    #[test]
    fn parses_frames_in_presentation_order() {
        let info = parse(OUT).unwrap();
        assert_eq!((info.width, info.height), (1920, 1080));
        let pts: Vec<f64> = info.pts.iter().map(|t| (t * 1e6).round() / 1e6).collect();
        assert_eq!(pts, [0.0, 0.04, 0.08, 0.12]);
        assert!((info.duration - 0.16).abs() < 1e-9);
        assert!((info.seek_offset - 0.1).abs() < 1e-9);
        assert_eq!(info.color.matrix.as_deref(), Some("smpte170m"));
        assert_eq!(info.color.range.as_deref(), Some("tv"));
    }

    #[test]
    fn missing_durations_and_tags() {
        let out = r#"{
            "packets": [{"pts_time": "0.0"}, {"pts_time": "0.02"}, {"pts_time": "0.04"}, {"pts_time": "0.1"}],
            "streams": [{"width": 64, "height": 36, "color_space": "unknown"}],
            "format": {}
        }"#;
        let info = parse(out).unwrap();
        assert!((info.duration - 0.12).abs() < 1e-9, "the median gap");
        assert_eq!(info.color, ColorTags::default());
        assert_eq!(info.seek_offset, 0.0);
    }

    #[test]
    fn refuses_files_without_video() {
        assert!(parse(r#"{"streams": [], "packets": []}"#).is_err());
        let no_frames = r#"{"streams": [{"width": 4, "height": 4}], "packets": []}"#;
        assert!(parse(no_frames).unwrap_err().contains("no frames"));
    }

    #[test]
    fn seeks_land_halfway_before_the_frame() {
        let info = VideoInfo {
            seek_offset: 0.5,
            ..parse(OUT).unwrap()
        };
        assert_eq!(info.seek_for(0), None);
        assert!((info.seek_for(2).unwrap() - 0.56).abs() < 1e-9);
        // Past the end: the last frame.
        assert!((info.seek_for(99).unwrap() - 0.6).abs() < 1e-9);
    }
}
