//! Fonts: the bundled Inter, font file decoding and the base font database
//! (bundled plus installed), shared by text layers (`mvs_render::text`) and
//! script text (`features/script-drawing.md` → Text and images).
//!
//! [`Shaper`] lays out script text on the worker with cosmic-text: each
//! glyph run carries the font it uses, so the renderer rasterizes it without
//! a font database of its own.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, OnceLock, Weak};

use cosmic_text::fontdb::{self, Database};
use cosmic_text::{
    Attrs, Buffer, CacheKeyFlags, Family, Font, FontSystem, Metrics, Shaping, Style, Weight, Wrap,
};

use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Format, Transform};

use crate::assets::FontAsset;

/// The bundled default family, Inter (SIL Open Font License, `fonts/`).
pub const INTER: &[u8] = include_bytes!("../fonts/InterVariable.ttf");
pub const INTER_ITALIC: &[u8] = include_bytes!("../fonts/InterVariable-Italic.ttf");
/// Inter's family name.
pub use mvs_core::project::DEFAULT_FAMILY as INTER_FAMILY;

/// The bundled pixel font, Quanta Strike Mono (SIL Open Font License,
/// `fonts/`), as one family: it ships as "strikes", each drawn by hand for
/// one size in pixels and crisp only at it (or a whole multiple). Text in
/// this family uses the strike for its size ([`strike_for`]). Pixel mode's
/// default font.
pub const PIXEL_FAMILY: &str = "Quanta Strike Mono";

/// The strikes' sizes, smallest first. Each is the family
/// [`strike_family`]`(size)`.
pub const STRIKE_SIZES: [u32; 7] = [6, 10, 12, 14, 16, 18, 20];

const STRIKES: [&[u8]; 8] = [
    include_bytes!("../fonts/quanta-strike-6-mono-regular.ttf"),
    include_bytes!("../fonts/quanta-strike-10-mono-regular.ttf"),
    include_bytes!("../fonts/quanta-strike-12-mono-regular.ttf"),
    include_bytes!("../fonts/quanta-strike-12-mono-bold.ttf"),
    include_bytes!("../fonts/quanta-strike-14-mono-regular.ttf"),
    include_bytes!("../fonts/quanta-strike-16-mono-regular.ttf"),
    include_bytes!("../fonts/quanta-strike-18-mono-regular.ttf"),
    include_bytes!("../fonts/quanta-strike-20-mono-regular.ttf"),
];

/// The family of the strike drawn for `size` pixels.
pub fn strike_family(size: u32) -> String {
    format!("quanta-strike-{size}-mono")
}

/// The strike and the size [`PIXEL_FAMILY`] text asked to be `size` pixels
/// is drawn at, so it's never blurred: the strike of that size; else the
/// largest strike the size is a whole multiple of (24 is the 12 strike
/// doubled); else the largest strike below the size, at its own size (8
/// draws the 6 strike). Below 6, the 6 strike.
pub fn strike_for(size: f32) -> (u32, f32) {
    let s = size.round();
    let smallest = STRIKE_SIZES[0];
    if s.is_nan() || s < smallest as f32 {
        return (smallest, smallest as f32);
    }
    let s = s.min(10_000.0) as u32;
    if let Some(k) = STRIKE_SIZES.iter().rev().find(|k| s.is_multiple_of(**k)) {
        return (*k, s as f32);
    }
    let k = STRIKE_SIZES
        .iter()
        .rev()
        .find(|k| **k <= s)
        .copied()
        .unwrap_or(smallest);
    (k, k as f32)
}

/// A fixed locale, so font fallback doesn't depend on the machine's language.
pub const LOCALE: &str = "en-US";

/// Script text's line height, as a multiple of the size (the text layer's
/// default).
pub const LINE_HEIGHT: f32 = 1.2;

/// The most bytes one `text()` or `text_size()` call lays out.
pub const MAX_TEXT_BYTES: usize = 100_000;

/// Decodes a font file's bytes: TTF and OTF pass through, WOFF and WOFF2 are
/// unpacked. Checks that it holds at least one usable face.
pub fn decode_font(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let data = match bytes.get(..4) {
        Some(b"wOF2") => {
            wuff::decompress_woff2(&bytes).map_err(|e| format!("bad WOFF2 file: {e:?}"))?
        }
        Some(b"wOFF") => {
            wuff::decompress_woff1(&bytes).map_err(|e| format!("bad WOFF file: {e:?}"))?
        }
        _ => bytes,
    };
    let mut db = Database::new();
    db.load_font_data(data.clone());
    if db.is_empty() {
        return Err("not a TTF, OTF, WOFF or WOFF2 font".into());
    }
    Ok(data)
}

/// Reads and decodes a font file (see [`decode_font`]).
pub fn load_font_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    decode_font(std::fs::read(path).map_err(|e| e.to_string())?)
}

/// The bundled faces alone: quick, and the same on every machine (tests).
pub fn bundled_db() -> Database {
    let mut db = Database::new();
    db.load_font_data(INTER.to_vec());
    db.load_font_data(INTER_ITALIC.to_vec());
    for strike in STRIKES {
        db.load_font_data(strike.to_vec());
    }
    db
}

/// A fresh database of the bundled and installed fonts. Scanning the
/// system's fonts takes a moment; [`base_db`] does it once per process.
pub fn scan_base_db() -> Database {
    // Bundled first, so it wins over an installed font with the same name.
    let mut db = bundled_db();
    db.load_system_fonts();
    db
}

/// The bundled and installed fonts, scanned on first use. Clone it to build
/// a font system.
pub fn base_db() -> &'static Database {
    static BASE: OnceLock<Database> = OnceLock::new();
    BASE.get_or_init(scan_base_db)
}

/// Every family in the base database: the bundled one and the installed
/// ones, sorted case-insensitively, without duplicates. Scans the system's
/// fonts the first time, which takes a moment: call it off the UI thread.
pub fn installed_families() -> Vec<String> {
    families_of(base_db())
}

pub fn families_of(db: &Database) -> Vec<String> {
    let mut names: Vec<String> = db
        .faces()
        .flat_map(|f| f.families.iter().map(|(name, _)| name.clone()))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// `db`'s name for `name`, matched case-insensitively.
pub fn find_family(db: &Database, name: &str) -> Option<String> {
    db.faces()
        .flat_map(|f| f.families.iter())
        .find(|(family, _)| family.eq_ignore_ascii_case(name))
        .map(|(family, _)| family.clone())
}

/// The family name of a font file's first face.
pub fn file_family(data: &Arc<Vec<u8>>) -> String {
    with_file(&Database::new(), data.clone()).1
}

/// A copy of `base` in which `data`'s faces are the only ones with their
/// family name (a font file shadows an installed family of the same name),
/// and that family's name.
pub fn with_file(base: &Database, data: Arc<Vec<u8>>) -> (Database, String) {
    let mut db = base.clone();
    let ids = db.load_font_source(fontdb::Source::Binary(data));
    let family = ids
        .first()
        .and_then(|id| db.face(*id))
        .and_then(|f| f.families.first())
        .map(|(name, _)| name.clone())
        .unwrap_or_default();
    let shadowed: Vec<_> = db
        .faces()
        .filter(|f| !ids.contains(&f.id))
        .filter(|f| f.families.iter().any(|(n, _)| *n == family))
        .map(|f| f.id)
        .collect();
    for id in shadowed {
        db.remove_face(id);
    }
    (db, family)
}

/// FNV-1a continued from `seed`.
fn fnv1a_from(seed: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(seed, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A font a script draws with: a file, or a family from the base database,
/// with a weight and style.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptFont {
    pub file: Option<Arc<FontAsset>>,
    /// The family to ask for: the file's, or an installed one.
    pub family: String,
    pub weight: u16,
    pub italic: bool,
}

impl ScriptFont {
    /// [`PIXEL_FAMILY`], regular: pixel mode's default.
    pub fn pixel() -> Self {
        Self {
            family: PIXEL_FAMILY.into(),
            ..Self::default()
        }
    }
}

impl Default for ScriptFont {
    /// Inter, regular.
    fn default() -> Self {
        Self {
            file: None,
            family: INTER_FAMILY.into(),
            weight: 400,
            italic: false,
        }
    }
}

/// A font face as the draw list carries it, with a key that stands for it in
/// hashes and caches: the same face, weight and synthesis give the same key.
#[derive(Clone)]
pub struct Face {
    pub font: Arc<Font>,
    pub key: u64,
}

impl fmt::Debug for Face {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Face({:016x})", self.key)
    }
}

impl PartialEq for Face {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

/// One glyph, its origin (on the baseline) relative to the text's top-left,
/// in pixels at the text's size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub id: u16,
    pub x: f32,
    pub y: f32,
}

/// Consecutive glyphs in one face.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphRun {
    pub face: Face,
    /// The weight to rasterize a variable font at.
    pub weight: u16,
    /// Synthesize italic by skewing.
    pub fake_italic: bool,
    pub glyphs: Vec<Glyph>,
}

/// Laid-out text: its glyphs, and the size of its box (the widest line by
/// the line count times the line height).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub runs: Vec<GlyphRun>,
    pub size: [f32; 2],
    /// The font size laid out at, in pixels: the size asked for, except in
    /// [`PIXEL_FAMILY`] ([`strike_for`]).
    pub font_size: f32,
}

/// A font system and the keys of the faces it has used.
struct System {
    fonts: FontSystem,
    /// A face's key, by fontdb id and weight.
    keys: BTreeMap<(fontdb::ID, u16, bool), u64>,
    /// Mixed into the keys: the file's hash, for a file's system.
    salt: u64,
}

impl System {
    fn new(db: Database, salt: u64) -> Self {
        Self {
            fonts: FontSystem::new_with_locale_and_db(LOCALE.into(), db),
            keys: BTreeMap::new(),
            salt,
        }
    }

    fn face(&mut self, id: fontdb::ID, weight: u16, fake_italic: bool) -> Option<Face> {
        let font = self.fonts.get_font(id, Weight(weight))?;
        let key = match self.keys.get(&(id, weight, fake_italic)) {
            Some(k) => *k,
            None => {
                let info = self.fonts.db().face(id)?;
                let mut k = fnv1a_from(
                    self.salt ^ 0xcbf2_9ce4_8422_2325,
                    info.post_script_name.as_bytes(),
                );
                for (name, _) in &info.families {
                    k = fnv1a_from(k, name.as_bytes());
                }
                k = fnv1a_from(k, &info.index.to_le_bytes());
                k = fnv1a_from(k, &info.weight.0.to_le_bytes());
                k = fnv1a_from(k, &[info.style as u8, u8::from(fake_italic)]);
                k = fnv1a_from(k, &(font.data().len() as u64).to_le_bytes());
                k = fnv1a_from(k, &weight.to_le_bytes());
                self.keys.insert((id, weight, fake_italic), k);
                k
            }
        };
        Some(Face { font, key })
    }
}

/// Lays out script text, on the worker. Kept for the worker's life: the
/// base system is built once, and a font file's system while a handle to
/// the file lives.
pub struct Shaper {
    base_db: Option<Database>,
    base: Option<System>,
    /// By font file.
    files: Vec<(Weak<FontAsset>, System)>,
}

impl Default for Shaper {
    fn default() -> Self {
        Self::new(None)
    }
}

impl fmt::Debug for Shaper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Shaper")
    }
}

impl Shaper {
    /// A shaper over `db`, or over [`base_db`] when `None`.
    pub fn new(db: Option<Database>) -> Self {
        Self {
            base_db: db,
            base: None,
            files: Vec::new(),
        }
    }

    fn base_db(&self) -> &Database {
        self.base_db.as_ref().unwrap_or_else(|| base_db())
    }

    fn base(&mut self) -> &mut System {
        if self.base.is_none() {
            self.base = Some(System::new(self.base_db().clone(), 0));
        }
        self.base.as_mut().expect("just built")
    }

    /// The base database's name for the family `name`, if it has it
    /// ([`PIXEL_FAMILY`] included). `"Inter"` is the bundled Inter, whose
    /// family is named "Inter Variable", unless a family is named exactly
    /// that.
    pub fn family(&self, name: &str) -> Option<String> {
        if name.eq_ignore_ascii_case(PIXEL_FAMILY) {
            return Some(PIXEL_FAMILY.into());
        }
        find_family(self.base_db(), name).or_else(|| {
            name.eq_ignore_ascii_case("Inter")
                .then(|| INTER_FAMILY.into())
        })
    }

    fn system(&mut self, font: &ScriptFont) -> &mut System {
        let Some(file) = &font.file else {
            return self.base();
        };
        self.files.retain(|(w, _)| w.strong_count() > 0);
        let at = self
            .files
            .iter()
            .position(|(w, _)| std::ptr::eq(w.as_ptr(), Arc::as_ptr(file)));
        let at = match at {
            Some(i) => i,
            None => {
                let (db, _) = with_file(self.base_db(), file.data.clone());
                self.files
                    .push((Arc::downgrade(file), System::new(db, file.hash)));
                self.files.len() - 1
            }
        };
        &mut self.files[at].1
    }

    /// Lays out `text` in `font` at `size` pixels, left-aligned, without
    /// wrapping; `\n` breaks lines. Nothing for a size that isn't above 0.
    pub fn layout(&mut self, font: &ScriptFont, size: f32, text: &str) -> Layout {
        if !(size > 0.0 && size.is_finite()) || text.is_empty() {
            return Layout::default();
        }
        let (family, size) = if font.file.is_none() && font.family == PIXEL_FAMILY {
            let (strike, size) = strike_for(size);
            (strike_family(strike), size)
        } else {
            (font.family.clone(), size)
        };
        let line = size * LINE_HEIGHT;
        let system = self.system(font);
        let fonts = &mut system.fonts;
        let mut buffer = Buffer::new(fonts, Metrics::new(size, line));
        buffer.set_size(None, None);
        buffer.set_wrap(Wrap::None);
        let attrs = Attrs::new()
            .family(Family::Name(&family))
            .weight(Weight(font.weight))
            .style(if font.italic {
                Style::Italic
            } else {
                Style::Normal
            });
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        let mut placed = Vec::new();
        let (mut width, mut height) = (0.0f32, 0.0f32);
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            height = height.max(run.line_top + run.line_height);
            for g in run.glyphs {
                let x = g.x + g.font_size * g.x_offset;
                let y = run.line_y + g.y - g.font_size * g.y_offset;
                let fake = g.cache_key_flags.contains(CacheKeyFlags::FAKE_ITALIC);
                placed.push((
                    g.font_id,
                    g.font_weight.0,
                    fake,
                    Glyph {
                        id: g.glyph_id,
                        x,
                        y,
                    },
                ));
            }
        }
        let mut runs: Vec<GlyphRun> = Vec::new();
        for (id, weight, fake, glyph) in placed {
            if let Some(last) = runs.last_mut()
                && last.weight == weight
                && last.fake_italic == fake
                && system.keys.get(&(id, weight, fake)) == Some(&last.face.key)
            {
                last.glyphs.push(glyph);
                continue;
            }
            let Some(face) = system.face(id, weight, fake) else {
                continue;
            };
            runs.push(GlyphRun {
                face,
                weight,
                fake_italic: fake,
                glyphs: vec![glyph],
            });
        }
        Layout {
            runs,
            size: [width, height],
            font_size: size,
        }
    }
}

/// The largest raster size, in pixels per em. Text drawn larger is
/// rasterized at this size and its quads scaled up.
pub const MAX_GLYPH_PX: u32 = 1024;

/// One glyph at one raster size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GlyphKey {
    /// The face's key (`Face::key`).
    pub face: u64,
    pub glyph: u16,
    pub px: u32,
    pub weight: u16,
    pub fake_italic: bool,
}

/// A rasterized glyph: coverage, `w × h`, its top-left `left` pixels right
/// of and `top` pixels above the origin.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphBitmap {
    pub w: u32,
    pub h: u32,
    pub left: i32,
    pub top: i32,
    pub coverage: Vec<u8>,
}

/// Draws a glyph's coverage at `key.px` pixels per em, unhinted, at the
/// weight a variable font asks for. `None` for a glyph with no ink (a
/// space) or one swash can't draw.
pub fn rasterize(context: &mut ScaleContext, face: &Face, key: &GlyphKey) -> Option<GlyphBitmap> {
    let font = face.font.as_swash();
    let mut builder = context.builder(font).size(key.px as f32).hint(false);
    let wght = swash::Tag::from_be_bytes(*b"wght");
    if let Some(axis) = font.variations().find_by_tag(wght) {
        let w = f32::from(key.weight).clamp(axis.min_value(), axis.max_value());
        builder = builder.normalized_coords(font.variations().normalized_coords([(wght, w)]));
    }
    let mut scaler = builder.build();
    let image = Render::new(&[
        Source::ColorOutline(0),
        Source::ColorBitmap(StrikeWith::BestFit),
        Source::Outline,
    ])
    .format(Format::Alpha)
    .transform(
        key.fake_italic
            .then(|| Transform::skew(Angle::from_degrees(14.0), Angle::from_degrees(0.0))),
    )
    .render(&mut scaler, key.glyph)?;
    let (w, h) = (image.placement.width, image.placement.height);
    let n = (w * h) as usize;
    let coverage: Vec<u8> = match image.content {
        Content::Mask => image.data,
        Content::Color => image.data.as_chunks::<4>().0.iter().map(|p| p[3]).collect(),
        Content::SubpixelMask => image
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[0].max(p[1]).max(p[2]))
            .collect(),
    };
    if n == 0 || coverage.len() < n || coverage[..n].iter().all(|c| *c == 0) {
        return None;
    }
    Some(GlyphBitmap {
        w,
        h,
        left: image.placement.left,
        top: image.placement.top,
        coverage: coverage[..n].to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shaper() -> Shaper {
        Shaper::new(Some(bundled_db()))
    }

    #[test]
    fn fonts_decode() {
        assert_eq!(decode_font(INTER.to_vec()).unwrap().len(), INTER.len());
        assert!(decode_font(b"not a font at all".to_vec()).is_err());
        assert!(decode_font(b"wOF2garbage".to_vec()).is_err());
    }

    #[test]
    fn pixel_text_uses_the_strike_for_its_size() {
        for (asked, strike, drawn) in [
            (6.0, 6, 6.0),
            (12.0, 12, 12.0),
            (12.4, 12, 12.0),
            (24.0, 12, 24.0),
            (30.0, 10, 30.0),
            (32.0, 16, 32.0),
            (8.0, 6, 6.0),
            (11.0, 10, 10.0),
            (13.0, 12, 12.0),
            (23.0, 20, 20.0),
            (3.0, 6, 6.0),
            (f32::NAN, 6, 6.0),
        ] {
            assert_eq!(strike_for(asked), (strike, drawn), "{asked}");
        }
        let mut shaper = Shaper::new(Some(bundled_db()));
        let font = ScriptFont::pixel();
        for (size, drawn) in [(6.0, 6.0), (8.0, 6.0), (24.0, 24.0)] {
            let layout = shaper.layout(&font, size, "Hi");
            assert_eq!(layout.font_size, drawn);
            assert!(!layout.runs.is_empty(), "{size}");
            // Monospaced: the glyphs' origins are whole pixels apart.
            let g = &layout.runs[0].glyphs;
            assert_eq!((g[1].x - g[0].x).fract(), 0.0, "{size}");
        }
        assert_eq!(
            shaper.family("quanta strike mono").as_deref(),
            Some(PIXEL_FAMILY)
        );
        assert_eq!(shaper.family("inter").as_deref(), Some(INTER_FAMILY));
    }

    #[test]
    fn family_list_is_sorted_and_deduplicated() {
        // Upright and italic share the family, and so do the 12 strike's
        // weights: listed once.
        let mut expected = vec![INTER_FAMILY.to_string()];
        let mut strikes: Vec<String> = STRIKE_SIZES.iter().map(|k| strike_family(*k)).collect();
        strikes.sort_by_key(|f| f.to_lowercase());
        expected.extend(strikes);
        assert_eq!(families_of(&bundled_db()), expected);
        assert_eq!(
            find_family(&bundled_db(), "inter variable").as_deref(),
            Some(INTER_FAMILY)
        );
        assert_eq!(find_family(&bundled_db(), "Nope"), None);
    }

    #[test]
    fn lines_stack_and_the_box_holds_them() {
        let mut s = shaper();
        let f = ScriptFont::default();
        let one = s.layout(&f, 20.0, "Hello");
        assert_eq!(one.size[1], 24.0, "one line of 20 × 1.2");
        assert!(one.size[0] > 30.0 && one.size[0] < 70.0, "{:?}", one.size);
        let glyphs: Vec<_> = one.runs.iter().flat_map(|r| &r.glyphs).collect();
        assert_eq!(glyphs.len(), 5);
        assert!(glyphs.windows(2).all(|w| w[1].x > w[0].x));
        // The baseline sits inside the line box.
        assert!(
            glyphs.iter().all(|g| g.y > 10.0 && g.y < 24.0),
            "{glyphs:?}"
        );

        let two = s.layout(&f, 20.0, "Hello\nHello wide");
        assert_eq!(two.size[1], 48.0);
        assert!(two.size[0] > one.size[0]);
        let second = two.runs.iter().flat_map(|r| &r.glyphs).nth(5).unwrap();
        assert!(second.y > 24.0 && second.x < 2.0, "{second:?}");
    }

    #[test]
    fn nothing_for_empty_text_or_no_size() {
        let mut s = shaper();
        let f = ScriptFont::default();
        for (size, text) in [(16.0, ""), (0.0, "a"), (-3.0, "a"), (f32::NAN, "a")] {
            assert_eq!(s.layout(&f, size, text), Layout::default());
        }
    }

    #[test]
    fn same_text_same_layout_and_weight_changes_the_key() {
        let f = ScriptFont::default();
        let a = shaper().layout(&f, 16.0, "Same ÅÄÖ");
        let b = shaper().layout(&f, 16.0, "Same ÅÄÖ");
        assert_eq!(a, b);
        let bold = ScriptFont {
            weight: 800,
            ..ScriptFont::default()
        };
        let c = shaper().layout(&bold, 16.0, "Same ÅÄÖ");
        assert_ne!(a.runs[0].face.key, c.runs[0].face.key);
        assert_eq!(c.runs[0].weight, 800);
    }
}
