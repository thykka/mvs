//! Files a script loads at its top level (`features/script-drawing.md` →
//! Text and images): path rules, and the [`AssetCache`] all of a pipeline's
//! workers share.
//!
//! A worker loads the file itself, synchronously, so export never waits for
//! one and the app's media loading isn't involved. The cache holds weak
//! references, keyed by resolved path: an entry lives while a Lua state or a
//! draw list holds its handle, so a fresh state (a reset, a resimulation, a
//! hot reload) gets the same decode, and an image no layer uses any more is
//! freed. An entry also remembers the file's size and modification time; a
//! changed file is decoded again on its next load.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::SystemTime;

use std::rc::Rc;

use mlua::{Lua, UserData, UserDataFields, UserDataMethods};

use crate::draw::{DrawShared, Phase};
use crate::fonts::{self, ScriptFont};
use crate::image::{self, ImageData};

/// Resolves `rel` against the script's folder `dir`. The path must be
/// relative and stay inside the folder or its subfolders, so the library can
/// copy a script's folder as a unit: an absolute path, a drive letter or a
/// `..` is an error. Both `/` and `\` separate folders, on every platform.
pub fn resolve(dir: &Path, rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() {
        return Err("the path is empty".into());
    }
    let absolute = rel.starts_with(['/', '\\'])
        || rel.as_bytes().get(1) == Some(&b':')
        || Path::new(rel).is_absolute();
    if absolute {
        return Err("the path must be relative to the script's folder".into());
    }
    let mut out = dir.to_path_buf();
    let mut any = false;
    for part in rel.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return Err("the path can't leave the script's folder (no \"..\")".into()),
            _ => {
                out.push(part);
                any = true;
            }
        }
    }
    if !any {
        return Err("the path names no file".into());
    }
    Ok(out)
}

/// A decoded image a script loaded.
pub struct ImageAsset {
    pub path: PathBuf,
    pub data: ImageData,
    /// A hash of the file's bytes, for determinism hashing.
    pub hash: u64,
}

impl ImageAsset {
    /// Level 0's size in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.data.size()
    }
}

impl fmt::Debug for ImageAsset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageAsset")
            .field("path", &self.path)
            .field("size", &self.size())
            .field("hash", &self.hash)
            .finish()
    }
}

/// The same file, decoded the same way.
impl PartialEq for ImageAsset {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash && self.path == other.path && self.size() == other.size()
    }
}

/// What a file looked like when it was decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

fn stamp(path: &Path) -> std::io::Result<Stamp> {
    let meta = std::fs::metadata(path)?;
    Ok(Stamp {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

/// A decoded font file a script loaded (`load_font`).
pub struct FontAsset {
    pub path: PathBuf,
    /// TTF or OTF bytes (WOFF and WOFF2 are unpacked).
    pub data: Arc<Vec<u8>>,
    /// A hash of the file's bytes.
    pub hash: u64,
}

impl fmt::Debug for FontAsset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontAsset")
            .field("path", &self.path)
            .field("hash", &self.hash)
            .finish()
    }
}

impl PartialEq for FontAsset {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash && self.path == other.path
    }
}

#[derive(Default)]
struct Inner {
    images: BTreeMap<PathBuf, (Stamp, Weak<ImageAsset>)>,
    fonts: BTreeMap<PathBuf, (Stamp, Weak<FontAsset>)>,
    /// Files decoded so far, for tests.
    decodes: u64,
}

/// Decoded script assets, shared by every worker of a pipeline. Cloning
/// shares the cache.
#[derive(Clone, Default)]
pub struct AssetCache {
    inner: Arc<Mutex<Inner>>,
}

impl fmt::Debug for AssetCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AssetCache")
    }
}

impl AssetCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The image at `path`, decoded on first use or when the file changed.
    pub fn image(&self, path: &Path) -> Result<Arc<ImageAsset>, String> {
        let now = stamp(path).map_err(|e| e.to_string())?;
        let cached = |inner: &Inner| {
            inner
                .images
                .get(path)
                .filter(|(s, _)| *s == now)
                .and_then(|(_, weak)| weak.upgrade())
        };
        if let Some(hit) = cached(&self.lock()) {
            return Ok(hit);
        }
        // Decoded without the lock, so other workers keep going.
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let hash = fnv1a(&bytes);
        let data = image::decode_bytes(&bytes)?;
        let mut inner = self.lock();
        // Another worker may have decoded it meanwhile: share one copy.
        if let Some(hit) = cached(&inner) {
            return Ok(hit);
        }
        let asset = Arc::new(ImageAsset {
            path: path.to_path_buf(),
            data,
            hash,
        });
        inner.decodes += 1;
        inner
            .images
            .insert(path.to_path_buf(), (now, Arc::downgrade(&asset)));
        inner.images.retain(|_, (_, weak)| weak.strong_count() > 0);
        Ok(asset)
    }

    /// The font file at `path`, decoded on first use or when the file
    /// changed.
    pub fn font(&self, path: &Path) -> Result<Arc<FontAsset>, String> {
        let now = stamp(path).map_err(|e| e.to_string())?;
        let cached = |inner: &Inner| {
            inner
                .fonts
                .get(path)
                .filter(|(s, _)| *s == now)
                .and_then(|(_, weak)| weak.upgrade())
        };
        if let Some(hit) = cached(&self.lock()) {
            return Ok(hit);
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let hash = fnv1a(&bytes);
        let data = Arc::new(fonts::decode_font(bytes)?);
        let mut inner = self.lock();
        if let Some(hit) = cached(&inner) {
            return Ok(hit);
        }
        let asset = Arc::new(FontAsset {
            path: path.to_path_buf(),
            data,
            hash,
        });
        inner.decodes += 1;
        inner
            .fonts
            .insert(path.to_path_buf(), (now, Arc::downgrade(&asset)));
        inner.fonts.retain(|_, (_, weak)| weak.strong_count() > 0);
        Ok(asset)
    }

    /// Drops the entries for `paths` (their files changed), so the next load
    /// decodes them again.
    pub fn forget(&self, paths: &[PathBuf]) {
        let mut inner = self.lock();
        for p in paths {
            inner.images.remove(p);
            inner.fonts.remove(p);
        }
    }

    /// How many files were decoded.
    pub fn decodes(&self) -> u64 {
        self.lock().decodes
    }

    /// How many decoded files are still in use.
    pub fn live(&self) -> usize {
        let inner = self.lock();
        let images = inner.images.values().filter(|(_, w)| w.strong_count() > 0);
        let fonts = inner.fonts.values().filter(|(_, w)| w.strong_count() > 0);
        images.count() + fonts.count()
    }
}

/// 64-bit FNV-1a: stable across builds and platforms.
pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A script's handle to an image or a part of one (`img:sprite`).
#[derive(Clone, Debug)]
pub struct ImageHandle {
    pub asset: Arc<ImageAsset>,
    /// The part shown, in the image's pixels: `x, y, w, h`.
    pub src: [f64; 4],
}

impl UserData for ImageHandle {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("w", |_, this| Ok(this.src[2]));
        fields.add_field_method_get("h", |_, this| Ok(this.src[3]));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("sprite", |_, this, (x, y, w, h): (f64, f64, f64, f64)| {
            this.sprite([x, y, w, h]).map_err(mlua::Error::runtime)
        });
        methods.add_meta_method("__tostring", |_, this, ()| {
            Ok(format!(
                "image {} ({}x{})",
                this.asset.path.display(),
                this.src[2],
                this.src[3]
            ))
        });
    }
}

impl ImageHandle {
    /// The part `rect` (`x, y, w, h`, relative to this handle's part), which
    /// must lie inside it, with a size above 0 (fractions are allowed).
    pub fn sprite(&self, rect: [f64; 4]) -> Result<Self, String> {
        let [x, y, w, h] = rect;
        let [_, _, pw, ph] = self.src;
        let inside = rect.iter().all(|v| v.is_finite())
            && x >= 0.0
            && y >= 0.0
            && w > 0.0
            && h > 0.0
            && x + w <= pw
            && y + h <= ph;
        if !inside {
            return Err(format!(
                "sprite({x}, {y}, {w}, {h}) must lie inside the {pw}x{ph} image, with a size above 0"
            ));
        }
        Ok(Self {
            asset: self.asset.clone(),
            src: [self.src[0] + x, self.src[1] + y, w, h],
        })
    }
}

/// A script's handle to a font (`load_font`).
#[derive(Clone, Debug)]
pub struct FontHandle(pub ScriptFont);

impl UserData for FontHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method("__tostring", |_, this, ()| {
            let f = &this.0;
            let style = if f.italic { " italic" } else { "" };
            Ok(match &f.file {
                Some(file) => format!("font {} ({}{style})", file.path.display(), f.weight),
                None => format!("font {} ({}{style})", f.family, f.weight),
            })
        });
    }
}

/// Raises an error unless the chunk's top level is running.
fn check_load(shared: &DrawShared, name: &str) -> mlua::Result<()> {
    let now = shared.phase.get();
    if now != Phase::Load {
        return Err(mlua::Error::runtime(format!(
            "{name}() only works at the script's top level, not in {}",
            now.name()
        )));
    }
    Ok(())
}

/// `load_font`'s options: `{weight = 100…900, italic = bool}`.
fn font_options(opts: Option<mlua::Table>) -> mlua::Result<(u16, bool)> {
    let Some(t) = opts else {
        return Ok((400, false));
    };
    let weight: Option<f64> = t.get("weight")?;
    let weight = match weight {
        None => 400,
        Some(w) if (100.0..=900.0).contains(&w) => w.round() as u16,
        Some(w) => {
            return Err(mlua::Error::runtime(format!(
                "load_font(): weight must be 100…900, got {w}"
            )));
        }
    };
    let italic: Option<bool> = t.get("italic")?;
    Ok((weight, italic.unwrap_or(false)))
}

/// `load_font(name)`'s fallback chain: a font file relative to the script's
/// folder, else an installed family, else Inter with a line in the log.
fn load_font(
    lua: &Lua,
    s: &DrawShared,
    name: &str,
    weight: u16,
    italic: bool,
) -> mlua::Result<ScriptFont> {
    let fail = |e: String| mlua::Error::runtime(format!("couldn't load font {name}: {e}"));
    let font = |file, family| ScriptFont {
        file,
        family,
        weight,
        italic,
    };
    if name.is_empty() {
        return Err(fail("the name is empty".into()));
    }
    let dir = s.dir.borrow().clone();
    if let Some(dir) = dir {
        let path = resolve(&dir, name).map_err(fail)?;
        // Watched even when missing, so creating the file reloads.
        s.loaded.borrow_mut().insert(path.clone());
        if path.is_file() {
            let asset = s.cache.font(&path).map_err(fail)?;
            let family = fonts::file_family(&asset.data);
            return Ok(font(Some(asset), family));
        }
    } else if Path::new(name).is_absolute() {
        return Err(fail(
            "the path must be relative to the script's folder".into(),
        ));
    }
    if let Some(family) = s.shaper.borrow().family(name) {
        return Ok(font(None, family));
    }
    crate::sandbox::log_line(
        lua,
        format!("no font file or installed family \"{name}\"; using Inter"),
    );
    Ok(font(None, fonts::INTER_FAMILY.into()))
}

/// Installs `load_image` and `load_font`. They work at the chunk's top level
/// only, so every file loads as the script loads, never mid-frame.
pub fn install(lua: &Lua, shared: &Rc<DrawShared>) -> mlua::Result<()> {
    let s = shared.clone();
    let load_font_fn =
        lua.create_function(move |lua, (name, opts): (String, Option<mlua::Table>)| {
            check_load(&s, "load_font")?;
            let (weight, italic) = font_options(opts)?;
            let font = load_font(lua, &s, &name, weight, italic)?;
            lua.create_userdata(FontHandle(font))
        })?;
    lua.globals().set("load_font", load_font_fn)?;
    let s = shared.clone();
    let load_image = lua.create_function(move |lua, rel: String| {
        check_load(&s, "load_image")?;
        let fail = |e: String| mlua::Error::runtime(format!("couldn't load image {rel}: {e}"));
        let dir = s
            .dir
            .borrow()
            .clone()
            .ok_or_else(|| fail("the script has no folder".into()))?;
        let path = resolve(&dir, &rel).map_err(fail)?;
        s.loaded.borrow_mut().insert(path.clone());
        let asset = s.cache.image(&path).map_err(fail)?;
        let [w, h] = asset.size().map(f64::from);
        lua.create_userdata(ImageHandle {
            asset,
            src: [0.0, 0.0, w, h],
        })
    })?;
    lua.globals().set("load_image", load_image)
}

/// A PNG of `size` filled with `rgba`, for tests.
#[cfg(test)]
pub(crate) fn png(size: [u32; 2], rgba: [u8; 4]) -> Vec<u8> {
    let img = ::image::RgbaImage::from_pixel(size[0], size[1], ::image::Rgba(rgba));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, ::image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A fresh, empty folder under the system's temp folder, for tests.
#[cfg(test)]
pub(crate) fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mvs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_in_the_script_folder() {
        let dir = Path::new("/proj/scripts");
        assert_eq!(
            resolve(dir, "sprites/ship.png").unwrap(),
            Path::new("/proj/scripts/sprites/ship.png")
        );
        assert_eq!(
            resolve(dir, "./a\\b.png").unwrap(),
            Path::new("/proj/scripts/a/b.png")
        );
        for (bad, says) in [
            ("/etc/passwd", "relative"),
            ("\\x.png", "relative"),
            ("C:/x.png", "relative"),
            ("c:x.png", "relative"),
            ("../x.png", "leave"),
            ("a/../../x.png", "leave"),
            ("a\\..\\x.png", "leave"),
            ("", "empty"),
            ("./", "no file"),
        ] {
            let e = resolve(dir, bad).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn one_decode_while_in_use_dropped_on_change_or_disuse() {
        let dir = temp_dir("assets");
        let path = dir.join("a.png");
        std::fs::write(&path, png([2, 3], [255, 0, 0, 255])).unwrap();
        let cache = AssetCache::default();

        let a = cache.image(&path).unwrap();
        assert_eq!(a.size(), [2, 3]);
        let b = cache.image(&path).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "one decode while in use");
        assert_eq!((cache.decodes(), cache.live()), (1, 1));

        // Unused: freed, and decoded again next time.
        drop((a, b));
        assert_eq!(cache.live(), 0);
        let a = cache.image(&path).unwrap();
        assert_eq!(cache.decodes(), 2);

        // Forgotten (the file was saved): a new decode, though `a` lives.
        cache.forget(std::slice::from_ref(&path));
        let b = cache.image(&path).unwrap();
        assert!(!Arc::ptr_eq(&a, &b));
        assert_eq!(cache.decodes(), 3);

        // A changed file is decoded again even without `forget`.
        std::fs::write(&path, png([4, 1], [0, 0, 255, 255])).unwrap();
        let c = cache.image(&path).unwrap();
        assert_eq!(c.size(), [4, 1]);
        assert_ne!(*b, *c);

        let e = cache.image(&dir.join("missing.png")).unwrap_err();
        assert!(!e.is_empty());
        std::fs::write(dir.join("bad.png"), b"not a png").unwrap();
        assert!(cache.image(&dir.join("bad.png")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
