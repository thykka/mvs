//! The text layer's content (`DESIGN.md` → Layers → Text).
//!
//! Sizes and distances are in units (`features/compositor.md` → Spatial
//! units), colors are `#rrggbb` or `#rrggbbaa` sRGB.

use serde::{Deserialize, Serialize};

use crate::color::parse_hex;

/// The largest text size, in units. Bounds the rasterized texture.
pub const MAX_TEXT_SIZE: f64 = 2000.0;

/// Largest outline width, shadow offset and shadow blur, in units.
pub const MAX_EFFECT_SIZE: f64 = 500.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextContent {
    /// The text. `\n` starts a new line; lines don't wrap.
    pub text: String,
    pub font: FontRef,
    /// 100 (thin) to 900 (black); 400 is regular, 700 bold.
    pub weight: u16,
    pub italic: bool,
    /// The font size (em) in units.
    pub size: f64,
    /// Line spacing as a multiple of `size`.
    pub line_height: f64,
    pub color: String,
    /// How lines line up with each other.
    pub align: TextAlign,
    /// Which point of the text block sits on the same point of the canvas.
    pub anchor: TextAnchor,
    /// Moves the block from its anchor, in units (y down).
    pub offset_x: f64,
    pub offset_y: f64,
    pub outline: Outline,
    pub shadow: Shadow,
}

impl Default for TextContent {
    fn default() -> Self {
        Self {
            text: "Text".into(),
            font: FontRef::default(),
            weight: 400,
            italic: false,
            size: 96.0,
            line_height: 1.2,
            color: "#ffffff".into(),
            align: TextAlign::Center,
            anchor: TextAnchor::Center,
            offset_x: 0.0,
            offset_y: 0.0,
            outline: Outline::default(),
            shadow: Shadow::default(),
        }
    }
}

/// Where a text layer's font comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontRef {
    /// A font family by name: installed on the system, or the bundled
    /// default, [`DEFAULT_FAMILY`].
    Family(String),
    /// A TTF, OTF or WOFF2 file, as a media path.
    File(String),
}

impl Default for FontRef {
    fn default() -> Self {
        Self::Family(DEFAULT_FAMILY.into())
    }
}

/// The font family bundled with the app, so text renders the same on every
/// machine.
pub const DEFAULT_FAMILY: &str = "Inter Variable";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAnchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    #[default]
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl TextAnchor {
    /// The anchor as fractions of a box's width and height, from its top-left.
    pub fn fractions(self) -> [f64; 2] {
        use TextAnchor::*;
        let x = match self {
            TopLeft | Left | BottomLeft => 0.0,
            Top | Center | Bottom => 0.5,
            TopRight | Right | BottomRight => 1.0,
        };
        let y = match self {
            TopLeft | Top | TopRight => 0.0,
            Left | Center | Right => 0.5,
            BottomLeft | Bottom | BottomRight => 1.0,
        };
        [x, y]
    }
}

/// A stroke around the glyphs, outside them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Outline {
    pub enabled: bool,
    /// In units.
    pub width: f64,
    pub color: String,
}

impl Default for Outline {
    fn default() -> Self {
        Self {
            enabled: false,
            width: 4.0,
            color: "#000000".into(),
        }
    }
}

/// A drop shadow of the glyphs and their outline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shadow {
    pub enabled: bool,
    /// Offset in units (y down).
    pub x: f64,
    pub y: f64,
    /// The Gaussian's standard deviation in units, like CSS `blur()`.
    pub blur: f64,
    pub color: String,
}

impl Default for Shadow {
    fn default() -> Self {
        Self {
            enabled: false,
            x: 4.0,
            y: 4.0,
            blur: 6.0,
            color: "#000000b3".into(),
        }
    }
}

impl TextContent {
    pub fn validate(&self) -> Result<(), String> {
        let numbers = [
            self.size,
            self.line_height,
            self.offset_x,
            self.offset_y,
            self.outline.width,
            self.shadow.x,
            self.shadow.y,
            self.shadow.blur,
        ];
        if numbers.iter().any(|v| !v.is_finite()) {
            return Err("text values must be finite numbers".into());
        }
        if !(self.size > 0.0 && self.size <= MAX_TEXT_SIZE) {
            return Err(format!(
                "text size must be above 0 and at most {MAX_TEXT_SIZE}"
            ));
        }
        if !(self.line_height > 0.0 && self.line_height <= 10.0) {
            return Err("text line_height must be above 0 and at most 10".into());
        }
        if !(1..=1000).contains(&self.weight) {
            return Err("text weight must be 1 to 1000".into());
        }
        let effects = [self.outline.width, self.shadow.blur];
        let offsets = [self.shadow.x, self.shadow.y];
        if effects.iter().any(|v| !(0.0..=MAX_EFFECT_SIZE).contains(v))
            || offsets.iter().any(|v| v.abs() > MAX_EFFECT_SIZE)
        {
            return Err(format!(
                "outline width and shadow blur must be 0 to {MAX_EFFECT_SIZE}, \
                 shadow offsets at most {MAX_EFFECT_SIZE} either way"
            ));
        }
        for (name, color) in [
            ("color", &self.color),
            ("outline.color", &self.outline.color),
            ("shadow.color", &self.shadow.color),
        ] {
            if parse_hex(color).is_none() {
                return Err(format!(
                    "text {name} {color:?} isn't a #rrggbb or #rrggbbaa color"
                ));
            }
        }
        match &self.font {
            FontRef::Family(name) if name.trim().is_empty() => {
                Err("text font family can't be empty".into())
            }
            FontRef::File(path) if path.is_empty() => Err("text font file can't be empty".into()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_valid_and_serializes_compactly() {
        let t = TextContent::default();
        assert!(t.validate().is_ok());
        let json = serde_json::to_value(&t).unwrap();
        assert_eq!(
            json["font"],
            serde_json::json!({ "family": "Inter Variable" })
        );
        assert_eq!(json["anchor"], "center");
    }

    #[test]
    fn font_refs_round_trip() {
        let file: FontRef = serde_json::from_str(r#"{ "file": "fonts/a.woff2" }"#).unwrap();
        assert_eq!(file, FontRef::File("fonts/a.woff2".into()));
    }

    #[test]
    fn validation() {
        let bad = |f: fn(&mut TextContent)| {
            let mut t = TextContent::default();
            f(&mut t);
            t.validate().unwrap_err()
        };
        assert!(bad(|t| t.size = 0.0).contains("size"));
        assert!(bad(|t| t.size = f64::NAN).contains("finite"));
        assert!(bad(|t| t.color = "white".into()).contains("color"));
        assert!(bad(|t| t.shadow.color = "#12345".into()).contains("shadow.color"));
        assert!(bad(|t| t.outline.width = -1.0).contains("outline"));
        assert!(bad(|t| t.shadow.x = 1e6).contains("offsets"));
        assert!(bad(|t| t.weight = 0).contains("weight"));
        assert!(bad(|t| t.font = FontRef::Family(" ".into())).contains("family"));
        assert!(bad(|t| t.font = FontRef::File(String::new())).contains("file"));
    }

    #[test]
    fn anchor_fractions() {
        assert_eq!(TextAnchor::TopLeft.fractions(), [0.0, 0.0]);
        assert_eq!(TextAnchor::Center.fractions(), [0.5, 0.5]);
        assert_eq!(TextAnchor::BottomRight.fractions(), [1.0, 1.0]);
        assert_eq!(TextAnchor::Left.fractions(), [0.0, 0.5]);
    }
}
