//! Font files for text layers, script files for script layers, and
//! [`Media`], which hands the renderer the loaded images, fonts, scripts
//! and video frames.
//!
//! Font and script files are small, so they're read on the UI thread when a
//! layer starts using one. Script files are watched: saving one reads it
//! again, and the pipeline hot-reloads the new text
//! (`features/script-runtime.md` → Hot reload). So are the files scripts
//! load (`load_image`), which their workers read themselves: saving one is
//! reported to the pipeline, which reloads the scripts that use it
//! (`features/script-drawing.md` → Text and images).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use mvs_core::media_path;
use mvs_core::project::{Content, FontRef, LayerId, Project, ScriptContent, TextContent};
use mvs_render::MediaSource;
use mvs_render::image_layer::ImageTexture;
use mvs_render::text::load_font_file;

use crate::images::ImageCache;
use crate::videos::VideoFiles;

#[derive(Default)]
pub struct FontFiles {
    /// By resolved path. `None`: couldn't be loaded (reported once; not
    /// retried until a layer stops and starts using it).
    entries: BTreeMap<String, Option<Arc<Vec<u8>>>>,
    base_dir: String,
    /// Bumped whenever the set of loaded fonts changes, so the preview knows
    /// to draw the frame again.
    version: u64,
}

/// The resolved paths of every text layer's font file.
fn wanted(project: &Project, base_dir: &str) -> BTreeSet<String> {
    project
        .layers
        .iter()
        .filter_map(|l| match &l.content {
            Content::Text(TextContent {
                font: FontRef::File(path),
                ..
            }) if !path.is_empty() => Some(media_path::resolve(base_dir, path)),
            _ => None,
        })
        .collect()
}

impl FontFiles {
    /// Loads the font files `project` uses and drops the ones it no longer
    /// does. Relative paths resolve against `base_dir`. Returns an error
    /// message per file that couldn't be loaded.
    pub fn sync(&mut self, project: &Project, base_dir: &Path) -> Vec<String> {
        self.sync_with(project, base_dir, |path| load_font_file(Path::new(path)))
    }

    fn sync_with(
        &mut self,
        project: &Project,
        base_dir: &Path,
        load: impl Fn(&str) -> Result<Vec<u8>, String>,
    ) -> Vec<String> {
        let base_dir = base_dir.to_string_lossy().into_owned();
        let wanted = wanted(project, &base_dir);
        self.base_dir = base_dir;
        let before = self.entries.len();
        self.entries.retain(|path, _| wanted.contains(path));
        if self.entries.len() != before {
            self.version += 1;
        }
        let mut errors = Vec::new();
        for path in wanted {
            if self.entries.contains_key(&path) {
                continue;
            }
            let loaded = match load(&path) {
                Ok(data) => Some(Arc::new(data)),
                Err(e) => {
                    errors.push(format!("Couldn't load the font {path}: {e}"));
                    None
                }
            };
            self.entries.insert(path, loaded);
            self.version += 1;
        }
        errors
    }

    fn font(&self, stored: &str) -> Option<Arc<Vec<u8>>> {
        if stored.is_empty() {
            return None;
        }
        self.entries
            .get(&media_path::resolve(&self.base_dir, stored))?
            .clone()
    }

    /// Changes whenever the set of loaded fonts does.
    pub fn version(&self) -> u64 {
        self.version
    }
}

/// The resolved paths of every script layer's file, and of every user
/// shader file.
fn wanted_scripts(project: &Project, base_dir: &str) -> BTreeSet<String> {
    project
        .layers
        .iter()
        .filter_map(|l| match &l.content {
            Content::Script(ScriptContent { path, .. }) if !path.is_empty() => {
                Some(media_path::resolve(base_dir, path))
            }
            other => other
                .user_shader()
                .map(|path| media_path::resolve(base_dir, path)),
        })
        .collect()
}

/// The text of every script file and user shader file the project uses,
/// kept current by a file watcher: a save hot-reloads either
/// (`features/filter-layers.md` → Loading, errors and hot reload).
pub struct ScriptFiles {
    /// By resolved path: the text, or why it couldn't be read.
    entries: BTreeMap<String, Result<Arc<str>, String>>,
    base_dir: String,
    /// Bumped whenever a script's text changes.
    version: u64,
    watcher: Option<RecommendedWatcher>,
    /// The folders watched: editors often save by replacing the file, which
    /// a watch on the file itself would lose.
    watched: BTreeSet<PathBuf>,
    /// The paths of each change in a watched folder.
    events: Option<Receiver<Vec<PathBuf>>>,
    /// The files scripts load, as the pipeline reports them.
    assets: BTreeSet<PathBuf>,
    /// Those of them changed since the last [`ScriptFiles::take_changed_assets`].
    changed_assets: BTreeSet<PathBuf>,
}

impl ScriptFiles {
    /// Watches script files, and repaints `ctx` when one changes. Without a
    /// context (tests), nothing is watched.
    pub fn new(ctx: Option<egui::Context>) -> Self {
        let (tx, rx) = channel();
        let watcher = ctx.and_then(|ctx| {
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if let Ok(e) = event
                    && !e.kind.is_access()
                {
                    let _ = tx.send(e.paths);
                    ctx.request_repaint();
                }
            })
            .ok()
        });
        Self {
            entries: BTreeMap::new(),
            base_dir: String::new(),
            version: 0,
            events: watcher.as_ref().map(|_| rx),
            watcher,
            watched: BTreeSet::new(),
            assets: BTreeSet::new(),
            changed_assets: BTreeSet::new(),
        }
    }

    /// Reads the script files `project` uses (and, after a change in a
    /// watched folder, reads them all again) and drops the ones it no longer
    /// uses. `assets` are the files the scripts load: their folders are
    /// watched too, and their changes kept for
    /// [`ScriptFiles::take_changed_assets`]. Returns an error message per
    /// file that couldn't be read.
    pub fn sync(
        &mut self,
        project: &Project,
        base_dir: &Path,
        assets: BTreeSet<PathBuf>,
    ) -> Vec<String> {
        let events: Vec<PathBuf> = self
            .events
            .as_ref()
            .map(|rx| rx.try_iter().flatten().collect())
            .unwrap_or_default();
        let changed = !events.is_empty();
        self.note_changes(assets, &events);
        let errors = self.sync_with(project, base_dir, changed, |path| {
            std::fs::read_to_string(path).map_err(|e| e.to_string())
        });
        self.watch();
        errors
    }

    /// Keeps the changed paths that are assets.
    fn note_changes(&mut self, assets: BTreeSet<PathBuf>, changed: &[PathBuf]) {
        self.assets = assets;
        let hits = changed.iter().filter(|p| self.assets.contains(*p));
        self.changed_assets.extend(hits.cloned());
    }

    /// The asset files changed since the last call.
    pub fn take_changed_assets(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.changed_assets)
            .into_iter()
            .collect()
    }

    fn sync_with(
        &mut self,
        project: &Project,
        base_dir: &Path,
        reread: bool,
        read: impl Fn(&str) -> Result<String, String>,
    ) -> Vec<String> {
        let base_dir = base_dir.to_string_lossy().into_owned();
        let wanted = wanted_scripts(project, &base_dir);
        self.base_dir = base_dir;
        let before = self.entries.len();
        self.entries.retain(|path, _| wanted.contains(path));
        if self.entries.len() != before {
            self.version += 1;
        }
        let mut errors = Vec::new();
        for path in wanted {
            let known = self.entries.get(&path);
            if known.is_some() && !reread {
                continue;
            }
            match read(&path) {
                Ok(text) => {
                    let same = matches!(known, Some(Ok(old)) if **old == *text);
                    if !same {
                        self.entries.insert(path, Ok(Arc::from(text)));
                        self.version += 1;
                    }
                }
                // Mid-save, the file can be missing for a moment: keep the
                // text already read.
                Err(_) if matches!(known, Some(Ok(_))) => {}
                Err(e) => {
                    if known.is_none() {
                        let what = if path.ends_with(".wgsl") {
                            "shader file"
                        } else {
                            "script"
                        };
                        errors.push(format!("Couldn't read the {what} {path}: {e}"));
                    }
                    if !matches!(known, Some(Err(old)) if *old == e) {
                        self.entries.insert(path, Err(e));
                        self.version += 1;
                    }
                }
            }
        }
        errors
    }

    /// Watches the folder of every script and asset in use, and only those.
    fn watch(&mut self) {
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        let dirs: BTreeSet<PathBuf> = self
            .entries
            .keys()
            .map(Path::new)
            .chain(self.assets.iter().map(PathBuf::as_path))
            .filter_map(|p| p.parent().map(Path::to_path_buf))
            .collect();
        for gone in self.watched.difference(&dirs) {
            let _ = watcher.unwatch(gone);
        }
        self.watched.retain(|d| dirs.contains(d));
        for dir in dirs {
            if !self.watched.contains(&dir)
                && watcher.watch(&dir, RecursiveMode::NonRecursive).is_ok()
            {
                self.watched.insert(dir);
            }
        }
    }

    fn entry(&self, stored: &str) -> Option<&Result<Arc<str>, String>> {
        if stored.is_empty() {
            return None;
        }
        self.entries
            .get(&media_path::resolve(&self.base_dir, stored))
    }

    pub fn script(&self, stored: &str) -> Option<Arc<str>> {
        self.entry(stored)?.as_ref().ok().cloned()
    }

    /// A script's folder, which its `load_image` paths are relative to.
    pub fn dir(&self, stored: &str) -> Option<PathBuf> {
        if stored.is_empty() {
            return None;
        }
        let path = media_path::resolve(&self.base_dir, stored);
        Path::new(&path).parent().map(Path::to_path_buf)
    }

    /// Why a file couldn't be read, for the UI: `kind` names it, such as
    /// `script` or `shader`.
    pub fn error(&self, stored: &str, kind: &str) -> Option<String> {
        self.read_error(stored)
            .map(|e| format!("the {kind} file couldn't be read: {e}"))
    }

    /// Why a file couldn't be read, as the OS said it.
    fn read_error(&self, stored: &str) -> Option<String> {
        self.entry(stored)?.as_ref().err().cloned()
    }

    /// Changes whenever a script's text does.
    pub fn version(&self) -> u64 {
        self.version
    }
}

/// The app's loaded media, as the renderer sees it.
pub struct Media<'a> {
    pub images: &'a ImageCache,
    pub fonts: &'a FontFiles,
    pub scripts: &'a ScriptFiles,
    pub videos: &'a VideoFiles,
}

impl MediaSource for Media<'_> {
    fn image(&self, stored_path: &str) -> Option<Arc<ImageTexture>> {
        self.images.image(stored_path)
    }

    fn font(&self, stored_path: &str) -> Option<Arc<Vec<u8>>> {
        self.fonts.font(stored_path)
    }

    fn script(&self, stored_path: &str) -> Option<Arc<str>> {
        self.scripts.script(stored_path)
    }

    fn script_dir(&self, stored_path: &str) -> Option<PathBuf> {
        self.scripts.dir(stored_path)
    }

    fn shader(&self, stored_path: &str) -> Option<Arc<str>> {
        self.scripts.script(stored_path)
    }

    fn video(&self, layer: LayerId, stored_path: &str, t: f64) -> Option<Arc<ImageTexture>> {
        self.videos.frame(layer, stored_path, t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::{Layer, LayerId};
    use std::cell::RefCell;

    fn scripts(paths: &[&str]) -> Project {
        let mut p = Project::default();
        for (i, path) in paths.iter().enumerate() {
            let s = ScriptContent {
                path: path.to_string(),
                ..ScriptContent::default()
            };
            p.layers.push(Layer::new(
                LayerId(i as u64 + 1),
                "s",
                0,
                Content::Script(s),
            ));
        }
        p
    }

    #[test]
    fn script_files_reread_on_change_and_keep_text_mid_save() {
        let disk = RefCell::new(BTreeMap::from([
            ("/proj/a.lua".to_string(), Ok("a1".to_string())),
            ("/proj/b.lua".to_string(), Err("gone".to_string())),
        ]));
        let read = |p: &str| disk.borrow()[p].clone();
        let mut s = ScriptFiles::new(None);
        let dir = Path::new("/proj");
        let p = scripts(&["a.lua", "b.lua"]);
        let errors = s.sync_with(&p, dir, false, read);
        assert_eq!(errors, ["Couldn't read the script /proj/b.lua: gone"]);
        assert_eq!(s.script("a.lua").as_deref(), Some("a1"));
        assert!(s.error("b.lua", "script").unwrap().contains("gone"));
        let v = s.version();
        // A change elsewhere: same text, same version, same Arc.
        let before = s.script("a.lua").unwrap();
        assert!(s.sync_with(&p, dir, true, read).is_empty(), "reported once");
        assert_eq!(s.version(), v);
        assert!(Arc::ptr_eq(&before, &s.script("a.lua").unwrap()));
        // A save.
        disk.borrow_mut()
            .insert("/proj/a.lua".into(), Ok("a2".into()));
        s.sync_with(&p, dir, true, read);
        assert_eq!(s.script("a.lua").as_deref(), Some("a2"));
        assert!(s.version() > v);
        // Mid-save the file is briefly missing: the text stays.
        disk.borrow_mut()
            .insert("/proj/a.lua".into(), Err("missing".into()));
        s.sync_with(&p, dir, true, read);
        assert_eq!(s.script("a.lua").as_deref(), Some("a2"));
        // Dropped when no layer uses it.
        s.sync_with(&scripts(&["b.lua"]), dir, false, read);
        assert!(s.script("a.lua").is_none());
        assert_eq!(s.dir("sub/b.lua"), Some(PathBuf::from("/proj/sub")));
    }

    /// User shader files are read and watched with the scripts.
    #[test]
    fn shader_files_are_read_with_the_scripts() {
        use mvs_core::project::{FilterContent, ShaderContent};
        let mut p = scripts(&["a.lua"]);
        let filter = Content::Filter(FilterContent {
            source: "fx/warp.wgsl".into(),
            ..FilterContent::default()
        });
        let shader = Content::Shader(ShaderContent {
            source: "fx/plasma.wgsl".into(),
            ..ShaderContent::default()
        });
        p.layers.push(Layer::new(LayerId(8), "f", 0, filter));
        p.layers.push(Layer::new(LayerId(9), "s", 0, shader));
        let mut s = ScriptFiles::new(None);
        let errors = s.sync_with(&p, Path::new("/proj"), false, |path| {
            if path.ends_with("plasma.wgsl") {
                Err("gone".into())
            } else {
                Ok(path.to_string())
            }
        });
        assert_eq!(
            errors,
            ["Couldn't read the shader file /proj/fx/plasma.wgsl: gone"]
        );
        let media = Media {
            images: &ImageCache::default(),
            fonts: &FontFiles::default(),
            scripts: &s,
            videos: &VideoFiles::new(None),
        };
        assert_eq!(
            media.shader("fx/warp.wgsl").as_deref(),
            Some("/proj/fx/warp.wgsl")
        );
        assert_eq!(s.read_error("fx/plasma.wgsl").as_deref(), Some("gone"));
    }

    #[test]
    fn changed_assets_are_kept_until_taken() {
        let mut s = ScriptFiles::new(None);
        let (a, b) = (PathBuf::from("/proj/a.png"), PathBuf::from("/proj/b.png"));
        let assets = BTreeSet::from([a.clone(), b.clone()]);
        s.note_changes(assets.clone(), &[a.clone(), PathBuf::from("/proj/x.lua")]);
        s.note_changes(assets, std::slice::from_ref(&a));
        assert_eq!(s.take_changed_assets(), [a]);
        assert!(s.take_changed_assets().is_empty());
        // No longer an asset: not reported.
        s.note_changes(BTreeSet::new(), &[b]);
        assert!(s.take_changed_assets().is_empty());
    }

    fn project(fonts: &[&str]) -> Project {
        let mut p = Project::default();
        for (i, path) in fonts.iter().enumerate() {
            let text = TextContent {
                font: FontRef::File(path.to_string()),
                ..TextContent::default()
            };
            p.layers.push(Layer::new(
                LayerId(i as u64 + 1),
                "t",
                0,
                Content::Text(text),
            ));
        }
        let family = Content::Text(TextContent::default());
        p.layers.push(Layer::new(LayerId(99), "f", 0, family));
        p
    }

    #[test]
    fn loads_used_fonts_once_and_drops_unused_ones() {
        let mut fonts = FontFiles::default();
        let dir = Path::new("/proj");
        let load = |path: &str| {
            if path.ends_with("bad.ttf") {
                Err("broken".to_string())
            } else {
                Ok(path.as_bytes().to_vec())
            }
        };
        let errors = fonts.sync_with(&project(&["a.ttf", "bad.ttf", "a.ttf"]), dir, load);
        assert_eq!(errors, ["Couldn't load the font /proj/bad.ttf: broken"]);
        assert_eq!(fonts.font("a.ttf").unwrap().as_slice(), b"/proj/a.ttf");
        assert!(fonts.font("bad.ttf").is_none());
        let v = fonts.version();
        // Already loaded or failed: nothing is read or reported again.
        let errors = fonts.sync_with(&project(&["a.ttf", "bad.ttf"]), dir, |_| {
            panic!("read again")
        });
        assert!(errors.is_empty());
        assert_eq!(fonts.version(), v);
        fonts.sync_with(&project(&["bad.ttf"]), dir, load);
        assert!(fonts.font("a.ttf").is_none());
        assert!(fonts.version() > v);
    }
}
