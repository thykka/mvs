//! Pixel-mode glyphs, hinted for 1-bit output
//! (`features/script-drawing.md` → Pixel mode).
//!
//! Text without anti-aliasing needs strokes on whole pixels, or thin ones
//! fall under the half-coverage threshold and vanish. swash hints only in a
//! light mode meant for anti-aliased text, so pixel mode hints with skrifa
//! (the library swash reads fonts with) in its full 1-bit mode: the font's
//! own instructions, or the autohinter for a font without them (Inter). It
//! fills the hinted outline with zeno, as swash does.
//!
//! Hinting changes glyph widths, so pixel-mode layout places glyphs by
//! their hinted advances ([`Hinter::advance`]).

use std::collections::BTreeMap;

use skrifa::instance::{Location, Size};
use skrifa::outline::{DrawSettings, Engine, HintingInstance, HintingOptions, OutlinePen, Target};
use skrifa::{FontRef, GlyphId, MetadataProvider, Tag};
use swash::zeno::{Command, Format, Mask, Vector};

use crate::fonts::{Face, GlyphBitmap, GlyphKey};

/// Hinting setups kept, most recently used last; past it the oldest goes.
const MAX_INSTANCES: usize = 8;
/// Hinted advances kept; past it the cache starts over.
const MAX_ADVANCES: usize = 16_384;

/// The shear of synthesized italic, as cosmic-text draws it (14°).
const FAKE_ITALIC_SHEAR: f32 = 0.249_328;

/// One face at one size and weight.
type InstanceKey = (u64, u32, u16);

/// Hints glyphs for pixel mode, keeping each hinting setup and advance.
#[derive(Default)]
pub struct Hinter {
    instances: Vec<(InstanceKey, Option<HintingInstance>)>,
    advances: BTreeMap<(InstanceKey, u16), Option<f32>>,
}

impl std::fmt::Debug for Hinter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hinter")
    }
}

/// The face as skrifa reads it.
fn font_ref(face: &Face) -> Option<FontRef<'_>> {
    FontRef::from_index(face.font.data(), face.index).ok()
}

/// A variable font's location for `weight` (its `wght` axis), else the
/// default.
fn location(font: &FontRef, weight: u16) -> Location {
    font.axes()
        .location([(Tag::new(b"wght"), f32::from(weight))])
}

/// Collects an outline as zeno commands, flipped to y down and sheared for
/// synthesized italic.
struct Pen {
    commands: Vec<Command>,
    shear: f32,
}

impl Pen {
    fn point(&self, x: f32, y: f32) -> Vector {
        Vector::new(x + self.shear * y, -y)
    }
}

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.commands.push(Command::MoveTo(self.point(x, y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.commands.push(Command::LineTo(self.point(x, y)));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let c = Command::QuadTo(self.point(cx, cy), self.point(x, y));
        self.commands.push(c);
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let c = Command::CurveTo(self.point(ax, ay), self.point(bx, by), self.point(x, y));
        self.commands.push(c);
    }
    fn close(&mut self) {
        self.commands.push(Command::Close);
    }
}

impl Hinter {
    /// The hinting setup for `face` at `px` pixels per em and `weight`.
    /// `None` when the face can't be hinted (then glyphs draw unhinted).
    fn instance(&mut self, face: &Face, px: u32, weight: u16) -> Option<&HintingInstance> {
        let key = (face.key, px, weight);
        let at = match self.instances.iter().position(|(k, _)| *k == key) {
            Some(at) => at,
            None => {
                let built = font_ref(face).and_then(|font| {
                    let options = HintingOptions {
                        engine: Engine::AutoFallback,
                        target: Target::Mono,
                    };
                    let loc = location(&font, weight);
                    #[allow(clippy::cast_precision_loss)]
                    let size = Size::new(px as f32);
                    HintingInstance::new(&font.outline_glyphs(), size, &loc, options).ok()
                });
                if self.instances.len() >= MAX_INSTANCES {
                    self.instances.remove(0);
                }
                self.instances.push((key, built));
                self.instances.len() - 1
            }
        };
        // Most recently used last.
        let entry = self.instances.remove(at);
        self.instances.push(entry);
        self.instances.last()?.1.as_ref()
    }

    /// Draws `glyph` hinted into a pen. Returns the pen and the hinted
    /// advance in whole pixels; `None` when the face has no outline for it
    /// or can't be hinted.
    fn draw(
        &mut self,
        face: &Face,
        px: u32,
        weight: u16,
        glyph: u16,
        shear: f32,
    ) -> Option<(Pen, f32)> {
        let font = font_ref(face)?;
        let outlines = font.outline_glyphs();
        let outline = outlines.get(GlyphId::new(u32::from(glyph)))?;
        let instance = self.instance(face, px, weight)?;
        let mut pen = Pen {
            commands: Vec::new(),
            shear,
        };
        let metrics = outline
            .draw(DrawSettings::hinted(instance, false), &mut pen)
            .ok()?;
        let advance = metrics.advance_width.or_else(|| {
            #[allow(clippy::cast_precision_loss)]
            let size = Size::new(px as f32);
            font.glyph_metrics(size, &location(&font, weight))
                .advance_width(GlyphId::new(u32::from(glyph)))
        })?;
        Some((pen, advance.round()))
    }

    /// `glyph`'s hinted advance at `px` pixels per em, in whole pixels.
    /// `None` when it can't be hinted: then its unhinted advance applies.
    pub fn advance(&mut self, face: &Face, px: u32, weight: u16, glyph: u16) -> Option<f32> {
        let key = ((face.key, px, weight), glyph);
        if let Some(known) = self.advances.get(&key) {
            return *known;
        }
        if self.advances.len() >= MAX_ADVANCES {
            self.advances.clear();
        }
        let advance = self
            .draw(face, px, weight, glyph, 0.0)
            .map(|(_, advance)| advance);
        self.advances.insert(key, advance);
        advance
    }

    /// Draws a glyph's coverage hinted at `key.px` pixels per em. `None` for
    /// a glyph with no ink, or one the face can't hint (no outline, as for
    /// color or bitmap glyphs).
    pub fn rasterize(&mut self, face: &Face, key: &GlyphKey) -> Option<GlyphBitmap> {
        let shear = if key.fake_italic {
            FAKE_ITALIC_SHEAR
        } else {
            0.0
        };
        let (pen, _) = self.draw(face, key.px, key.weight, key.glyph, shear)?;
        if pen.commands.is_empty() {
            return None;
        }
        let (coverage, placement) = Mask::new(&pen.commands[..]).format(Format::Alpha).render();
        if coverage.iter().all(|c| *c == 0) {
            return None;
        }
        Some(GlyphBitmap {
            w: placement.width,
            h: placement.height,
            left: placement.left,
            top: -placement.top,
            coverage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts::{ScriptFont, Shaper, bundled_db};

    fn inter_face(shaper: &mut Shaper) -> Face {
        let layout = shaper.layout(&ScriptFont::default(), 12.0, "l", false);
        layout.runs[0].face.clone()
    }

    fn key(face: &Face, glyph: u16, px: u32) -> GlyphKey {
        GlyphKey {
            face: face.key,
            glyph,
            px,
            weight: 400,
            fake_italic: false,
        }
    }

    #[test]
    fn hinted_stems_are_whole_pixels() {
        let mut shaper = Shaper::new(Some(bundled_db()));
        let face = inter_face(&mut shaper);
        let glyph = shaper.layout(&ScriptFont::default(), 9.0, "l", false).runs[0].glyphs[0].id;
        let mut hinter = Hinter::default();
        for px in 7..=16 {
            let b = hinter.rasterize(&face, &key(&face, glyph, px)).unwrap();
            // An "l" is one vertical stem: hinted, every row of it is set
            // in at least one pixel, so it never breaks up.
            for row in 0..b.h {
                let line = &b.coverage[(row * b.w) as usize..((row + 1) * b.w) as usize];
                assert!(line.iter().any(|c| *c >= 128), "{px} px, row {row}");
            }
        }
    }

    #[test]
    fn advances_are_whole_pixels_and_grow_with_the_size() {
        let mut shaper = Shaper::new(Some(bundled_db()));
        let face = inter_face(&mut shaper);
        let glyph = shaper.layout(&ScriptFont::default(), 9.0, "W", false).runs[0].glyphs[0].id;
        let mut hinter = Hinter::default();
        let mut last = 0.0;
        for px in [6, 10, 14, 20, 40] {
            let a = hinter.advance(&face, px, 400, glyph).unwrap();
            assert_eq!(a.fract(), 0.0);
            assert!(a > last, "{px}: {a} after {last}");
            last = a;
        }
    }

    #[test]
    fn synthesized_italic_leans_right() {
        let mut shaper = Shaper::new(Some(bundled_db()));
        let face = inter_face(&mut shaper);
        let glyph = shaper.layout(&ScriptFont::default(), 9.0, "l", false).runs[0].glyphs[0].id;
        let mut hinter = Hinter::default();
        let upright = hinter.rasterize(&face, &key(&face, glyph, 40)).unwrap();
        let mut k = key(&face, glyph, 40);
        k.fake_italic = true;
        let leaning = hinter.rasterize(&face, &k).unwrap();
        assert!(leaning.w > upright.w + 4, "{} vs {}", leaning.w, upright.w);
    }
}
