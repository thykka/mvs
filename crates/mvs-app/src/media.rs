//! Font files for text layers, and [`Media`], which hands the renderer the
//! loaded images and fonts.
//!
//! Font files are small, so they're read on the UI thread when a layer starts
//! using one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use mvs_core::media_path;
use mvs_core::project::{Content, FontRef, Project, TextContent};
use mvs_render::image_layer::ImageTexture;
use mvs_render::scene::MediaSource;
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

/// The app's loaded media, as the renderer sees it.
pub struct Media<'a> {
    pub images: &'a ImageCache,
    pub fonts: &'a FontFiles,
}

impl MediaSource for Media<'_> {
    fn image(&self, stored_path: &str) -> Option<Arc<ImageTexture>> {
        self.images.image(stored_path)
    }

    fn font(&self, stored_path: &str) -> Option<Arc<Vec<u8>>> {
        self.fonts.font(stored_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::{Layer, LayerId};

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
