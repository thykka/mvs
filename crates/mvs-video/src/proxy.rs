//! Proxies (`features/video-layer.md` → Proxies): mvs's own frame store,
//! one file of JPEG frames at half the source size with an index of
//! timestamp → offset, so the preview can decode any frame in-process
//! without seeking a long-GOP source.
//!
//! The file:
//!
//! ```text
//! "MVSPRXY1" | width u32 | height u32          header, little-endian
//! JPEG frames, back to back
//! count u64 | count × (pts f64, offset u64, len u32)   the index
//! index offset u64 | "MVSPEND1"                footer
//! ```
//!
//! The index goes last, so the file is written in one pass. It's written
//! under a `.part` name and renamed when complete, so a cancelled or failed
//! proxy is never read.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::decoder::rgba_filter;
use crate::probe::{ColorTags, VideoInfo};
use crate::process::{StderrTail, background_command, background_threads};
use crate::{VideoFrame, VideoSource};

const MAGIC: &[u8; 8] = b"MVSPRXY1";
const END: &[u8; 8] = b"MVSPEND1";
const ENTRY: usize = 8 + 8 + 4;

/// One frame in the index.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IndexEntry {
    /// Seconds from the first frame, as in [`VideoInfo::pts`].
    pub pts: f64,
    pub offset: u64,
    pub len: u32,
}

/// A proxy's frame size: half the source's, rounded down to even (JPEG's
/// 4:2:0 wants even sides), at least 2.
pub fn proxy_size(width: u32, height: u32) -> [u32; 2] {
    [width, height].map(|s| ((s / 2) & !1).max(2))
}

/// The filter for proxy frames: RGB as the original decoder converts it
/// ([`rgba_filter`]), then JPEG's own full-range BT.601 YCbCr, which JPEG
/// decoders convert back to the same RGB.
pub fn proxy_filter(color: &ColorTags, size: [u32; 2]) -> String {
    let rgb = rgba_filter(color, size).replace("format=rgba", "format=rgb24");
    format!("{rgb},scale=out_color_matrix=bt601:out_range=pc,format=yuvj420p")
}

/// The ffmpeg arguments that decode the whole source once, at the proxy
/// size, into JPEG frames (quality about 85) on stdout, with at most
/// `threads` threads for decoding, filtering and encoding each.
pub fn proxy_args(info: &VideoInfo, file: &str, threads: usize) -> Vec<String> {
    let size = proxy_size(info.width, info.height);
    let threads = threads.max(1).to_string();
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin"]
        .map(String::from)
        .to_vec();
    a.extend(["-threads".into(), threads.clone()]);
    a.extend(["-hwaccel", "auto", "-noautorotate", "-i"].map(String::from));
    a.push(file.into());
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
    a.extend(["-filter_threads".into(), threads.clone()]);
    a.extend(["-vf".into(), proxy_filter(&info.color, size)]);
    a.extend(["-c:v", "mjpeg", "-q:v", "3", "-threads"].map(String::from));
    a.push(threads);
    a.extend(["-f", "image2pipe", "-"].map(String::from));
    a
}

/// Where the complete JPEG at the start of `buf` ends, or `None` while it
/// isn't all there. Walks the marker segments, and scans the entropy-coded
/// data after each start of scan for the next marker (a `0xFF` that isn't
/// stuffing or a restart marker).
pub fn jpeg_end(buf: &[u8]) -> Option<usize> {
    if buf.len() < 2 || buf[0..2] != [0xFF, 0xD8] {
        return None;
    }
    let mut i = 2;
    loop {
        // Fill bytes before a marker.
        while *buf.get(i)? == 0xFF && *buf.get(i + 1)? == 0xFF {
            i += 1;
        }
        if *buf.get(i)? != 0xFF {
            return None;
        }
        let marker = *buf.get(i + 1)?;
        match marker {
            0xD9 => return Some(i + 2),
            0x01 | 0xD0..=0xD7 => i += 2,
            _ => {
                let len = usize::from(u16::from_be_bytes([*buf.get(i + 2)?, *buf.get(i + 3)?]));
                i += 2 + len;
                if marker == 0xDA {
                    // Entropy-coded data up to the next real marker.
                    loop {
                        if *buf.get(i)? == 0xFF {
                            let next = *buf.get(i + 1)?;
                            if next != 0x00 && !(0xD0..=0xD7).contains(&next) {
                                break;
                            }
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                }
            }
        }
    }
}

/// The path a proxy is written under until it's complete.
pub fn part_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// Writes a proxy file.
pub struct ProxyWriter {
    file: BufWriter<File>,
    path: PathBuf,
    index: Vec<IndexEntry>,
    offset: u64,
}

impl ProxyWriter {
    /// Starts `path`'s `.part` file.
    pub fn create(path: &Path, size: [u32; 2]) -> Result<Self, String> {
        let part = part_path(path);
        let file = File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        let mut file = BufWriter::new(file);
        let header = [&MAGIC[..], &size[0].to_le_bytes(), &size[1].to_le_bytes()].concat();
        file.write_all(&header).map_err(|e| e.to_string())?;
        Ok(Self {
            file,
            path: path.to_path_buf(),
            index: Vec::new(),
            offset: header.len() as u64,
        })
    }

    pub fn push(&mut self, pts: f64, jpeg: &[u8]) -> Result<(), String> {
        let len = u32::try_from(jpeg.len()).map_err(|_| "a proxy frame is too big")?;
        self.file.write_all(jpeg).map_err(|e| e.to_string())?;
        self.index.push(IndexEntry {
            pts,
            offset: self.offset,
            len,
        });
        self.offset += u64::from(len);
        Ok(())
    }

    /// Writes the index and gives the file its final name.
    pub fn finish(mut self) -> Result<(), String> {
        let mut tail = Vec::with_capacity(8 + self.index.len() * ENTRY + 16);
        tail.extend((self.index.len() as u64).to_le_bytes());
        for e in &self.index {
            tail.extend(e.pts.to_le_bytes());
            tail.extend(e.offset.to_le_bytes());
            tail.extend(e.len.to_le_bytes());
        }
        tail.extend(self.offset.to_le_bytes());
        tail.extend(END);
        self.file.write_all(&tail).map_err(|e| e.to_string())?;
        self.file.flush().map_err(|e| e.to_string())?;
        drop(self.file);
        std::fs::rename(part_path(&self.path), &self.path).map_err(|e| e.to_string())
    }
}

/// Makes the proxy of `file` at `out`, counting the frames done in
/// `progress`. Returns `Ok(false)` when `cancel` stopped it; the partial
/// file is removed then, and on failure.
pub fn make_proxy(
    ffmpeg: &Path,
    file: &Path,
    info: &VideoInfo,
    out: &Path,
    progress: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<bool, String> {
    let result = write_proxy(ffmpeg, file, info, out, progress, cancel);
    if !matches!(result, Ok(true)) {
        let _ = std::fs::remove_file(part_path(out));
    }
    result
}

fn write_proxy(
    ffmpeg: &Path,
    file: &Path,
    info: &VideoInfo,
    out: &Path,
    progress: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<bool, String> {
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut writer = ProxyWriter::create(out, proxy_size(info.width, info.height))?;
    // In the background: playing the preview while a proxy is made must
    // stay smooth (it took most of the CPU at normal priority).
    let mut child = background_command(ffmpeg)
        .args(proxy_args(
            info,
            &file.to_string_lossy(),
            background_threads(),
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't start {}: {e}", ffmpeg.display()))?;
    let stderr = child
        .stderr
        .take()
        .map(StderrTail::collect)
        .unwrap_or_default();
    let mut stdout = child.stdout.take().ok_or("ffmpeg has no output")?;
    let mut buf: Vec<u8> = Vec::with_capacity(1 << 20);
    let mut chunk = vec![0; 1 << 16];
    let mut written = 0;
    let stopped = loop {
        if cancel.load(Ordering::Relaxed) {
            break true;
        }
        let n = stdout.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            break false;
        }
        buf.extend_from_slice(&chunk[..n]);
        let mut start = 0;
        while let Some(len) = jpeg_end(&buf[start..]) {
            // More frames than timestamps: the extra ones are dropped.
            if let Some(&pts) = info.pts.get(written) {
                writer.push(pts, &buf[start..start + len])?;
                written += 1;
                progress.store(written as u64, Ordering::Relaxed);
            }
            start += len;
        }
        buf.drain(..start);
    };
    if stopped {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(false);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() || written == 0 {
        return Err(format!("ffmpeg failed ({status}): {}", stderr.text()));
    }
    writer.finish()?;
    Ok(true)
}

/// Reads frames from a complete proxy file.
pub struct ProxyReader {
    file: BufReader<File>,
    size: [u32; 2],
    index: Vec<IndexEntry>,
    pts: Arc<[f64]>,
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or_default())
}

impl ProxyReader {
    pub fn open(path: &Path) -> Result<Self, String> {
        let fail = |e: &dyn std::fmt::Display| format!("proxy {}: {e}", path.display());
        let mut file = File::open(path).map_err(|e| fail(&e))?;
        let mut header = [0; 16];
        file.read_exact(&mut header).map_err(|e| fail(&e))?;
        if &header[..8] != MAGIC {
            return Err(fail(&"not a proxy file"));
        }
        let size = [0, 1].map(|i| {
            let at = 8 + i * 4;
            u32::from_le_bytes(header[at..at + 4].try_into().unwrap_or_default())
        });
        let len = file.seek(SeekFrom::End(0)).map_err(|e| fail(&e))?;
        if len < 32 {
            return Err(fail(&"truncated"));
        }
        let mut footer = [0; 16];
        file.seek(SeekFrom::End(-16)).map_err(|e| fail(&e))?;
        file.read_exact(&mut footer).map_err(|e| fail(&e))?;
        if &footer[8..] != END {
            return Err(fail(&"truncated"));
        }
        let at = u64_at(&footer, 0);
        if at + 8 > len - 16 {
            return Err(fail(&"bad index"));
        }
        let mut table = vec![0; (len - 16 - at) as usize];
        file.seek(SeekFrom::Start(at)).map_err(|e| fail(&e))?;
        file.read_exact(&mut table).map_err(|e| fail(&e))?;
        let count = u64_at(&table, 0) as usize;
        if table.len() != 8 + count * ENTRY {
            return Err(fail(&"bad index"));
        }
        let index: Vec<IndexEntry> = table[8..]
            .as_chunks::<ENTRY>()
            .0
            .iter()
            .map(|c| IndexEntry {
                pts: f64::from_le_bytes(c[0..8].try_into().unwrap_or_default()),
                offset: u64_at(c, 8),
                len: u32::from_le_bytes(c[16..20].try_into().unwrap_or_default()),
            })
            .collect();
        if index.iter().any(|e| e.offset + u64::from(e.len) > at) {
            return Err(fail(&"bad index"));
        }
        let pts = index.iter().map(|e| e.pts).collect();
        Ok(Self {
            file: BufReader::new(file),
            size,
            index,
            pts,
        })
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Every frame's timestamp, in seconds from the first.
    pub fn pts(&self) -> &Arc<[f64]> {
        &self.pts
    }

    /// The index entry of the frame shown at source time `t`
    /// ([`mvs_core::video::frame_index`]).
    pub fn entry_at(&self, t: f64) -> Option<(usize, IndexEntry)> {
        let i = mvs_core::video::frame_index(&self.pts, t)?;
        Some((i, self.index[i]))
    }

    /// The JPEG bytes of frame `index`.
    pub fn jpeg(&mut self, index: usize) -> Result<Vec<u8>, String> {
        let e = *self.index.get(index).ok_or("no such proxy frame")?;
        let mut bytes = vec![0; e.len as usize];
        self.file
            .seek(SeekFrom::Start(e.offset))
            .and_then(|_| self.file.read_exact(&mut bytes))
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }
}

impl VideoSource for ProxyReader {
    fn frame(&mut self, index: usize) -> Result<VideoFrame, String> {
        let index = index.min(self.index.len().saturating_sub(1));
        let bytes = self.jpeg(index)?;
        let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
            .map_err(|e| format!("proxy frame {index}: {e}"))?
            .into_rgba8();
        Ok(VideoFrame {
            index,
            size: [img.width(), img.height()],
            pixels: Arc::new(img.into_raw()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(w: u32, h: u32, shade: u8) -> Vec<u8> {
        let px: Vec<u8> = (0..w * h)
            .flat_map(|i| [shade, (i % 251) as u8, 255 - shade])
            .collect();
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
            .encode(&px, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        out
    }

    #[test]
    fn splits_a_stream_of_jpegs() {
        let (a, b) = (jpeg(16, 8, 10), jpeg(16, 8, 200));
        let stream = [a.clone(), b.clone()].concat();
        assert_eq!(jpeg_end(&stream), Some(a.len()));
        assert_eq!(jpeg_end(&stream[a.len()..]), Some(b.len()));
        // Incomplete: not yet.
        assert_eq!(jpeg_end(&a[..a.len() - 1]), None);
        assert_eq!(jpeg_end(&a[..3]), None);
        assert_eq!(jpeg_end(b"junk"), None);
    }

    #[test]
    fn sizes_are_half_and_even() {
        assert_eq!(proxy_size(1920, 1080), [960, 540]);
        assert_eq!(proxy_size(1278, 718), [638, 358]);
        assert_eq!(proxy_size(2, 1), [2, 2]);
    }

    #[test]
    fn proxy_jobs_cap_their_threads() {
        let info = crate::probe::parse(
            r#"{"packets": [{"pts_time": "0"}], "streams": [{"width": 64, "height": 36}]}"#,
        )
        .unwrap();
        let a = proxy_args(&info, "a.mp4", 3);
        let input = a.iter().position(|x| x == "-i").unwrap();
        let at = |flag: &str| {
            a.iter()
                .enumerate()
                .filter(|(_, x)| *x == flag)
                .map(|(i, _)| (i, a[i + 1].as_str()))
                .collect::<Vec<_>>()
        };
        let threads = at("-threads");
        assert_eq!(threads.len(), 2, "the decoder's and the encoder's");
        assert!(threads[0].0 < input && threads[1].0 > input);
        assert!(threads.iter().all(|(_, n)| *n == "3"));
        assert_eq!(at("-filter_threads")[0].1, "3");
        assert!(proxy_args(&info, "a.mp4", 0).contains(&"1".to_string()));
    }

    #[test]
    fn the_proxy_filter_converts_like_the_original() {
        let f = proxy_filter(&ColorTags::default(), [960, 540]);
        assert!(f.starts_with("scale=960:540:"), "{f}");
        assert!(f.contains("in_color_matrix=bt709:in_range=tv:out_range=pc,format=rgb24"));
        assert!(f.ends_with("format=yuvj420p"));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-proxies")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn writes_and_reads_back_by_index() {
        let path = scratch("roundtrip").join("a.mvsproxy");
        let frames: Vec<Vec<u8>> = (0..4).map(|i| jpeg(16, 8, i * 60)).collect();
        let pts = [0.0, 0.016, 0.05, 0.1];
        let mut w = ProxyWriter::create(&path, [16, 8]).unwrap();
        for (t, f) in pts.iter().zip(&frames) {
            w.push(*t, f).unwrap();
        }
        assert!(
            ProxyReader::open(&path).is_err(),
            "not readable until finished"
        );
        w.finish().unwrap();
        assert!(!part_path(&path).exists());
        let mut r = ProxyReader::open(&path).unwrap();
        assert_eq!(r.size(), [16, 8]);
        assert_eq!(&r.pts()[..], &pts);
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(&r.jpeg(i).unwrap(), f);
        }
        // Lookup by source time, with a variable frame rate.
        assert_eq!(r.entry_at(0.03).map(|e| e.0), Some(1));
        assert_eq!(r.entry_at(0.05).map(|e| e.0), Some(2));
        assert_eq!(r.entry_at(5.0).map(|e| e.0), Some(3));
        let f = r.frame(2).unwrap();
        assert_eq!((f.index, f.size, f.pixels.len()), (2, [16, 8], 16 * 8 * 4));
        assert!(r.frame(99).is_ok(), "past the end: the last frame");
    }

    #[test]
    fn refuses_truncated_files() {
        let path = scratch("truncated").join("a.mvsproxy");
        let mut w = ProxyWriter::create(&path, [16, 8]).unwrap();
        w.push(0.0, &jpeg(16, 8, 0)).unwrap();
        w.finish().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() - 3]).unwrap();
        assert!(ProxyReader::open(&path).is_err());
        std::fs::write(&path, b"MVSPRXY1").unwrap();
        assert!(ProxyReader::open(&path).is_err());
    }
}
