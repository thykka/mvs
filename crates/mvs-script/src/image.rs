//! Image data on the CPU (`features/compositor.md` → Image layer): decoding
//! PNG and JPEG and building the mip chain. Decoding is slow for big images,
//! so the app does it on a background thread for image layers, and a script's
//! worker does it for `load_image` (`crate::assets`). The renderer uploads
//! the result with `mvs_render::image_layer::ImageTexture`.

use std::path::Path;
use std::sync::OnceLock;

use mvs_core::color::{linear_to_srgb, srgb_to_linear};

/// An RGBA8 image (sRGB-encoded, straight alpha) with its full mip chain.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageData {
    /// Level 0 first, each half the previous size (rounded down, at least 1),
    /// down to 1×1.
    pub levels: Vec<MipLevel>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MipLevel {
    pub size: [u32; 2],
    /// `size[0] × size[1] × 4` bytes, rows top to bottom.
    pub pixels: Vec<u8>,
}

impl ImageData {
    /// Builds the mip chain of a `size` image. `None` if `pixels` doesn't
    /// hold `size` RGBA8 pixels or the image is empty.
    pub fn new(size: [u32; 2], pixels: Vec<u8>) -> Option<Self> {
        let [w, h] = size;
        if w == 0 || h == 0 || pixels.len() as u64 != u64::from(w) * u64::from(h) * 4 {
            return None;
        }
        let mut levels = vec![MipLevel { size, pixels }];
        while let Some(next) = levels.last().and_then(downsample) {
            levels.push(next);
        }
        Some(Self { levels })
    }

    /// Level 0's size.
    pub fn size(&self) -> [u32; 2] {
        self.levels[0].size
    }

    /// The first level whose sides fit in `max_side`, the largest texture the
    /// device takes. Bigger images lose their top levels.
    pub fn first_level_within(&self, max_side: u32) -> usize {
        self.levels
            .iter()
            .position(|l| l.size[0] <= max_side && l.size[1] <= max_side)
            .unwrap_or(self.levels.len() - 1)
    }
}

/// Decodes a PNG or JPEG file and builds its mip chain.
pub fn decode(path: &Path) -> Result<ImageData, String> {
    let img = ::image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?
        .into_rgba8();
    let size = [img.width(), img.height()];
    ImageData::new(size, img.into_raw()).ok_or_else(|| "the image is empty".to_string())
}

/// Decodes a PNG or JPEG file already read into memory, and builds its mip
/// chain.
pub fn decode_bytes(bytes: &[u8]) -> Result<ImageData, String> {
    let img = ::image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?
        .into_rgba8();
    let size = [img.width(), img.height()];
    ImageData::new(size, img.into_raw()).ok_or_else(|| "the image is empty".to_string())
}

/// A PNG or JPEG file's size in pixels, from its header, without decoding it.
pub fn dimensions(path: &Path) -> Result<[u32; 2], String> {
    let (w, h) = ::image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_dimensions()
        .map_err(|e| e.to_string())?;
    Ok([w, h])
}

/// sRGB byte → linear, as a table.
fn to_linear(c: u8) -> f32 {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))[c as usize]
}

fn to_byte(c: f32) -> u8 {
    (c.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The next mip level: each pixel averages a 2×2 block (the last row or
/// column repeats on odd sizes), in linear light and weighted by alpha, so
/// transparent pixels don't darken the edges. `None` at 1×1.
fn downsample(level: &MipLevel) -> Option<MipLevel> {
    let [w, h] = level.size;
    if w == 1 && h == 1 {
        return None;
    }
    let size = [(w / 2).max(1), (h / 2).max(1)];
    let mut pixels = Vec::with_capacity(size[0] as usize * size[1] as usize * 4);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let mut rgb = [0.0f32; 3];
            let mut alpha = 0.0;
            for (sx, sy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let px = (2 * x + sx).min(w - 1);
                let py = (2 * y + sy).min(h - 1);
                let i = ((py * w + px) * 4) as usize;
                let a = f32::from(level.pixels[i + 3]) / 255.0;
                for (c, out) in rgb.iter_mut().enumerate() {
                    *out += to_linear(level.pixels[i + c]) * a;
                }
                alpha += a;
            }
            for c in rgb {
                let straight = if alpha > 0.0 { c / alpha } else { 0.0 };
                pixels.push(to_byte(linear_to_srgb(straight)));
            }
            pixels.push(to_byte(alpha / 4.0));
        }
    }
    Some(MipLevel { size, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(size: [u32; 2], rgba: [u8; 4]) -> Vec<u8> {
        rgba.repeat((size[0] * size[1]) as usize)
    }

    #[test]
    fn the_chain_halves_down_to_one_pixel() {
        let img = ImageData::new([10, 3], solid([10, 3], [1, 2, 3, 255])).unwrap();
        let sizes: Vec<_> = img.levels.iter().map(|l| l.size).collect();
        assert_eq!(sizes, [[10, 3], [5, 1], [2, 1], [1, 1]]);
        for l in &img.levels {
            assert_eq!(l.pixels.len() as u32, l.size[0] * l.size[1] * 4);
        }
    }

    #[test]
    fn solid_colors_survive_every_level() {
        let img = ImageData::new([7, 5], solid([7, 5], [200, 100, 30, 128])).unwrap();
        for l in &img.levels {
            assert!(l.pixels.chunks(4).all(|p| p == [200, 100, 30, 128]));
        }
    }

    #[test]
    fn averaging_is_in_linear_light() {
        // Black and white average to linear 0.5, which is sRGB 188, not 128.
        let px = [0, 0, 0, 255, 255, 255, 255, 255].to_vec();
        let img = ImageData::new([2, 1], px).unwrap();
        assert_eq!(img.levels[1].pixels, [188, 188, 188, 255]);
    }

    #[test]
    fn transparent_pixels_dont_darken_the_average() {
        // Opaque red next to transparent black: the color stays red.
        let px = [255, 0, 0, 255, 0, 0, 0, 0].to_vec();
        let img = ImageData::new([2, 1], px).unwrap();
        assert_eq!(img.levels[1].pixels, [255, 0, 0, 128]);
        // Fully transparent stays transparent black.
        let img = ImageData::new([2, 2], vec![0; 16]).unwrap();
        assert_eq!(img.levels[1].pixels, [0, 0, 0, 0]);
    }

    #[test]
    fn bad_input_is_rejected() {
        assert!(ImageData::new([0, 4], Vec::new()).is_none());
        assert!(ImageData::new([2, 2], vec![0; 15]).is_none());
    }

    #[test]
    fn oversized_images_start_at_a_smaller_level() {
        let img = ImageData::new([20, 6], solid([20, 6], [0; 4])).unwrap();
        assert_eq!(img.first_level_within(8192), 0);
        assert_eq!(img.first_level_within(20), 0);
        assert_eq!(img.first_level_within(19), 1);
        assert_eq!(img.first_level_within(5), 2);
        assert_eq!(img.first_level_within(0), img.levels.len() - 1);
    }
}
