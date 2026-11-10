//! Colors as the project stores them: `#rrggbb` or `#rrggbbaa`, sRGB with
//! straight alpha (`DESIGN.md` → Rendering).

/// Parses `#rrggbb` or `#rrggbbaa` into sRGB `[0, 1]` components.
pub fn parse_hex(s: &str) -> Option<[f32; 4]> {
    let hex = s.strip_prefix('#')?;
    if !(hex.len() == 6 || hex.len() == 8) || !hex.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    let a = if hex.len() == 8 { byte(6)? } else { 255 };
    Some([byte(0)?, byte(2)?, byte(4)?, a].map(|b| f32::from(b) / 255.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_colors() {
        assert_eq!(parse_hex("#ff0080"), Some([1.0, 0.0, 128.0 / 255.0, 1.0]));
        assert_eq!(parse_hex("#00000080"), Some([0.0, 0.0, 0.0, 128.0 / 255.0]));
        assert_eq!(parse_hex("#FFFFFF"), Some([1.0; 4]));
        assert_eq!(parse_hex("ff0080"), None);
        assert_eq!(parse_hex("#ff008"), None);
        assert_eq!(parse_hex("#gg0080"), None);
        assert_eq!(parse_hex("#ff00€"), None);
    }
}
