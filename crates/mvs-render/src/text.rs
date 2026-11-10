//! Text layout and rasterization on the CPU (`DESIGN.md` → Layers → Text).
//!
//! [`Fonts`] holds the font databases; [`rasterize`] lays out a text layer's
//! content with cosmic-text at the render size and returns a [`TextMask`]:
//! coverage for the fill, the outlined silhouette and the drop shadow. The
//! GPU side colors and places it (`text_layer`).
//!
//! Determinism: the same text, font and pixel size give the same mask. Each
//! font file gets its own font database, so which files other layers use never
//! changes a layer's font fallback, and the locale is fixed.

use std::collections::BTreeMap;
use std::sync::Arc;

use cosmic_text::fontdb::{self, Database};
use cosmic_text::{
    Align, Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent,
    Weight, Wrap,
};
#[cfg(test)]
use mvs_core::project::DEFAULT_FAMILY;
use mvs_core::project::{FontRef, TextAlign, TextContent};

/// The bundled default family, Inter (SIL Open Font License, `fonts/`).
const INTER: &[u8] = include_bytes!("../fonts/InterVariable.ttf");
const INTER_ITALIC: &[u8] = include_bytes!("../fonts/InterVariable-Italic.ttf");

/// A fixed locale, so font fallback doesn't depend on the machine's language.
const LOCALE: &str = "en-US";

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

/// Font databases: the bundled font plus the system's, and one per font file.
pub struct Fonts {
    /// Bundled and system fonts. Created on first use: loading the system
    /// fonts takes a moment.
    base: Option<FontSystem>,
    /// By stored path: the file's faces first in a copy of the base database,
    /// and the family name to ask for.
    files: BTreeMap<String, (FontSystem, String)>,
    swash: SwashCache,
}

impl Default for Fonts {
    fn default() -> Self {
        Self {
            base: None,
            files: BTreeMap::new(),
            swash: SwashCache::new(),
        }
    }
}

fn base_db() -> Database {
    let mut db = Database::new();
    // Loaded first, so it wins over an installed font with the same name.
    db.load_font_data(INTER.to_vec());
    db.load_font_data(INTER_ITALIC.to_vec());
    db.load_system_fonts();
    db
}

impl Fonts {
    fn base(&mut self) -> &mut FontSystem {
        base_system(&mut self.base)
    }

    /// Whether a family is installed (or bundled). A missing family falls
    /// back to another font.
    pub fn has_family(&mut self, name: &str) -> bool {
        self.base().db().faces().any(|f| {
            f.families
                .iter()
                .any(|(family, _)| family.eq_ignore_ascii_case(name))
        })
    }

    /// Adds a font file's decoded bytes (see [`decode_font`]) under its
    /// stored path. Does nothing if it's already there.
    pub fn add_file(&mut self, stored_path: &str, data: &Arc<Vec<u8>>) {
        if self.files.contains_key(stored_path) {
            return;
        }
        let mut db = self.base().db().clone();
        let source = fontdb::Source::Binary(data.clone());
        let ids = db.load_font_source(source);
        let family = ids
            .first()
            .and_then(|id| db.face(*id))
            .and_then(|f| f.families.first())
            .map(|(name, _)| name.clone())
            .unwrap_or_default();
        // The file is the only face set with its family name, even if the
        // same family is installed.
        let shadowed: Vec<_> = db
            .faces()
            .filter(|f| !ids.contains(&f.id))
            .filter(|f| f.families.iter().any(|(n, _)| *n == family))
            .map(|f| f.id)
            .collect();
        for id in shadowed {
            db.remove_face(id);
        }
        let system = FontSystem::new_with_locale_and_db(LOCALE.into(), db);
        self.files.insert(stored_path.into(), (system, family));
    }

    /// Drops font files not in `keep`.
    pub fn retain_files(&mut self, keep: impl Fn(&str) -> bool) {
        self.files.retain(|path, _| keep(path));
    }

    /// The font system and family for `font` (`None` for a file that wasn't
    /// added), and the glyph cache.
    fn resolve(&mut self, font: &FontRef) -> Option<(&mut FontSystem, String, &mut SwashCache)> {
        let (system, family) = match font {
            FontRef::Family(name) => (base_system(&mut self.base), name.clone()),
            FontRef::File(path) => {
                let (system, family) = self.files.get_mut(path)?;
                (system, family.clone())
            }
        };
        Some((system, family, &mut self.swash))
    }
}

/// Every family in the database [`Fonts::has_family`] checks: the bundled
/// one and the installed ones, sorted case-insensitively, without duplicates.
/// Scans the system's fonts, which takes a moment: call it off the UI thread.
pub fn installed_families() -> Vec<String> {
    families_of(&base_db())
}

fn families_of(db: &Database) -> Vec<String> {
    let mut names: Vec<String> = db
        .faces()
        .flat_map(|f| f.families.iter().map(|(name, _)| name.clone()))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

fn base_system(base: &mut Option<FontSystem>) -> &mut FontSystem {
    base.get_or_insert_with(|| FontSystem::new_with_locale_and_db(LOCALE.into(), base_db()))
}

/// A rasterized text block. Coverage per pixel, `[0, 255]`, in RGBA:
/// red is the glyphs, green the glyphs plus their outline, blue the shadow.
#[derive(Clone, Debug, PartialEq)]
pub struct TextMask {
    pub size: [u32; 2],
    pub pixels: Vec<[u8; 4]>,
    /// The mask's top-left corner relative to the text block's, in pixels.
    pub origin: [i32; 2],
    /// The text block's size in pixels: the widest line by the line count
    /// times the line height. Anchoring places this box.
    pub block: [f64; 2],
}

/// An integer pixel rectangle, `[x0, y0, x1, y1)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bounds([i32; 4]);

impl Bounds {
    const EMPTY: Bounds = Bounds([i32::MAX, i32::MAX, i32::MIN, i32::MIN]);

    fn is_empty(self) -> bool {
        self.0[0] >= self.0[2] || self.0[1] >= self.0[3]
    }

    fn union(self, o: Bounds) -> Bounds {
        let ([a, b, c, d], [e, f, g, h]) = (self.0, o.0);
        Bounds([a.min(e), b.min(f), c.max(g), d.max(h)])
    }

    fn grow(self, by: i32) -> Bounds {
        let [a, b, c, d] = self.0;
        Bounds([a - by, b - by, c + by, d + by])
    }

    fn shift(self, [dx, dy]: [i32; 2]) -> Bounds {
        let [a, b, c, d] = self.0;
        Bounds([a + dx, b + dy, c + dx, d + dy])
    }

    fn size(self) -> [usize; 2] {
        let [a, b, c, d] = self.0;
        [(c - a) as usize, (d - b) as usize]
    }
}

/// One glyph's coverage, placed in block pixels.
struct GlyphImage {
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    coverage: Vec<u8>,
}

/// Lays out and rasterizes `content` at `unit` pixels per unit. `None` when
/// there's nothing to draw (empty text, or a font file that wasn't added).
/// Masks larger than `max_size` pixels on a side are cut off at the right
/// and bottom.
pub fn rasterize(
    fonts: &mut Fonts,
    content: &TextContent,
    unit: f64,
    max_size: u32,
) -> Option<TextMask> {
    let font_px = (content.size * unit) as f32;
    let line_px = (content.size * content.line_height * unit) as f32;
    if !(font_px > 0.0 && line_px > 0.0) {
        return None;
    }
    // Shaping and glyph images use the same font system: font IDs are only
    // meaningful within one database.
    let (system, family, swash) = fonts.resolve(&content.font)?;
    let (glyphs, block) = layout(system, &family, content, font_px, line_px)?;
    let glyphs = render_glyphs(system, swash, &glyphs);
    raster(content, unit, &glyphs, block, max_size)
}

/// Shaped glyphs with their pixel positions, and the block size.
type Shaped = (Vec<(cosmic_text::CacheKey, i32, i32)>, [f64; 2]);

fn layout(
    system: &mut FontSystem,
    family: &str,
    content: &TextContent,
    font_px: f32,
    line_px: f32,
) -> Option<Shaped> {
    let mut buffer = Buffer::new(system, Metrics::new(font_px, line_px));
    buffer.set_size(None, None);
    let attrs = Attrs::new()
        .family(Family::Name(family))
        .weight(Weight(content.weight))
        .style(if content.italic {
            Style::Italic
        } else {
            Style::Normal
        });
    let align = match content.align {
        TextAlign::Left => Align::Left,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::Right,
    };
    buffer.set_wrap(Wrap::None);
    buffer.set_text(&content.text, &attrs, Shaping::Advanced, Some(align));
    buffer.shape_until_scroll(system, false);
    // Lines align within the widest one: lay out again at its width.
    let widest = buffer.layout_runs().map(|r| r.line_w).fold(0.0, f32::max);
    buffer.set_size(Some(widest), None);
    buffer.shape_until_scroll(system, false);
    let mut glyphs = Vec::new();
    let (mut width, mut height) = (0.0f64, 0.0f64);
    for run in buffer.layout_runs() {
        width = width.max(f64::from(run.line_w));
        height = height.max(f64::from(run.line_top + run.line_height));
        for g in run.glyphs {
            let p = g.physical((0.0, run.line_y), 1.0);
            glyphs.push((p.cache_key, p.x, p.y));
        }
    }
    (height > 0.0).then_some((glyphs, [width, height]))
}

fn render_glyphs(
    system: &mut FontSystem,
    swash: &mut SwashCache,
    shaped: &[(cosmic_text::CacheKey, i32, i32)],
) -> Vec<GlyphImage> {
    let mut out = Vec::with_capacity(shaped.len());
    for &(key, x, y) in shaped {
        let Some(image) = swash.get_image_uncached(system, key) else {
            continue;
        };
        let (w, h) = (
            image.placement.width as usize,
            image.placement.height as usize,
        );
        let coverage = match image.content {
            SwashContent::Mask => image.data,
            SwashContent::Color => image.data.as_chunks::<4>().0.iter().map(|p| p[3]).collect(),
            SwashContent::SubpixelMask => image
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[0].max(p[1]).max(p[2]))
                .collect(),
        };
        if w == 0 || h == 0 || coverage.len() < w * h {
            continue;
        }
        out.push(GlyphImage {
            x: x + image.placement.left,
            y: y - image.placement.top,
            w,
            h,
            coverage,
        });
    }
    out
}

fn raster(
    content: &TextContent,
    unit: f64,
    glyphs: &[GlyphImage],
    block: [f64; 2],
    max_size: u32,
) -> Option<TextMask> {
    let ink = glyphs.iter().fold(Bounds::EMPTY, |b, g| {
        b.union(Bounds([g.x, g.y, g.x + g.w as i32, g.y + g.h as i32]))
    });
    if ink.is_empty() {
        return None;
    }
    let outline = (content.outline.enabled && content.outline.width > 0.0)
        .then_some(content.outline.width * unit);
    let silhouette = ink.grow(outline.map_or(0, |r| r.ceil() as i32 + 1));
    let shadow = content.shadow.enabled.then(|| {
        let offset = [content.shadow.x, content.shadow.y].map(|v| (v * unit).round() as i32);
        let sigma = content.shadow.blur * unit;
        (offset, sigma)
    });
    let mut region = silhouette;
    if let Some((offset, sigma)) = shadow {
        region = region.union(
            silhouette
                .shift(offset)
                .grow((3.0 * sigma).ceil() as i32 + 1),
        );
    }
    let max = max_size.max(1) as i32;
    region.0[2] = region.0[2].min(region.0[0] + max);
    region.0[3] = region.0[3].min(region.0[1] + max);
    let [w, h] = region.size();
    let [x0, y0] = [region.0[0], region.0[1]];

    // Glyph coverage, drawn "over" where glyphs overlap.
    let mut fill = vec![0.0f32; w * h];
    for g in glyphs {
        for gy in 0..g.h {
            let y = g.y + gy as i32 - y0;
            if !(0..h as i32).contains(&y) {
                continue;
            }
            for gx in 0..g.w {
                let x = g.x + gx as i32 - x0;
                if !(0..w as i32).contains(&x) {
                    continue;
                }
                let c = f32::from(g.coverage[gy * g.w + gx]) / 255.0;
                let f = &mut fill[y as usize * w + x as usize];
                *f = *f + c - *f * c;
            }
        }
    }
    let sil = match outline {
        Some(r) => outline_coverage(&fill, w, h, r as f32),
        None => fill.clone(),
    };
    let shade = match shadow {
        Some(([dx, dy], sigma)) => {
            let mut s = vec![0.0f32; w * h];
            for y in 0..h as i32 {
                let sy = y - dy;
                if !(0..h as i32).contains(&sy) {
                    continue;
                }
                for x in 0..w as i32 {
                    let sx = x - dx;
                    if (0..w as i32).contains(&sx) {
                        s[(y as usize) * w + x as usize] = sil[sy as usize * w + sx as usize];
                    }
                }
            }
            gaussian_blur(&mut s, w, h, sigma);
            s
        }
        None => vec![0.0; w * h],
    };
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let pixels = (0..w * h)
        .map(|i| [byte(fill[i]), byte(sil[i]), byte(shade[i]), 255])
        .collect();
    Some(TextMask {
        size: [w as u32, h as u32],
        pixels,
        origin: [x0, y0],
        block,
    })
}

/// The glyphs plus an outline `r` pixels wide around them: coverage falls off
/// over one pixel at `r` from the glyph edge (pixels at least half covered).
fn outline_coverage(fill: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    let inside: Vec<bool> = fill.iter().map(|&c| c >= 0.5).collect();
    let dist2 = distance_transform(&inside, w, h);
    fill.iter()
        .zip(dist2)
        .map(|(&f, d2)| {
            if d2 == 0.0 {
                return 1.0f32.max(f);
            }
            // Pixel centers one apart: the edge is about half a pixel nearer.
            let ring = (r - d2.sqrt() + 1.0).clamp(0.0, 1.0);
            f.max(ring)
        })
        .collect()
}

/// Squared Euclidean distance from each pixel to the nearest `inside` one
/// (Felzenszwalb and Huttenlocher), in pixels².
fn distance_transform(inside: &[bool], w: usize, h: usize) -> Vec<f32> {
    const FAR: f32 = 1e20;
    let mut d: Vec<f32> = inside.iter().map(|&i| if i { 0.0 } else { FAR }).collect();
    let mut line = Vec::new();
    for x in 0..w {
        line.clear();
        line.extend((0..h).map(|y| d[y * w + x]));
        let out = edt_1d(&line);
        for (y, v) in out.into_iter().enumerate() {
            d[y * w + x] = v;
        }
    }
    for y in 0..h {
        let out = edt_1d(&d[y * w..(y + 1) * w]);
        d[y * w..(y + 1) * w].copy_from_slice(&out);
    }
    d
}

/// The 1D squared distance transform of a sampled function `f`.
fn edt_1d(f: &[f32]) -> Vec<f32> {
    let n = f.len();
    let mut out = vec![0.0; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f32; n + 1];
    let mut k = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    let sq = |q: usize| (q * q) as f32;
    for q in 1..n {
        loop {
            let p = v[k];
            let s = ((f[q] + sq(q)) - (f[p] + sq(p))) / (2.0 * (q as f32 - p as f32));
            if s <= z[k] && k > 0 {
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f32::INFINITY;
                break;
            }
        }
    }
    k = 0;
    for (q, o) in out.iter_mut().enumerate() {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        let p = v[k];
        let dq = q as f32 - p as f32;
        *o = dq * dq + f[p];
    }
    out
}

/// Approximates a Gaussian blur with standard deviation `sigma` (pixels) by
/// three box blurs, horizontally then vertically. Pixels outside count as 0.
fn gaussian_blur(buf: &mut [f32], w: usize, h: usize, sigma: f64) {
    if sigma < 0.25 {
        return;
    }
    let mut tmp = Vec::new();
    for radius in box_radii(sigma) {
        for y in 0..h {
            box_blur_line(&mut buf[y * w..(y + 1) * w], radius, &mut tmp);
        }
        let mut column = vec![0.0; h];
        for x in 0..w {
            for y in 0..h {
                column[y] = buf[y * w + x];
            }
            box_blur_line(&mut column, radius, &mut tmp);
            for y in 0..h {
                buf[y * w + x] = column[y];
            }
        }
    }
}

/// Radii of three box blurs whose sum approximates a Gaussian with
/// standard deviation `sigma` (W. Jarosz, "Fast image convolutions").
fn box_radii(sigma: f64) -> [usize; 3] {
    let n = 3.0;
    let ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut lower = ideal.floor() as i64;
    if lower % 2 == 0 {
        lower -= 1;
    }
    let lower = lower.max(1);
    let upper = lower + 2;
    let l = lower as f64;
    let m = ((12.0 * sigma * sigma - n * l * l - 4.0 * n * l - 3.0 * n) / (-4.0 * l - 4.0))
        .round()
        .clamp(0.0, 3.0) as usize;
    let mut out = [0; 3];
    for (i, r) in out.iter_mut().enumerate() {
        let size = if i < m { lower } else { upper };
        *r = ((size - 1) / 2) as usize;
    }
    out
}

/// A box blur of `radius` over one line, in place; outside counts as 0.
fn box_blur_line(line: &mut [f32], radius: usize, tmp: &mut Vec<f32>) {
    if radius == 0 {
        return;
    }
    tmp.clear();
    tmp.extend_from_slice(line);
    let n = line.len() as i64;
    let r = radius as i64;
    let scale = 1.0 / (2 * r + 1) as f64;
    let at = |i: i64| -> f64 {
        if (0..n).contains(&i) {
            f64::from(tmp[i as usize])
        } else {
            0.0
        }
    };
    let mut sum: f64 = (-r..=r).map(at).sum();
    for i in 0..n {
        line[i as usize] = (sum * scale) as f32;
        sum += at(i + r + 1) - at(i - r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(text: &str) -> TextContent {
        TextContent {
            text: text.into(),
            size: 40.0,
            ..TextContent::default()
        }
    }

    /// Only the bundled font, without the system's: quick, and the same on
    /// every machine.
    fn fonts() -> Fonts {
        let mut db = Database::new();
        db.load_font_data(INTER.to_vec());
        db.load_font_data(INTER_ITALIC.to_vec());
        Fonts {
            base: Some(FontSystem::new_with_locale_and_db(LOCALE.into(), db)),
            ..Fonts::default()
        }
    }

    #[test]
    fn family_list_is_sorted_and_deduplicated() {
        let mut db = Database::new();
        db.load_font_data(INTER.to_vec());
        db.load_font_data(INTER_ITALIC.to_vec());
        // Upright and italic share the family: listed once.
        assert_eq!(families_of(&db), [DEFAULT_FAMILY]);
    }

    fn sum(mask: &TextMask, channel: usize) -> u64 {
        mask.pixels.iter().map(|p| u64::from(p[channel])).sum()
    }

    #[test]
    fn rasterizes_glyphs_inside_the_block() {
        let mut f = fonts();
        let m = rasterize(&mut f, &content("Hg"), 1.0, 4096).unwrap();
        assert!(sum(&m, 0) > 0);
        assert_eq!(m.block[1], 48.0, "one line of 40 × 1.2");
        assert!(m.block[0] > 30.0 && m.block[0] < 70.0, "{:?}", m.block);
        // Without outline or shadow, the silhouette is the fill.
        assert!(m.pixels.iter().all(|p| p[0] == p[1] && p[2] == 0));
        // Ink sits inside the block, give or take side bearings.
        assert!(m.origin[0] >= -2 && m.origin[1] >= 0, "{:?}", m.origin);
    }

    #[test]
    fn empty_and_blank_text_draw_nothing() {
        let mut f = fonts();
        assert_eq!(rasterize(&mut f, &content(""), 1.0, 4096), None);
        assert_eq!(rasterize(&mut f, &content("   "), 1.0, 4096), None);
    }

    #[test]
    fn same_input_same_mask() {
        let c = TextContent {
            outline: mvs_core::project::Outline {
                enabled: true,
                ..Default::default()
            },
            shadow: mvs_core::project::Shadow {
                enabled: true,
                ..Default::default()
            },
            ..content("Same ÅÄÖ")
        };
        let a = rasterize(&mut fonts(), &c, 1.5, 4096);
        let b = rasterize(&mut fonts(), &c, 1.5, 4096);
        assert!(a.is_some());
        assert_eq!(a, b);
    }

    #[test]
    fn lines_stack_and_align() {
        let mut f = fonts();
        let mut ink_left = |align| {
            let c = TextContent {
                align,
                ..content("Wide line here\ni")
            };
            let m = rasterize(&mut f, &c, 1.0, 4096).unwrap();
            assert_eq!(m.block[1], 96.0, "two lines");
            // The second line's leftmost ink column, in block pixels.
            let [w, h] = m.size.map(|v| v as usize);
            let row0 = (60 - m.origin[1]) as usize;
            let col = (0..w)
                .find(|&x| (row0..h).any(|y| m.pixels[y * w + x][0] > 128))
                .unwrap();
            col as i32 + m.origin[0]
        };
        let (l, c, r) = (
            ink_left(TextAlign::Left),
            ink_left(TextAlign::Center),
            ink_left(TextAlign::Right),
        );
        assert!(l < c && c < r, "{l} {c} {r}");
    }

    #[test]
    fn weight_and_size_change_the_ink() {
        let mut f = fonts();
        let regular = rasterize(&mut f, &content("Bold"), 1.0, 4096).unwrap();
        let bold = TextContent {
            weight: 800,
            ..content("Bold")
        };
        let bold = rasterize(&mut f, &bold, 1.0, 4096).unwrap();
        assert!(
            sum(&bold, 0) > sum(&regular, 0) * 5 / 4,
            "variable weight applies"
        );
        let double = rasterize(&mut f, &content("Bold"), 2.0, 4096).unwrap();
        let ratio = sum(&double, 0) as f64 / sum(&regular, 0) as f64;
        assert!(
            (3.5..4.5).contains(&ratio),
            "area scales with unit²: {ratio}"
        );
    }

    #[test]
    fn outline_grows_the_silhouette_by_its_width() {
        let mut f = fonts();
        let c = TextContent {
            outline: mvs_core::project::Outline {
                enabled: true,
                width: 3.0,
                color: "#000000".into(),
            },
            ..content("I")
        };
        let m = rasterize(&mut f, &c, 1.0, 4096).unwrap();
        let [w, h] = m.size.map(|v| v as usize);
        let mid = h / 2;
        let row: Vec<_> = (0..w).map(|x| m.pixels[mid * w + x]).collect();
        let span = |ch: usize| row.iter().filter(|p| p[ch] > 127).count() as i64;
        let grown = span(1) - span(0);
        assert!((5..=7).contains(&grown), "3 px each side: {grown}");
        assert!(sum(&m, 1) > sum(&m, 0));
    }

    #[test]
    fn shadow_is_offset_and_blurred() {
        let mut f = fonts();
        let c = TextContent {
            shadow: mvs_core::project::Shadow {
                enabled: true,
                x: 10.0,
                y: 0.0,
                blur: 2.0,
                color: "#000000".into(),
            },
            ..content("I")
        };
        let m = rasterize(&mut f, &c, 1.0, 4096).unwrap();
        let [w, h] = m.size.map(|v| v as usize);
        let centroid = |ch: usize| {
            let (mut s, mut n) = (0.0, 0.0);
            for y in 0..h {
                for x in 0..w {
                    let v = f64::from(m.pixels[y * w + x][ch]);
                    s += v * x as f64;
                    n += v;
                }
            }
            s / n
        };
        let shift = centroid(2) - centroid(0);
        assert!((shift - 10.0).abs() < 0.5, "{shift}");
        // The blur keeps the total coverage (nothing is cut off).
        let ratio = sum(&m, 2) as f64 / sum(&m, 1) as f64;
        assert!((ratio - 1.0).abs() < 0.03, "{ratio}");
    }

    #[test]
    fn masks_are_capped() {
        let mut f = fonts();
        let m = rasterize(&mut f, &content("Long text"), 4.0, 64).unwrap();
        assert!(m.size[0] <= 64 && m.size[1] <= 64);
    }

    #[test]
    fn distance_transform_matches_brute_force() {
        let (w, h) = (9, 7);
        let inside: Vec<bool> = (0..w * h).map(|i| i == 3 * w + 4 || i == 10).collect();
        let d = distance_transform(&inside, w, h);
        for y in 0..h {
            for x in 0..w {
                let best = inside
                    .iter()
                    .enumerate()
                    .filter(|(_, i)| **i)
                    .map(|(j, _)| {
                        let (jx, jy) = ((j % w) as f32, (j / w) as f32);
                        (jx - x as f32).powi(2) + (jy - y as f32).powi(2)
                    })
                    .fold(f32::MAX, f32::min);
                assert_eq!(d[y * w + x], best, "({x}, {y})");
            }
        }
    }

    #[test]
    fn box_blurs_approximate_the_gaussian() {
        for sigma in [0.5, 1.0, 3.0, 10.0, 40.0] {
            let r = box_radii(sigma);
            // Variance of a box of radius r is ((2r+1)² − 1) / 12.
            let var: f64 = r
                .iter()
                .map(|&r| ((2 * r + 1) as f64).powi(2) - 1.0)
                .sum::<f64>()
                / 12.0;
            assert!(
                (var.sqrt() - sigma).abs() < 0.5 + sigma * 0.05,
                "{sigma}: {r:?}"
            );
        }
        let mut line = vec![0.0; 21];
        line[10] = 1.0;
        let mut tmp = Vec::new();
        box_blur_line(&mut line, 2, &mut tmp);
        assert!((line.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert_eq!(line[8], line[12]);
        assert_eq!(line[7], 0.0);
    }

    #[test]
    fn fonts_decode() {
        assert_eq!(decode_font(INTER.to_vec()).unwrap().len(), INTER.len());
        assert!(decode_font(b"not a font at all".to_vec()).is_err());
        assert!(decode_font(b"wOF2garbage".to_vec()).is_err());
    }

    #[test]
    fn file_fonts_shadow_installed_families() {
        let mut f = fonts();
        // Inter again, as a file: the file's faces are the only "Inter".
        f.add_file("fonts/inter.ttf", &Arc::new(INTER.to_vec()));
        let (system, family, _) = f.resolve(&FontRef::File("fonts/inter.ttf".into())).unwrap();
        assert_eq!(family, DEFAULT_FAMILY);
        let inter_faces = system
            .db()
            .faces()
            .filter(|face| face.families.iter().any(|(n, _)| n == DEFAULT_FAMILY))
            .count();
        assert_eq!(inter_faces, 1, "the file's one face, not the bundled two");
        assert!(f.resolve(&FontRef::File("missing.ttf".into())).is_none());
        let c = TextContent {
            font: FontRef::File("fonts/inter.ttf".into()),
            ..content("File")
        };
        assert!(rasterize(&mut f, &c, 1.0, 4096).is_some());
    }
}
