//! App settings, not part of any project (`project-model.md` → App
//! settings): `%APPDATA%/mvs/settings.json` on Windows, the user config
//! folder elsewhere.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::preview::PreviewSize;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The ffmpeg executable. `None`: `ffmpeg` on PATH. ffprobe is looked
    /// for next to it.
    pub ffmpeg: Option<PathBuf>,
    /// The layer panel's width, in points.
    pub layer_panel_width: f32,
    /// The layer list's height above the inspector, in points.
    pub layer_list_height: f32,
    /// Whether holding the playhead repeats the audio there.
    pub loop_scrub: bool,
    /// The looping snippet's length in frames.
    pub loop_frames: u32,
    /// The proxy cache's soft cap, in GB (`video-layer.md` → Proxies).
    pub proxy_cap_gb: u32,
    /// How big the preview is shown.
    pub preview_size: PreviewSize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ffmpeg: None,
            layer_panel_width: 360.0,
            layer_list_height: 240.0,
            loop_scrub: true,
            loop_frames: 2,
            proxy_cap_gb: 20,
            preview_size: PreviewSize::Fit,
        }
    }
}

impl Settings {
    /// The proxy cache cap in bytes.
    pub fn proxy_cap_bytes(&self) -> u64 {
        u64::from(self.proxy_cap_gb) * 1_000_000_000
    }

    /// The ffmpeg to run: the set path, or `ffmpeg` looked up on PATH.
    pub fn ffmpeg_command(&self) -> PathBuf {
        self.ffmpeg.clone().unwrap_or_else(|| {
            default_ffmpeg(std::env::var_os("PATH").as_deref(), FALLBACK_FFMPEG, |p| {
                p.is_file()
            })
        })
    }
}

/// Where ffmpeg is looked for when PATH has none. An app opened from the
/// macOS Finder gets a PATH without Homebrew's folders, so there it's
/// Homebrew's ffmpeg: Apple Silicon's prefix, then Intel's.
#[cfg(target_os = "macos")]
const FALLBACK_FFMPEG: &[&str] = &["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"];
#[cfg(not(target_os = "macos"))]
const FALLBACK_FFMPEG: &[&str] = &[];

/// `ffmpeg`, to be looked up on PATH, unless `path` has none and one of
/// `fallbacks` exists.
fn default_ffmpeg(
    path: Option<&std::ffi::OsStr>,
    fallbacks: &[&str],
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    let on_path =
        path.is_some_and(|p| std::env::split_paths(p).any(|dir| exists(&dir.join("ffmpeg"))));
    if !on_path && let Some(found) = fallbacks.iter().map(Path::new).find(|f| exists(f)) {
        return found.to_path_buf();
    }
    PathBuf::from("ffmpeg")
}

/// The settings file, if the platform says where config goes.
pub fn settings_path() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.map(|b| b.join("mvs").join("settings.json"))
}

/// Reads `path`. A missing file gives the defaults; an unreadable one the
/// defaults and a warning. Unknown fields are ignored and missing ones
/// take their defaults.
pub fn load(path: &Path) -> (Settings, Option<String>) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Settings::default(), None),
        Err(e) => return (Settings::default(), Some(unreadable(path, &e))),
    };
    match serde_json::from_str(&text) {
        Ok(s) => (sanitized(s), None),
        Err(e) => (Settings::default(), Some(unreadable(path, &e))),
    }
}

fn unreadable(path: &Path, e: &dyn std::fmt::Display) -> String {
    format!(
        "Couldn't read the settings in {} ({e}), so the defaults are used.",
        path.display()
    )
}

/// Values a hand edit could get wrong, brought back in range.
fn sanitized(mut s: Settings) -> Settings {
    let d = Settings::default();
    if !s.layer_panel_width.is_finite() || s.layer_panel_width <= 0.0 {
        s.layer_panel_width = d.layer_panel_width;
    }
    if !s.layer_list_height.is_finite() || s.layer_list_height <= 0.0 {
        s.layer_list_height = d.layer_list_height;
    }
    s.loop_frames = s.loop_frames.clamp(1, 30);
    s.proxy_cap_gb = s.proxy_cap_gb.clamp(1, 1000);
    if s.ffmpeg.as_ref().is_some_and(|p| p.as_os_str().is_empty()) {
        s.ffmpeg = None;
    }
    s
}

/// Writes `settings` to `path`, creating its folder. Writes a temporary
/// file first, so a failed write leaves the old file whole.
pub fn save(path: &Path, settings: &Settings) -> Result<(), String> {
    let fail = |e: &dyn std::fmt::Display| format!("Settings not saved to {}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| fail(&e))?;
    }
    let text = serde_json::to_string_pretty(settings).map_err(|e| fail(&e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text + "\n").map_err(|e| fail(&e))?;
    std::fs::rename(&tmp, path).map_err(|e| fail(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mvs-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_missing_file_gives_the_defaults_quietly() {
        let dir = temp_dir("missing");
        assert_eq!(
            load(&dir.join("settings.json")),
            (Settings::default(), None)
        );
    }

    #[test]
    fn round_trips_through_a_new_folder() {
        let dir = temp_dir("round-trip");
        let path = dir.join("mvs").join("settings.json");
        let s = Settings {
            ffmpeg: Some(PathBuf::from(r"C:\tools\ffmpeg.exe")),
            layer_panel_width: 412.5,
            layer_list_height: 300.0,
            loop_scrub: false,
            loop_frames: 4,
            proxy_cap_gb: 50,
            preview_size: PreviewSize::Half,
        };
        save(&path, &s).unwrap();
        assert_eq!(load(&path), (s, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_and_unknown_fields() {
        let dir = temp_dir("partial");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"loop_frames": 5, "from_the_future": 1}"#).unwrap();
        let (s, warning) = load(&path);
        assert_eq!(warning, None);
        assert_eq!(s.loop_frames, 5);
        assert_eq!(s.layer_panel_width, Settings::default().layer_panel_width);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_file_warns_and_gives_the_defaults() {
        let dir = temp_dir("broken");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, "{ not json").unwrap();
        let (s, warning) = load(&path);
        assert_eq!(s, Settings::default());
        assert!(warning.is_some_and(|w| w.contains("defaults")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hand_edits_out_of_range_are_brought_back() {
        let s = sanitized(Settings {
            ffmpeg: Some(PathBuf::new()),
            layer_panel_width: -3.0,
            layer_list_height: f32::NAN,
            loop_scrub: true,
            loop_frames: 0,
            proxy_cap_gb: 0,
            preview_size: PreviewSize::Fit,
        });
        let d = Settings::default();
        assert_eq!(s.ffmpeg, None, "an empty path means PATH");
        assert_eq!(s.layer_panel_width, d.layer_panel_width);
        assert_eq!(s.layer_list_height, d.layer_list_height);
        assert_eq!(s.loop_frames, 1);
        assert_eq!(s.proxy_cap_gb, 1);
    }

    #[test]
    fn ffmpeg_defaults_to_path_lookup() {
        let path = std::ffi::OsString::from("/usr/bin:/opt/homebrew/bin");
        let brew = ["/opt/homebrew/bin/ffmpeg"];
        let has = |files: &'static [&'static str]| {
            move |p: &Path| files.iter().any(|f| p == Path::new(f))
        };
        let ffmpeg = PathBuf::from("ffmpeg");
        // On PATH: looked up there, even with a fallback present.
        let found = default_ffmpeg(Some(&path), &brew, has(&["/opt/homebrew/bin/ffmpeg"]));
        assert_eq!(found, ffmpeg);
        // Not on PATH (Finder's): the first fallback that exists.
        let finder = std::ffi::OsString::from("/usr/bin:/bin");
        let found = default_ffmpeg(Some(&finder), &brew, has(&["/opt/homebrew/bin/ffmpeg"]));
        assert_eq!(found, PathBuf::from("/opt/homebrew/bin/ffmpeg"));
        // Nowhere, or no PATH at all: the bare name, so the error names it.
        assert_eq!(default_ffmpeg(Some(&finder), &brew, has(&[])), ffmpeg);
        assert_eq!(default_ffmpeg(None, &[], has(&[])), ffmpeg);
    }
}
