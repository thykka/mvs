//! Starting ffmpeg and ffprobe.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

/// How many lines of stderr an error shows.
pub const STDERR_LINES: usize = 10;

/// A command for `program` that doesn't flash a console window on Windows.
pub fn command(program: &Path) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW.
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// A command for background work, such as making a proxy: at below-normal
/// priority, so the UI and the decoder the preview is showing get the CPU
/// first. On Windows a process priority class; elsewhere through `nice`,
/// when it's on PATH.
pub fn background_command(program: &Path) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new(program);
        // CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS.
        cmd.creation_flags(0x0800_0000 | 0x0000_4000);
        cmd
    }
    #[cfg(not(windows))]
    {
        match find_on_path("nice") {
            Some(nice) => {
                let mut cmd = Command::new(nice);
                cmd.args(["-n", "10"]).arg(program);
                cmd
            }
            None => Command::new(program),
        }
    }
}

#[cfg(not(windows))]
fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

/// How many threads background work may use: half the cores, at least one,
/// so playback keeps the rest.
pub fn background_threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    (cores / 2).max(1)
}

/// ffprobe next to `ffmpeg`: `ffprobe` on PATH for a bare `ffmpeg`, else
/// the file beside it, with the same extension (`ffprobe.exe`).
pub fn ffprobe_for(ffmpeg: &Path) -> PathBuf {
    let name = match ffmpeg.extension() {
        Some(ext) => format!("ffprobe.{}", ext.to_string_lossy()),
        None => "ffprobe".into(),
    };
    match ffmpeg.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(name),
        _ => PathBuf::from(name),
    }
}

/// The last [`STDERR_LINES`] lines of a process's stderr, collected on a
/// thread as it runs.
#[derive(Clone, Default)]
pub struct StderrTail(Arc<Mutex<VecDeque<String>>>);

impl StderrTail {
    pub fn collect(stderr: impl Read + Send + 'static) -> Self {
        let tail = Self::default();
        let lines = tail.0.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let mut lines = lines.lock().unwrap_or_else(|e| e.into_inner());
                if lines.len() == STDERR_LINES {
                    lines.pop_front();
                }
                lines.push_back(line);
            }
        });
        tail
    }

    pub fn text(&self) -> String {
        let lines = self.0.lock().unwrap_or_else(|e| e.into_inner());
        lines.iter().cloned().collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffprobe_sits_next_to_ffmpeg() {
        assert_eq!(ffprobe_for(Path::new("ffmpeg")), PathBuf::from("ffprobe"));
        assert_eq!(
            ffprobe_for(Path::new("/opt/ff/bin/ffmpeg")),
            PathBuf::from("/opt/ff/bin/ffprobe")
        );
        assert_eq!(
            ffprobe_for(Path::new("C:/ff/ffmpeg.exe")),
            PathBuf::from("C:/ff/ffprobe.exe")
        );
    }
}
