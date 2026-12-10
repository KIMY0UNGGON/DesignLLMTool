//! Colour values shared by every format and view: hex notations, a few CSS names, formatting, and the WCAG 2.1
//! luminance and contrast that the quality rules and the colour pickers use.
//!
//! Every parser here takes ASCII hex digits only. Text with other characters (non-ASCII included) is refused, never a
//! panic, and a sign (`+`, which `u8::from_str_radix` would accept) is not a digit.

/// An sRGB colour with straight (non-premultiplied) alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const WHITE: Rgba = Rgba::opaque(255, 255, 255);
    pub const BLACK: Rgba = Rgba::opaque(0, 0, 0);
    pub const TRANSPARENT: Rgba = Rgba { r: 0, g: 0, b: 0, a: 0 };

    /// The colour with full alpha.
    pub const fn opaque(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r, g, b, a: 255 }
    }

    /// The colour of `[r, g, b]` with full alpha.
    pub const fn from_rgb(rgb: [u8; 3]) -> Rgba {
        Rgba::opaque(rgb[0], rgb[1], rgb[2])
    }

    /// The red, green and blue channels.
    pub const fn rgb(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }

    /// `#RRGGBB` in capitals (alpha left out).
    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// `#RRGGBB` when opaque, else `#RRGGBBAA`, in capitals.
    pub fn to_hex_alpha(self) -> String {
        if self.a == 255 {
            self.to_hex()
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    /// WCAG 2.1 relative luminance (`0.0..=1.0`); alpha is ignored.
    pub fn relative_luminance(self) -> f64 {
        relative_luminance_rgb((f64::from(self.r), f64::from(self.g), f64::from(self.b)))
    }

    /// WCAG 2.1 contrast ratio with `other` (`1.0..=21.0`); alpha is ignored.
    pub fn contrast_ratio(self, other: Rgba) -> f64 {
        contrast_of_luminances(self.relative_luminance(), other.relative_luminance())
    }
}

/// `RRGGBB` as `#RRGGBB` text in capitals.
pub fn rgb_to_hex(rgb: [u8; 3]) -> String {
    Rgba::from_rgb(rgb).to_hex()
}

/// The value of one ASCII hex digit.
const fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Two hex digits at `at` as one channel.
fn pair(digits: &[u8], at: usize) -> Option<u8> {
    Some(nibble(*digits.get(at)?)? << 4 | nibble(*digits.get(at + 1)?)?)
}

/// One hex digit at `at` as one channel (`F` is `FF`).
fn single(digits: &[u8], at: usize) -> Option<u8> {
    nibble(*digits.get(at)?).map(|value| value * 17)
}

/// Hex digits without `#`: `RGB`, `RGBA`, `RRGGBB` or `RRGGBBAA`. Alpha is 255 when absent.
pub fn parse_hex_digits(digits: &str) -> Option<Rgba> {
    let d = digits.as_bytes();
    match d.len() {
        3 | 4 => Some(Rgba {
            r: single(d, 0)?,
            g: single(d, 1)?,
            b: single(d, 2)?,
            a: if d.len() == 4 { single(d, 3)? } else { 255 },
        }),
        6 | 8 => Some(Rgba {
            r: pair(d, 0)?,
            g: pair(d, 2)?,
            b: pair(d, 4)?,
            a: if d.len() == 8 { pair(d, 6)? } else { 255 },
        }),
        _ => None,
    }
}

/// Exactly six hex digits without `#` (`4472C4`), the form workbooks and DrawingML `srgbClr` store.
pub fn parse_rgb6(digits: &str) -> Option<[u8; 3]> {
    let d = digits.as_bytes();
    if d.len() != 6 {
        return None;
    }
    Some([pair(d, 0)?, pair(d, 2)?, pair(d, 4)?])
}

/// A spreadsheet `rgb` attribute: `AARRGGBB` (the alpha byte is ignored, as Excel does) or `RRGGBB`.
pub fn parse_argb(digits: &str) -> Option<[u8; 3]> {
    match digits.len() {
        8 => {
            let d = digits.as_bytes();
            pair(d, 0)?;
            Some([pair(d, 2)?, pair(d, 4)?, pair(d, 6)?])
        }
        _ => parse_rgb6(digits),
    }
}

/// `#RRGGBB`, `#RRGGBBAA`, `#RGB` or `#RGBA` (surrounding white space ignored, the `#` required).
pub fn parse_hex(text: &str) -> Option<Rgba> {
    parse_hex_digits(text.trim().strip_prefix('#')?)
}

/// `#RRGGBB` with the `#` optional (surrounding white space ignored): what a colour text field accepts.
pub fn parse_rgb6_lenient(text: &str) -> Option<[u8; 3]> {
    let text = text.trim();
    parse_rgb6(text.strip_prefix('#').unwrap_or(text))
}

/// The CSS colour names the formats write: `white`, `black`, `transparent`, `red`, `green`, `blue`, `gray`/`grey`,
/// `yellow` (ASCII case ignored).
pub fn named(name: &str) -> Option<Rgba> {
    let name = name.trim();
    const NAMES: [(&str, Rgba); 9] = [
        ("white", Rgba::WHITE),
        ("black", Rgba::BLACK),
        ("transparent", Rgba::TRANSPARENT),
        ("red", Rgba::opaque(255, 0, 0)),
        ("green", Rgba::opaque(0, 128, 0)),
        ("blue", Rgba::opaque(0, 0, 255)),
        ("gray", Rgba::opaque(128, 128, 128)),
        ("grey", Rgba::opaque(128, 128, 128)),
        ("yellow", Rgba::opaque(255, 255, 0)),
    ];
    NAMES.iter().find(|(known, _)| name.eq_ignore_ascii_case(known)).map(|(_, colour)| *colour)
}

/// A style colour: any [`parse_hex`] form or one of the [`named`] colours.
pub fn parse_css(text: &str) -> Option<Rgba> {
    parse_hex(text).or_else(|| named(text))
}

/// A style paint as the renderer reads it: `Some(None)` for no paint (empty text, `none`, `transparent`), `Some(Some(_))`
/// for a [`parse_css`] colour, and `None` for text that is neither.
pub fn parse_paint(text: &str) -> Option<Option<Rgba>> {
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("none") || text.eq_ignore_ascii_case("transparent") {
        return Some(None);
    }
    parse_css(text).map(Some)
}

/// Linear value (`0.0..=1.0`) of one 8-bit sRGB channel (WCAG 2.1 uses the 0.04045 threshold of the sRGB standard;
/// 0.03928 of older texts gives the same result for every 8-bit value).
pub fn srgb_to_linear(channel: f64) -> f64 {
    let s = (channel / 255.0).clamp(0.0, 1.0);
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Hue (a fraction of a turn, `0.0..1.0`), saturation and lightness (`0.0..=1.0`) of RGB channels in `0.0..=1.0`: the
/// HSL that DrawingML's `lumMod`/`lumOff` and Excel's tint change. A grey has hue and saturation 0.
pub fn rgb_to_hsl([r, g, b]: [f64; 3]) -> [f64; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lightness = (max + min) / 2.0;
    let delta = max - min;
    if delta == 0.0 {
        return [0.0, 0.0, lightness];
    }
    let saturation = if lightness > 0.5 { delta / (2.0 - max - min) } else { delta / (max + min) };
    let hue = if max == r {
        (g - b) / delta + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    [hue / 6.0, saturation, lightness]
}

/// RGB channels (`0.0..=1.0`) of hue, saturation and lightness as [`rgb_to_hsl`] gives them.
pub fn hsl_to_rgb([hue, saturation, lightness]: [f64; 3]) -> [f64; 3] {
    if saturation == 0.0 {
        return [lightness; 3];
    }
    let q = if lightness < 0.5 { lightness * (1.0 + saturation) } else { lightness + saturation - lightness * saturation };
    let p = 2.0 * lightness - q;
    let channel = |t: f64| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [channel(hue + 1.0 / 3.0), channel(hue), channel(hue - 1.0 / 3.0)]
}

/// The DrawingML colour transforms [`apply_drawingml_transforms`] applies. Any other child of a colour element (`alpha`,
/// `satMod`, …) is left to the caller.
pub const DRAWINGML_TRANSFORMS: [&str; 4] = ["lumMod", "lumOff", "tint", "shade"];

/// A colour with DrawingML colour transforms applied, in document order, the one rule for shapes, charts and the slide
/// previews. Values are in 1/1000 % (`100000` is 100 %):
/// - `lumMod` scales and `lumOff` adds to the HSL lightness (clamped to `0..=1`);
/// - `tint` mixes with white and `shade` with black in linear light (a tint of t keeps t of the light and adds 1 - t; a
///   shade of s keeps s of it), as Office and LibreOffice do; a plain sRGB mix is visibly darker.
///
/// The work is in floating point and rounds to 8 bits once, at the end. Transforms outside [`DRAWINGML_TRANSFORMS`] and
/// non-finite values are skipped.
pub fn apply_drawingml_transforms<'a>(rgb: [u8; 3], transforms: impl IntoIterator<Item = (&'a str, f64)>) -> [u8; 3] {
    let to_linear = |unit: f64| srgb_to_linear(unit * 255.0);
    let from_linear = |light: f64| {
        let light = light.clamp(0.0, 1.0);
        if light <= 0.003_130_8 { 12.92 * light } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 }
    };
    let mut colour = unit_rgb(rgb);
    for (name, value) in transforms {
        if !value.is_finite() {
            continue;
        }
        let amount = value / 100_000.0;
        match name {
            "lumMod" | "lumOff" => {
                let [h, s, l] = rgb_to_hsl(colour);
                let l = if name == "lumMod" { l * amount } else { l + amount };
                colour = hsl_to_rgb([h, s, l.clamp(0.0, 1.0)]);
            }
            "tint" => {
                let t = amount.clamp(0.0, 1.0);
                colour = colour.map(|c| from_linear(to_linear(c) * t + (1.0 - t)));
            }
            "shade" => {
                let s = amount.clamp(0.0, 1.0);
                colour = colour.map(|c| from_linear(to_linear(c) * s));
            }
            _ => {}
        }
    }
    rgb_of_unit(colour)
}

/// 8-bit channels as `0.0..=1.0`.
pub fn unit_rgb(rgb: [u8; 3]) -> [f64; 3] {
    rgb.map(|v| f64::from(v) / 255.0)
}

/// `0.0..=1.0` channels rounded to 8 bits (out-of-range values clamped).
pub fn rgb_of_unit(rgb: [f64; 3]) -> [u8; 3] {
    rgb.map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// WCAG 2.1 relative luminance of an RGB triple (`0.0..=255.0` per channel).
pub fn relative_luminance_rgb(rgb: (f64, f64, f64)) -> f64 {
    0.2126 * srgb_to_linear(rgb.0) + 0.7152 * srgb_to_linear(rgb.1) + 0.0722 * srgb_to_linear(rgb.2)
}

/// WCAG 2.1 contrast ratio of two relative luminances (`1.0..=21.0`).
pub fn contrast_of_luminances(a: f64, b: f64) -> f64 {
    let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
    (hi + 0.05) / (lo + 0.05)
}

/// WCAG 2.1 contrast ratio of two style colours ([`parse_css`]; alpha ignored), or None when one is not a colour. The
/// quality rules (`designllm-quality`) and the window's contrast fixes read colours through it, so a fix meets the rule.
pub fn css_contrast_ratio(a: &str, b: &str) -> Option<f64> {
    Some(parse_css(a)?.contrast_ratio(parse_css(b)?))
}

/// WCAG 2.1 contrast ratio of two RGB triples (`0.0..=255.0` per channel).
pub fn contrast_ratio_rgb(a: (f64, f64, f64), b: (f64, f64, f64)) -> f64 {
    contrast_of_luminances(relative_luminance_rgb(a), relative_luminance_rgb(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_hex_form_parses() {
        assert_eq!(parse_hex("#1F6FEB"), Some(Rgba::opaque(0x1F, 0x6F, 0xEB)));
        assert_eq!(parse_hex(" #1f6feb80 "), Some(Rgba { r: 0x1F, g: 0x6F, b: 0xEB, a: 0x80 }));
        assert_eq!(parse_hex("#FFF"), Some(Rgba::WHITE));
        assert_eq!(parse_hex("#0008"), Some(Rgba { r: 0, g: 0, b: 0, a: 0x88 }));
        assert_eq!(parse_rgb6("4472c4"), Some([0x44, 0x72, 0xC4]));
        assert_eq!(parse_argb("FF4472C4"), Some([0x44, 0x72, 0xC4]));
        assert_eq!(parse_argb("4472C4"), Some([0x44, 0x72, 0xC4]));
        assert_eq!(parse_rgb6_lenient(" 4472C4"), Some([0x44, 0x72, 0xC4]));
        assert_eq!(parse_rgb6_lenient("#4472C4"), Some([0x44, 0x72, 0xC4]));
    }

    #[test]
    fn malformed_text_is_refused_without_a_panic() {
        for bad in ["", "#", "1F6FEB", "#12", "#12345", "#1234567", "#GGGGGG", "#+1+2+3", "#abc€", "#€€", "#ab€c", "#1F6FEB0€"] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
        for bad in ["", "#4472C4", "4472C", "+472C4", "abc€", "ab€c", "€€"] {
            assert_eq!(parse_rgb6(bad), None, "{bad}");
        }
        for bad in ["FF4472C€", "€€€€", "+F4472C4", "GG4472C4"] {
            assert_eq!(parse_argb(bad), None, "{bad}");
        }
    }

    #[test]
    fn names_and_formatting_round_trip() {
        assert_eq!(parse_css("White"), Some(Rgba::WHITE));
        assert_eq!(parse_css("transparent"), Some(Rgba::TRANSPARENT));
        assert_eq!(parse_css("grey"), Some(Rgba::opaque(128, 128, 128)));
        assert_eq!(parse_css("teal"), None);
        assert_eq!(Rgba::opaque(0x1F, 0x6F, 0xEB).to_hex(), "#1F6FEB");
        assert_eq!(Rgba { r: 1, g: 2, b: 3, a: 4 }.to_hex_alpha(), "#01020304");
        assert_eq!(rgb_to_hex([0x44, 0x72, 0xC4]), "#4472C4");
    }

    #[test]
    fn hsl_round_trips_every_primary_and_grey() {
        for rgb in [[255, 0, 0], [0, 255, 0], [0, 0, 255], [68, 114, 196], [128, 128, 128], [0, 0, 0], [255, 255, 255], [237, 125, 49]] {
            assert_eq!(rgb_of_unit(hsl_to_rgb(rgb_to_hsl(unit_rgb(rgb)))), rgb, "{rgb:?}");
        }
        assert_eq!(rgb_to_hsl(unit_rgb([255, 0, 0])), [0.0, 1.0, 0.5]);
        let [_, s, l] = rgb_to_hsl(unit_rgb([128, 128, 128]));
        assert_eq!(s, 0.0);
        assert!((l - 128.0 / 255.0).abs() < 1e-12);
    }

    #[test]
    fn drawingml_transforms_follow_office() {
        let apply = |rgb: [u8; 3], transforms: &[(&str, f64)]| apply_drawingml_transforms(rgb, transforms.iter().copied());
        // The Office text grey and gridline grey: tx1 (black) at 65 % plus 35 %, and at 15 % plus 85 %.
        assert_eq!(apply([0, 0, 0], &[("lumMod", 65_000.0), ("lumOff", 35_000.0)]), [0x59; 3]);
        assert_eq!(apply([0, 0, 0], &[("lumMod", 15_000.0), ("lumOff", 85_000.0)]), [0xD9; 3]);
        // accent3 A5A5A5 "Darker 25 %" is 7C7C7C; white at half lightness is 808080; red at half lightness is 800000.
        assert_eq!(apply([0xA5; 3], &[("lumMod", 75_000.0)]), [0x7C; 3]);
        assert_eq!(apply([0xFF; 3], &[("lumMod", 50_000.0)]), [0x80; 3]);
        assert_eq!(apply([0xFF, 0, 0], &[("lumMod", 50_000.0)]), [0x80, 0, 0]);
        // accent1 4472C4 at a 50 % shade: PowerPoint shows 2F528F (a plain sRGB halving gives 223962).
        let shaded = apply([0x44, 0x72, 0xC4], &[("shade", 50_000.0)]);
        for (got, want) in shaded.into_iter().zip([0x2F_u8, 0x52, 0x8F]) {
            assert!(got.abs_diff(want) <= 2, "{shaded:02X?}");
        }
        // A tint lightens toward white; a full tint keeps the colour; other transforms and bad values change nothing.
        let tinted = apply([0x44, 0x72, 0xC4], &[("tint", 50_000.0)]);
        assert!(tinted.iter().zip([0x44_u8, 0x72, 0xC4]).all(|(t, c)| *t > c), "{tinted:02X?}");
        assert_eq!(apply([0x44, 0x72, 0xC4], &[("tint", 100_000.0)]), [0x44, 0x72, 0xC4]);
        assert_eq!(apply([0x44, 0x72, 0xC4], &[("alpha", 50_000.0), ("lumMod", f64::NAN)]), [0x44, 0x72, 0xC4]);
        // Order matters: the transforms apply as written.
        assert_ne!(
            apply([0x44, 0x72, 0xC4], &[("tint", 50_000.0), ("lumMod", 50_000.0)]),
            apply([0x44, 0x72, 0xC4], &[("lumMod", 50_000.0), ("tint", 50_000.0)])
        );
    }

    #[test]
    fn contrast_matches_wcag() {
        assert!((Rgba::BLACK.contrast_ratio(Rgba::WHITE) - 21.0).abs() < 1e-9);
        assert!((Rgba::WHITE.contrast_ratio(Rgba::WHITE) - 1.0).abs() < 1e-9);
        // #767676 on white is the classic 4.54:1 boundary colour.
        let grey = Rgba::opaque(0x76, 0x76, 0x76);
        assert!((grey.contrast_ratio(Rgba::WHITE) - 4.54).abs() < 0.01);
    }
}
