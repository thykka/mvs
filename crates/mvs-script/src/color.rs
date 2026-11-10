//! Colors as scripts give them (`features/script-drawing.md` → Coordinates
//! and colors): a hex string, a `0xrrggbb` number, or the value `rgb()` and
//! `hsv()` return.
//!
//! A Lua number can't tell `0x0000ff` (opaque blue) from an alpha-carrying
//! `0xrrggbbaa`, so `rgb()` and `hsv()` return `2^32 + 0xrrggbbaa`: plain
//! numbers below `2^24` are opaque RGB, and numbers in `[2^32, 2^33)` carry
//! alpha. Anything else is an error. Components are 8-bit, like hex strings.

use mlua::Value;
use mvs_core::color::parse_hex;

/// sRGB, straight alpha, components in `[0, 1]`.
pub type Rgba = [f32; 4];

/// Marks a packed `0xrrggbbaa` value from `rgb()` or `hsv()`.
const TAGGED: f64 = 4_294_967_296.0; // 2^32

/// Reads a color argument. `Nil` is `None` (use the current color).
pub fn from_lua(v: &Value) -> mlua::Result<Option<Rgba>> {
    let bad = |what: String| {
        mlua::Error::runtime(format!(
            "bad color {what}: expected \"#rrggbb\", \"#rrggbbaa\", 0xrrggbb, rgb() or hsv()"
        ))
    };
    let n = match v {
        Value::Nil => return Ok(None),
        Value::String(s) => {
            let s = s.to_string_lossy();
            return parse_hex(&s)
                .map(Some)
                .ok_or_else(|| bad(format!("\"{s}\"")));
        }
        Value::Integer(i) => *i as f64,
        Value::Number(n) => *n,
        other => return Err(bad(format!("(a {})", other.type_name()))),
    };
    from_number(n).map(Some).ok_or_else(|| bad(format!("{n}")))
}

/// A color number: `0xrrggbb` (opaque) or a tagged `0xrrggbbaa`.
pub fn from_number(n: f64) -> Option<Rgba> {
    if n.fract() != 0.0 || n < 0.0 {
        return None;
    }
    let byte = |v: u64, shift: u32| ((v >> shift) & 0xff) as f32 / 255.0;
    if n < 16_777_216.0 {
        let v = n as u64;
        Some([byte(v, 16), byte(v, 8), byte(v, 0), 1.0])
    } else if (TAGGED..2.0 * TAGGED).contains(&n) {
        let v = (n - TAGGED) as u64;
        Some([byte(v, 24), byte(v, 16), byte(v, 8), byte(v, 0)])
    } else {
        None
    }
}

/// `rgb(r, g, b, [a])`: components in `[0, 1]`, clamped, rounded to 8 bits.
pub fn pack(rgba: Rgba) -> f64 {
    let v = rgba.iter().fold(0u64, |acc, c| {
        let c = if c.is_nan() { 0.0 } else { c.clamp(0.0, 1.0) };
        (acc << 8) | (c * 255.0).round() as u64
    });
    TAGGED + v as f64
}

/// `hsv(h, s, v)` → RGB. `h` wraps around 1 (0 and 1 are red); `s` and `v`
/// are clamped to `[0, 1]`.
pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> [f64; 3] {
    let h = if h.is_finite() {
        h.rem_euclid(1.0)
    } else {
        0.0
    };
    let (s, v) = (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let sector = h * 6.0;
    let i = sector.floor();
    let f = sector - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as u32 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua_color(v: Value) -> Option<Rgba> {
        from_lua(&v).unwrap()
    }

    #[test]
    fn hex_strings() {
        let lua = mlua::Lua::new();
        let s = |t: &str| Value::String(lua.create_string(t).unwrap());
        assert_eq!(
            lua_color(s("#ff0080")),
            Some([1.0, 0.0, 128.0 / 255.0, 1.0])
        );
        assert_eq!(lua_color(s("#ff008080")).unwrap()[3], 128.0 / 255.0);
        assert!(from_lua(&s("red")).is_err());
        assert!(from_lua(&s("#ff00")).is_err());
    }

    #[test]
    fn numbers() {
        assert_eq!(
            lua_color(Value::Number(0xff0080 as f64)),
            Some([1.0, 0.0, 128.0 / 255.0, 1.0])
        );
        assert_eq!(
            lua_color(Value::Integer(0x0000ff)),
            Some([0.0, 0.0, 1.0, 1.0])
        );
        assert_eq!(lua_color(Value::Nil), None);
        for bad in [
            -1.0,
            0.5,
            16_777_216.0,
            f64::NAN,
            f64::INFINITY,
            2.0 * TAGGED,
        ] {
            assert!(from_lua(&Value::Number(bad)).is_err(), "{bad}");
        }
        assert!(from_lua(&Value::Boolean(true)).is_err());
    }

    #[test]
    fn packed_round_trip() {
        let c = [1.0, 0.5, 0.0, 0.25];
        let back = from_number(pack(c)).unwrap();
        for (a, b) in c.iter().zip(back) {
            assert!((a - b).abs() <= 0.51 / 255.0, "{c:?} {back:?}");
        }
        // Black with alpha 1 isn't confused with a plain number.
        assert_eq!(
            from_number(pack([0.0, 0.0, 0.0, 1.0])),
            Some([0.0, 0.0, 0.0, 1.0])
        );
        assert_eq!(from_number(pack([0.0; 4])), Some([0.0; 4]));
        // Out-of-range components clamp.
        assert_eq!(
            from_number(pack([2.0, -1.0, f32::NAN, 1.0])),
            Some([1.0, 0.0, 0.0, 1.0])
        );
    }

    #[test]
    fn hsv() {
        let close = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9);
        assert!(close(hsv_to_rgb(0.0, 1.0, 1.0), [1.0, 0.0, 0.0]));
        assert!(close(hsv_to_rgb(1.0, 1.0, 1.0), [1.0, 0.0, 0.0]));
        assert!(close(hsv_to_rgb(1.0 / 3.0, 1.0, 1.0), [0.0, 1.0, 0.0]));
        assert!(close(hsv_to_rgb(2.0 / 3.0, 1.0, 0.5), [0.0, 0.0, 0.5]));
        assert!(close(hsv_to_rgb(-0.5, 0.0, 0.7), [0.7, 0.7, 0.7]));
        assert!(close(hsv_to_rgb(f64::NAN, 1.0, 1.0), [1.0, 0.0, 0.0]));
    }
}
