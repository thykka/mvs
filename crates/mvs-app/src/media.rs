//! Font files for text layers, script files for script layers, and
//! [`Media`], which hands the renderer the loaded images, fonts and scripts.
//!
//! Font and script files are small, so they're read on the UI thread when a
//! layer starts using one. Script files are watched: saving one reads it
//! again, and the pipeline hot-reloads the new text
//! (`features/script-runtime.md` → Hot reload).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use mvs_core::media_path;
use mvs_core::project::{Content, FontRef, Project, ScriptContent, TextContent};
use mvs_render::MediaSource;
use mvs_render::image_layer::ImageTexture;
use mvs_render::text::load_font_file;

use crate::images::ImageCache;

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

/// The resolved paths of every script layer's file.
fn wanted_scripts(project: &Project, base_dir: &str) -> BTreeSet<String> {
    project
        .layers
        .iter()
        .filter_map(|l| match &l.content {
            Content::Script(ScriptContent { path, .. }) if !path.is_empty() => {
                Some(media_path::resolve(base_dir, path))
            }
            _ => None,
        })
        .collect()
}

/// The text of every script file the project uses, kept current by a file
/// watcher.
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
    /// Any change in a watched folder.
    events: Option<Receiver<()>>,
}

impl ScriptFiles {
    /// Watches script files, and repaints `ctx` when one changes. Without a
    /// context (tests), nothing is watched.
    pub fn new(ctx: Option<egui::Context>) -> Self {
        let (tx, rx) = channel();
        let watcher = ctx.and_then(|ctx| {
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if event.is_ok_and(|e| !e.kind.is_access()) {
                    let _ = tx.send(());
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
        }
    }

    /// Reads the script files `project` uses (and, after a change in a
    /// watched folder, reads them all again) and drops the ones it no longer
    /// uses. Returns an error message per file that couldn't be read.
    pub fn sync(&mut self, project: &Project, base_dir: &Path) -> Vec<String> {
        let changed = self
            .events
            .as_ref()
            .is_some_and(|rx| rx.try_iter().count() > 0);
        let errors = self.sync_with(project, base_dir, changed, |path| {
            std::fs::read_to_string(path).map_err(|e| e.to_string())
        });
        self.watch();
        errors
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
                        errors.push(format!("Couldn't read the script {path}: {e}"));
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

    /// Watches the folder of every script in use, and only those.
    fn watch(&mut self) {
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        let dirs: BTreeSet<PathBuf> = self
            .entries
            .keys()
            .filter_map(|p| Path::new(p).parent().map(Path::to_path_buf))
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

    /// Why a script file couldn't be read.
    pub fn error(&self, stored: &str) -> Option<String> {
        match self.entry(stored)? {
            Ok(_) => None,
            Err(e) => Some(format!("the script file couldn't be read: {e}")),
        }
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
        assert!(s.error("b.lua").unwrap().contains("gone"));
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
