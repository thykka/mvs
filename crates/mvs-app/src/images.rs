//! Image layer media: decodes each image the project uses on a background
//! thread, uploads it once, and keeps it while a layer uses it
//! (`features/compositor.md` → Image layer).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use mvs_core::media_path;
use mvs_core::project::{Content, Project};
use mvs_render::image::{self, ImageData};
use mvs_render::image_layer::ImageTexture;

enum Entry {
    Loading(Receiver<Result<ImageData, String>>),
    Ready(Arc<ImageTexture>),
    /// Reported once; not retried until a layer stops and starts using it.
    /// Holds the reason, for the layer list.
    Failed(String),
}

#[derive(Default)]
pub struct ImageCache {
    /// By resolved path.
    entries: BTreeMap<String, Entry>,
    base_dir: String,
    /// Bumped whenever an image finishes loading, so the preview knows to
    /// draw the frame again.
    version: u64,
}

/// The resolved paths of every image layer's file.
fn wanted(project: &Project, base_dir: &str) -> BTreeSet<String> {
    project
        .layers
        .iter()
        .filter_map(|l| match &l.content {
            Content::Image(img) if !img.path.is_empty() => {
                Some(media_path::resolve(base_dir, &img.path))
            }
            _ => None,
        })
        .collect()
}

impl ImageCache {
    /// Starts loading the images `project` uses and drops the ones it no
    /// longer does. Relative paths resolve against `base_dir`.
    pub fn sync(&mut self, project: &Project, base_dir: &Path) {
        let base_dir = base_dir.to_string_lossy().into_owned();
        let wanted = wanted(project, &base_dir);
        self.base_dir = base_dir;
        let before = self.entries.len();
        self.entries.retain(|path, _| wanted.contains(path));
        if self.entries.len() != before {
            self.version += 1;
        }
        for path in wanted {
            self.entries.entry(path).or_insert_with_key(|path| {
                let (tx, rx) = channel();
                let file = PathBuf::from(path);
                std::thread::spawn(move || {
                    // The receiver may be gone if the layer was removed.
                    let _ = tx.send(image::decode(&file));
                });
                Entry::Loading(rx)
            });
        }
    }

    /// Uploads images that finished decoding. Returns an error message per
    /// image that couldn't be loaded.
    pub fn poll(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<String> {
        let mut errors = Vec::new();
        for (path, entry) in &mut self.entries {
            let Entry::Loading(rx) = entry else {
                continue;
            };
            let done = match rx.try_recv() {
                Ok(Ok(data)) => Entry::Ready(Arc::new(ImageTexture::new(device, queue, &data))),
                Ok(Err(e)) => {
                    errors.push(format!("Couldn't load the image {path}: {e}"));
                    Entry::Failed(e)
                }
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => {
                    errors.push(format!("Couldn't load the image {path}"));
                    Entry::Failed("the decoder stopped".into())
                }
            };
            *entry = done;
            self.version += 1;
        }
        errors
    }
}

impl ImageCache {
    /// The texture for an image layer's stored path, once it's loaded.
    pub fn image(&self, stored: &str) -> Option<Arc<ImageTexture>> {
        if stored.is_empty() {
            return None;
        }
        match self
            .entries
            .get(&media_path::resolve(&self.base_dir, stored))?
        {
            Entry::Ready(texture) => Some(texture.clone()),
            Entry::Loading(_) | Entry::Failed(_) => None,
        }
    }

    /// Why an image layer's stored path can't be used: no file chosen, or
    /// the file couldn't be loaded. `None` while it loads or once it's ready.
    pub fn error(&self, stored: &str) -> Option<String> {
        if stored.is_empty() {
            return Some("no image file chosen".into());
        }
        match self
            .entries
            .get(&media_path::resolve(&self.base_dir, stored))?
        {
            Entry::Failed(e) => Some(format!("can't load {stored}: {e}")),
            Entry::Loading(_) | Entry::Ready(_) => None,
        }
    }
}

impl ImageCache {
    pub fn is_loading(&self) -> bool {
        self.entries
            .values()
            .any(|e| matches!(e, Entry::Loading(_)))
    }

    /// Changes whenever the set of loaded images does.
    pub fn version(&self) -> u64 {
        self.version
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::{ImageContent, Layer, LayerId, ScriptContent};

    fn project(paths: &[&str]) -> Project {
        let mut p = Project::default();
        for (i, path) in paths.iter().enumerate() {
            let img = ImageContent {
                path: path.to_string(),
                ..ImageContent::default()
            };
            p.layers.push(Layer::new(
                LayerId(i as u64 + 1),
                "img",
                0,
                Content::Image(img),
            ));
        }
        let script = Content::Script(ScriptContent::default());
        p.layers.push(Layer::new(LayerId(99), "s", 0, script));
        p
    }

    #[test]
    fn wanted_resolves_image_paths_and_skips_the_rest() {
        let p = project(&["a.png", "", "sub/../b.jpg", "a.png"]);
        let w: Vec<_> = wanted(&p, "/proj").into_iter().collect();
        assert_eq!(w, ["/proj/a.png", "/proj/b.jpg"]);
    }

    #[test]
    fn sync_drops_images_no_layer_uses() {
        let mut cache = ImageCache::default();
        let dir = Path::new("/nonexistent-mvs-test");
        cache.sync(&project(&["a.png", "b.png"]), dir);
        assert_eq!(cache.entries.len(), 2);
        assert!(cache.is_loading());
        let v = cache.version();
        cache.sync(&project(&["b.png"]), dir);
        assert_eq!(
            cache.entries.keys().collect::<Vec<_>>(),
            ["/nonexistent-mvs-test/b.png"]
        );
        assert!(cache.version() > v);
        assert!(cache.image("b.png").is_none(), "still loading");
        assert!(cache.image("").is_none());
    }
}
