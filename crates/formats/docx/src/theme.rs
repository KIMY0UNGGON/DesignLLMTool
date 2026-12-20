//! Theme fonts from `word/theme/theme1.xml` (ECMA-376 fontScheme). A theme reference on a run font (`w:asciiTheme`,
//! `w:hAnsiTheme`, `w:eastAsiaTheme`, `w:cstheme`) names a major or minor face of this scheme, and Word uses that face
//! before any literal name on the same element. The colour scheme (`a:clrScheme`) gives the colour of a `w:themeColor` or
//! `w:themeFill` ([`Theme::color`]), darkened or lightened by `w:themeShade` / `w:themeTint` ([`Theme::color_with`],
//! [`transform`]).

use std::collections::BTreeMap;

use designllm_contracts::DltResult;
use roxmltree::Node;

use crate::tree::{self, is_ns, Tree, NS_A};

/// Relationship type of the theme part of a document.
pub const REL_THEME: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme";
/// Part name used when the document has no theme relationship.
pub const THEME_PART: &str = "word/theme/theme1.xml";

/// Faces of one font collection (`a:majorFont` or `a:minorFont`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeFonts {
    pub latin: String,
    /// `a:ea`, the East Asian face. Empty in many schemes.
    pub ea: String,
    /// `a:cs`, the complex-script face.
    pub cs: String,
    /// `a:font script="Hang"`, the Korean face.
    pub hang: String,
}

/// Font scheme and colour scheme of a document theme. A missing theme part gives empty schemes ([`Theme::word_default`] is what Word
/// resolves references through then).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Theme {
    pub major: ThemeFonts,
    pub minor: ThemeFonts,
    /// `a:clrScheme`: `RRGGBB` by the local name of its slot (`dk1`, `lt1`, `accent1`, `hlink`, ...). Empty without a scheme.
    pub colors: BTreeMap<String, String>,
    /// `a:fmtScheme/a:lnStyleLst`: the widths (EMU) of the theme's line styles, which a shape's `a:lnRef idx` (1-based) picks.
    /// Empty without them; [`Theme::line_width`] then takes the Office theme's.
    pub line_widths: Vec<i64>,
}

/// The widths of the Office theme's three line styles (`a:lnStyleLst`: 6350, 12700, 19050 EMU), which Word 16 writes in a new
/// document's theme (record 470: a rectangle's `lnRef idx="2"` is the 1 pt line of the object model, a line's `idx="1"` 0.5 pt).
const DEFAULT_LINE_WIDTHS: [i64; 3] = [6_350, 12_700, 19_050];

/// Word's colour scheme when the package has no theme part or its theme has no colour scheme: the Office 2013 and later theme,
/// slot by slot (Word 16, docs/office/word-layout-model.md §4.10, 9th round `thm/shd/office_nopart`: all 12 slots).
const DEFAULT_SCHEME: [(&str, &str); 12] = [
    ("dk1", "000000"),
    ("lt1", "FFFFFF"),
    ("dk2", "44546A"),
    ("lt2", "E7E6E6"),
    ("accent1", "4472C4"),
    ("accent2", "ED7D31"),
    ("accent3", "A5A5A5"),
    ("accent4", "FFC000"),
    ("accent5", "5B9BD5"),
    ("accent6", "70AD47"),
    ("hlink", "0563C1"),
    ("folHlink", "954F72"),
];

/// The Latin and Hangul face of the major and minor fonts of the theme Word 16 (Korean UI) writes into a new document.
const WORD_THEME_FACE: &str = "맑은 고딕";

/// A `w:themeShade` / `w:themeTint` value (ST_UcharHexNumber, two hexadecimal digits).
fn uchar_hex(value: &str) -> Option<u8> {
    (value.len() == 2).then(|| u8::from_str_radix(value, 16).ok())?
}

/// HSL (each 0 to 1) of an RGB colour (each 0 to 1), as Python's `colorsys.rgb_to_hls`, the model the measurement was checked with.
fn rgb_to_hsl([r, g, b]: [f64; 3]) -> (f64, f64, f64) {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (sum, range) = (max + min, max - min);
    let l = sum / 2.0;
    if min == max {
        return (0.0, l, 0.0);
    }
    let s = if l <= 0.5 { range / sum } else { range / (2.0 - max - min) };
    let (rc, gc, bc) = ((max - r) / range, (max - g) / range, (max - b) / range);
    let h = if r == max {
        bc - gc
    } else if g == max {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    ((h / 6.0).rem_euclid(1.0), l, s)
}

/// RGB (each 0 to 1) of an HSL colour, as Python's `colorsys.hls_to_rgb`.
fn hsl_to_rgb(h: f64, l: f64, s: f64) -> [f64; 3] {
    if s == 0.0 {
        return [l; 3];
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let m1 = 2.0 * l - m2;
    let channel = |hue: f64| {
        let hue = hue.rem_euclid(1.0);
        if hue < 1.0 / 6.0 {
            m1 + (m2 - m1) * hue * 6.0
        } else if hue < 0.5 {
            m2
        } else if hue < 2.0 / 3.0 {
            m1 + (m2 - m1) * (2.0 / 3.0 - hue) * 6.0
        } else {
            m1
        }
    };
    [channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0)]
}

/// The colour `rgb` (`RRGGBB`) with a theme shade or tint (`w:themeShade`, `w:themeTint`, `w:themeFillShade`, `w:themeFillTint`),
/// `RRGGBB` upper case. MS-OI29500 2.1.72, checked against Word 16 (docs/office/word-layout-model.md §4.10, 9th round THM): the
/// colour goes to HSL (0 to 1) and only its lightness changes, with v = value / 255: a shade makes it L · v, a tint L · v + 1 − v;
/// back in RGB each channel is ⌊c · 255⌋. A tint wins over a shade; a tint of FF is none, so the shade applies; with neither (or
/// FF) the colour is unchanged. Of Word's 768 measured (colour, shade or tint, value) triples 639 are equal and 129 differ by 1
/// in one or more channels, all of colours whose hue is not a multiple of 60° (U46: Word's own grid is unknown). A value that is
/// not six hexadecimal digits is returned as written.
pub fn transform(rgb: &str, shade: Option<u8>, tint: Option<u8>) -> String {
    let Some(value) = (rgb.len() == 6).then(|| u32::from_str_radix(rgb, 16).ok()).flatten() else { return rgb.to_string() };
    let (value_byte, is_tint) = match (tint.filter(|t| *t != 0xFF), shade.filter(|s| *s != 0xFF)) {
        (Some(tint), _) => (tint, true),
        (None, Some(shade)) => (shade, false),
        (None, None) => return rgb.to_ascii_uppercase(),
    };
    let v = f64::from(value_byte) / 255.0;
    let channels = [16, 8, 0].map(|shift| f64::from((value >> shift) & 0xFF) / 255.0);
    let (h, l, s) = rgb_to_hsl(channels);
    // The order of the operations is the model's (`theme_shade_tint9` of the measurement script): the floor below is sensitive to it.
    let lightness = if is_tint { l * v + 1.0 - v } else { l * v };
    // 1e-9 keeps a channel that is a whole number in exact arithmetic (0.2 · 255 = 51) from falling to the one below.
    let out = hsl_to_rgb(h, lightness.clamp(0.0, 1.0), s).map(|c| (c * 255.0 + 1e-9).floor().clamp(0.0, 255.0) as u32);
    format!("{:02X}{:02X}{:02X}", out[0], out[1], out[2])
}

/// The colour of a scheme slot (`a:srgbClr val`, or `a:sysClr lastClr`), `RRGGBB` upper case.
fn slot_color(slot: Node<'_, '_>) -> Option<String> {
    tree::elements(slot).into_iter().find_map(|c| {
        let value = if is_ns(c, NS_A, "srgbClr") {
            c.attribute("val")
        } else if is_ns(c, NS_A, "sysClr") {
            c.attribute("lastClr")
        } else {
            None
        }?;
        (value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit())).then(|| value.to_ascii_uppercase())
    })
}

impl ThemeFonts {
    fn parse(node: Option<Node<'_, '_>>) -> Self {
        let mut fonts = Self::default();
        let Some(node) = node else { return fonts };
        for child in tree::elements(node) {
            let face = child.attribute("typeface").unwrap_or("").to_string();
            if is_ns(child, NS_A, "latin") {
                fonts.latin = face;
            } else if is_ns(child, NS_A, "ea") {
                fonts.ea = face;
            } else if is_ns(child, NS_A, "cs") {
                fonts.cs = face;
            } else if is_ns(child, NS_A, "font") && child.attribute("script") == Some("Hang") {
                fonts.hang = face;
            }
        }
        fonts
    }

    /// The East Asian face: `a:ea`, or the Hang face when `a:ea` is empty (Word then uses the script face).
    fn east_asia(&self) -> &str {
        if self.ea.is_empty() { &self.hang } else { &self.ea }
    }
}

impl Theme {
    /// The theme Word resolves the theme references of a package without a theme part through: the font scheme Word (Korean UI)
    /// writes into a new document, its major and minor Latin and Hangul faces 맑은 고딕, literal names beside the references
    /// notwithstanding (word-font-model.md §4.5, theme_missing_cases.py, bug record 298). Its colour scheme is empty
    /// ([`Theme::color`] then takes [`DEFAULT_SCHEME`]).
    pub fn word_default() -> Self {
        let faces = ThemeFonts { latin: WORD_THEME_FACE.into(), hang: WORD_THEME_FACE.into(), ..ThemeFonts::default() };
        Self { major: faces.clone(), minor: faces, colors: BTreeMap::new(), line_widths: Vec::new() }
    }

    /// Parses `theme1.xml`. A missing part gives an empty scheme.
    pub fn parse(bytes: Option<&[u8]>) -> DltResult<Self> {
        let Some(bytes) = bytes else { return Ok(Self::default()) };
        let tree = Tree::parse(bytes)?;
        let root = tree.root();
        let elements = tree::elements(root).into_iter().find(|n| is_ns(*n, NS_A, "themeElements"));
        let part = |local: &str| elements.and_then(|elements| tree::elements(elements).into_iter().find(|n| is_ns(*n, NS_A, local)));
        let colors = part("clrScheme")
            .map(|scheme| tree::elements(scheme).into_iter().filter_map(|slot| Some((slot.tag_name().name().to_string(), slot_color(slot)?))).collect())
            .unwrap_or_default();
        let line_widths = part("fmtScheme")
            .and_then(|scheme| tree::elements(scheme).into_iter().find(|n| is_ns(*n, NS_A, "lnStyleLst")))
            .map(|list| tree::elements(list).into_iter().filter(|n| is_ns(*n, NS_A, "ln")).map(|ln| ln.attribute("w").and_then(|w| w.parse::<i64>().ok()).unwrap_or(0)).collect())
            .unwrap_or_default();
        let Some(scheme) = part("fontScheme") else { return Ok(Self { colors, line_widths, ..Self::default() }) };
        let collection = |local: &str| tree::elements(scheme).into_iter().find(|n| is_ns(*n, NS_A, local));
        Ok(Self { major: ThemeFonts::parse(collection("majorFont")), minor: ThemeFonts::parse(collection("minorFont")), colors, line_widths })
    }

    /// The width (EMU) of the theme's line style `idx` (`a:lnRef idx`, 1-based), the Office theme's without a line style list.
    /// `None` for 0 or a style the list does not have.
    pub fn line_width(&self, idx: usize) -> Option<i64> {
        let widths: &[i64] = if self.line_widths.is_empty() { &DEFAULT_LINE_WIDTHS } else { &self.line_widths };
        idx.checked_sub(1).and_then(|i| widths.get(i).copied())
    }

    /// The colour (`RRGGBB`) of a WordprocessingML theme colour name (`w:themeColor`: `accent1`, `background1`, `text2`, ...),
    /// by the theme's colour scheme. `background1`/`text1`/`background2`/`text2` take `lt1`/`dk1`/`lt2`/`dk2` (the default
    /// colour mapping; `w:clrSchemeMapping` is not read). Without a colour scheme every slot takes Word's default Office theme
    /// ([`DEFAULT_SCHEME`]). `None` for an unknown name or a slot the scheme does not give.
    pub fn color(&self, name: &str) -> Option<String> {
        let slot = match name {
            "dark1" | "text1" => "dk1",
            "light1" | "background1" => "lt1",
            "dark2" | "text2" => "dk2",
            "light2" | "background2" => "lt2",
            "accent1" | "accent2" | "accent3" | "accent4" | "accent5" | "accent6" => name,
            "hyperlink" => "hlink",
            "followedHyperlink" => "folHlink",
            _ => return None,
        };
        if self.colors.is_empty() {
            return DEFAULT_SCHEME.iter().find(|(s, _)| *s == slot).map(|(_, c)| (*c).to_string());
        }
        self.colors.get(slot).cloned()
    }

    /// The colour (`RRGGBB`) of a theme colour name with the shade and tint written beside it (`w:themeShade` / `w:themeTint`, or
    /// `w:themeFillShade` / `w:themeFillTint`; two hexadecimal digits, another value is none): [`Theme::color`] through
    /// [`transform`]. `None` when the name does not resolve.
    pub fn color_with(&self, name: &str, shade: Option<&str>, tint: Option<&str>) -> Option<String> {
        let base = self.color(name)?;
        Some(transform(&base, shade.and_then(uchar_hex), tint.and_then(uchar_hex)))
    }

    /// Typeface named by a theme reference (`majorHAnsi`, `minorEastAsia`, ...). `None` for an unknown reference or
    /// when the scheme names no face for it.
    pub fn resolve(&self, reference: &str) -> Option<&str> {
        let face = match reference {
            "majorHAnsi" | "majorAscii" => self.major.latin.as_str(),
            "minorHAnsi" | "minorAscii" => self.minor.latin.as_str(),
            "majorEastAsia" => self.major.east_asia(),
            "minorEastAsia" => self.minor.east_asia(),
            "majorBidi" => self.major.cs.as_str(),
            "minorBidi" => self.minor.cs.as_str(),
            _ => "",
        };
        (!face.is_empty()).then_some(face)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const THEME: &str = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="t"><a:themeElements><a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:cs typeface=""/><a:font script="Hang" typeface="맑은 고딕"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/><a:font script="Hang" typeface="맑은 고딕"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#;

    #[test]
    fn theme_references_resolve_to_the_scheme_faces() {
        let theme = Theme::parse(Some(THEME.as_bytes())).unwrap();
        assert_eq!(theme.resolve("minorHAnsi"), Some("Calibri"));
        assert_eq!(theme.resolve("majorHAnsi"), Some("Calibri Light"));
        // The scheme's a:ea is empty, so the Hang face (Korean) applies to East Asian text.
        assert_eq!(theme.resolve("minorEastAsia"), Some("맑은 고딕"));
        assert_eq!(theme.resolve("majorEastAsia"), Some("맑은 고딕"));
        assert_eq!(theme.resolve("minorBidi"), None);
        assert_eq!(theme.resolve("unknownReference"), None);
    }

    /// Without a theme part Word (Korean UI) draws `minorHAnsi`, `majorHAnsi` and the East Asian references in 맑은 고딕, a literal
    /// name beside them too (theme_missing_cases.py `base`, `lit`, `major`: Latin and Hangul MalgunGothic in Word's PDF).
    #[test]
    fn a_missing_theme_resolves_through_words_own_theme() {
        assert_eq!(Theme::parse(None).unwrap().resolve("minorHAnsi"), None);
        let theme = Theme::word_default();
        for reference in ["minorHAnsi", "majorHAnsi", "minorAscii", "minorEastAsia", "majorEastAsia"] {
            assert_eq!(theme.resolve(reference), Some("맑은 고딕"), "{reference}");
        }
        assert_eq!(theme.resolve("minorBidi"), None);
    }

    /// The colour scheme names each slot's colour (`a:srgbClr`, or `a:sysClr lastClr`). Without a scheme every slot takes Word's
    /// Office theme (`page/theme/on` 4472C4, `page8/notheme/accent2` ED7D31, `thm/shd/office_nopart`; word-layout-model.md §4.10).
    #[test]
    fn theme_colors_resolve_through_the_color_scheme() {
        let scheme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="t"><a:themeElements><a:clrScheme name="c"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="e7e6e6"/></a:lt2><a:accent1><a:srgbClr val="5B9BD5"/></a:accent1><a:hlink><a:srgbClr val="0563C1"/></a:hlink></a:clrScheme></a:themeElements></a:theme>"#;
        let theme = Theme::parse(Some(scheme.as_bytes())).unwrap();
        assert_eq!(theme.color("accent1").as_deref(), Some("5B9BD5"));
        assert_eq!(theme.color("background1").as_deref(), Some("FFFFFF"));
        assert_eq!(theme.color("text1").as_deref(), Some("000000"));
        assert_eq!(theme.color("background2").as_deref(), Some("E7E6E6"));
        assert_eq!(theme.color("text2").as_deref(), Some("44546A"));
        assert_eq!(theme.color("hyperlink").as_deref(), Some("0563C1"));
        assert_eq!(theme.color("accent2"), None, "a slot the scheme does not give");
        assert_eq!(theme.color("none"), None);
        let bare = Theme::parse(None).unwrap();
        let office = [
            ("dark1", "000000"),
            ("light1", "FFFFFF"),
            ("dark2", "44546A"),
            ("light2", "E7E6E6"),
            ("accent1", "4472C4"),
            ("accent2", "ED7D31"),
            ("accent3", "A5A5A5"),
            ("accent4", "FFC000"),
            ("accent5", "5B9BD5"),
            ("accent6", "70AD47"),
            ("hyperlink", "0563C1"),
            ("followedHyperlink", "954F72"),
            ("text1", "000000"),
            ("background1", "FFFFFF"),
            ("text2", "44546A"),
            ("background2", "E7E6E6"),
        ];
        for (name, color) in office {
            assert_eq!(bare.color(name).as_deref(), Some(color), "{name} without a theme part");
        }
        assert_eq!(bare.color("none"), None);
        // A theme with fonts and no colour scheme resolves colours as no theme.
        assert_eq!(Theme::parse(Some(THEME.as_bytes())).unwrap().color("accent2").as_deref(), Some("ED7D31"));
    }

    /// Word's shade and tint of each colour of the 9th round (docs/office/word-layout-model-9.jsonl, family THM): the 12 slots of
    /// the Office theme and of the script's custom theme (`CUSTOM_THEME9`), each line a colour, `S` (shade) or `T` (tint) and the
    /// colour Word paints for the values 00, 0D, 1A, 33, 40, 4D, 66, 80, 99, A6, BF, CC, D9, E6, F2, FF. Cell shading
    /// (`w:themeFillShade` / `Tint`) and text (`w:themeShade` / `Tint`), with and without a theme part, gave the same colour for
    /// every triple. The layout tests check the scene against it too.
    pub(crate) const THM: &str = "\
000000 S 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000 000000
000000 T FFFFFF F2F2F2 E5E5E5 CCCCCC BFBFBF B2B2B2 999999 7F7F7F 666666 595959 404040 333333 262626 191919 0D0D0D 000000
FFFFFF S 000000 0D0D0D 1A1A1A 333333 404040 4D4D4D 666666 808080 999999 A6A6A6 BFBFBF CCCCCC D9D9D9 E6E6E6 F2F2F2 FFFFFF
FFFFFF T FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF FFFFFF
44546A S 000000 030405 07080A 0D1015 11151A 14191F 1B212A 222A35 28323F 2C3644 323E4F 364354 3A475A 3D4B5F 404F64 44546A
44546A T FFFFFF F4F6F8 EAEDF1 D5DCE4 CBD3DE C1CAD7 ACB9CA 98A7BD 8496B0 798DA9 657C9C 5E7492 576C88 50637D 4A5C74 44546A
E7E6E6 S 000000 0B0B0B 171717 2E2D2D 3B3838 464444 5E5A5A 767171 8C8787 989393 AEAAAA B9B6B6 C5C2C2 D0CECE DBD9D9 E7E6E6
E7E6E6 T FFFFFF FDFDFD FCFCFC FAF9F9 F9F8F8 F7F7F7 F5F4F4 F3F2F2 F0EFEF EFEEEE EDECEC EBEAEA EAE9E9 E9E8E8 E8E7E7 E7E6E6
4472C4 S 000000 03050A 060B14 0C1628 0F1C32 13213C 192C50 1F3864 264378 294982 2F5496 3259A0 355FAA 3965B4 3C6ABE 4472C4
4472C4 T FFFFFF F5F7FC EBF0F9 D9E2F3 CFDBF0 C6D4ED B4C6E7 A0B7E1 8EAADB 85A2D8 7295D2 698DCF 5F86CC 567FC9 4D78C7 4472C4
ED7D31 S 000000 0D0601 1A0C02 341704 411E05 4F2407 692F09 833C0B 9D470D AB4E0F C45911 D25F12 DF6613 EA6C16 EB7423 ED7D31
ED7D31 T FFFFFF FEF8F4 FDF1E9 FBE4D5 FADECB F9D7C0 F7CAAC F6BD97 F4B083 F3AA78 F19D64 F0965A EF904F EE8944 EE833B ED7D31
A5A5A5 S 000000 080808 101010 212121 292929 313131 424242 525252 636363 6B6B6B 7B7B7B 848484 8C8C8C 949494 9C9C9C A5A5A5
A5A5A5 T FFFFFF FAFAFA F5F5F5 EDEDED E8E8E8 E3E3E3 DBDBDB D1D1D1 C9C9C9 C4C4C4 BBBBBB B7B7B7 B2B2B2 ADADAD A9A9A9 A5A5A5
FFC000 S 000000 0D0900 1A1300 332600 403000 4D3900 664C00 806000 997300 A67C00 BF8F00 CC9900 D9A300 E6AD00 F2B600 FFC000
FFC000 T FFFFFF FFFBF2 FFF8E5 FFF2CC FFEFBF FFEBB2 FFE599 FFDF7F FFD966 FFD559 FFCF40 FFCC33 FFC926 FFC619 FFC30D FFC000
5B9BD5 S 000000 03070C 060F18 0C1F30 0F263C 122E48 183E60 1F4E79 255D91 28659D 2E74B5 317CC1 3684CB 438CCF 4E92D1 5B9BD5
5B9BD5 T FFFFFF F6F9FC EEF4FA DEEAF6 D5E5F4 CDE0F2 BDD6EE ACCCEA 9CC2E5 94BDE3 84B3DF 7BAEDD 73A9DB 6AA4D9 639FD7 5B9BD5
70AD47 S 000000 050803 0B1107 16220E 1B2B11 213415 2C441C 385623 43672A 48702E 538135 598A38 5F923C 649B40 6AA343 70AD47
70AD47 T FFFFFF F7FBF5 F0F7EB E2EFD9 DAEBCF D3E7C6 C5E0B3 B6D8A0 A8D08D A1CC84 93C571 8BC168 84BD5E 7CB954 76B54B 70AD47
0563C1 S 000000 000409 000913 011326 011830 011D3A 02274C 023160 033B73 03407D 034990 044E9A 0453A4 0458AD 045DB6 0563C1
0563C1 T FFFFFF EFF6FE DFEEFE C1DFFD B2D7FD A3CFFC 85C0FB 66B0FB 48A0FA 3898F9 1A89F9 0B81F8 0679EE 0571DE 056AD0 0563C1
954F72 S 000000 070405 0F080B 1D0F16 25131C 2C1722 3B1F2D 4A2739 592F44 60334A 6F3B55 773F5B 7E4360 864766 8D4B6C 954F72
954F72 T FFFFFF FAF5F7 F5ECF0 EBD9E2 E6D0DB E1C7D4 D7B5C6 CEA2B8 C490AA BF87A3 B57495 B06B8E AB6286 A6587F 9E5479 954F72
FF0000 S 000000 0D0000 1A0000 330000 400000 4D0000 660000 800000 990000 A60000 BF0000 CC0000 D90000 E60000 F20000 FF0000
FF0000 T FFFFFF FFF2F2 FFE5E5 FFCCCC FFBFBF FFB2B2 FF9999 FF7F7F FF6666 FF5959 FF4040 FF3333 FF2626 FF1919 FF0D0D FF0000
00FF00 S 000000 000D00 001A00 003300 004000 004D00 006600 008000 009900 00A600 00BF00 00CC00 00D900 00E600 00F200 00FF00
00FF00 T FFFFFF F2FFF2 E5FFE5 CCFFCC BFFFBF B2FFB2 99FF99 7FFF7F 66FF66 59FF59 40FF40 33FF33 26FF26 19FF19 0DFF0D 00FF00
0000FF S 000000 00000D 00001A 000033 000040 00004D 000066 000080 000099 0000A6 0000BF 0000CC 0000D9 0000E6 0000F2 0000FF
0000FF T FFFFFF F2F2FF E5E5FF CCCCFF BFBFFF B2B2FF 9999FF 7F7FFF 6666FF 5959FF 4040FF 3333FF 2626FF 1919FF 0D0DFF 0000FF
808080 S 000000 060606 0D0D0D 191919 202020 262626 333333 404040 4C4C4C 535353 5F5F5F 666666 6C6C6C 737373 797979 808080
808080 T FFFFFF F8F8F8 F2F2F2 E5E5E5 DFDFDF D8D8D8 CCCCCC BFBFBF B2B2B2 ACACAC 9F9F9F 999999 929292 8C8C8C 868686 808080
7F7F7F S 000000 060606 0C0C0C 191919 1F1F1F 262626 323232 3F3F3F 4C4C4C 525252 5F5F5F 656565 6C6C6C 727272 787878 7F7F7F
7F7F7F T FFFFFF F8F8F8 F1F1F1 E5E5E5 DEDEDE D8D8D8 CBCBCB BEBEBE B2B2B2 ABABAB 9F9F9F 989898 929292 8B8B8B 858585 7F7F7F
123456 S 000000 010204 010508 030A11 040C15 050F19 071422 09192A 0A1F33 0B2137 0D2640 0E2944 0F2C49 102E4D 113151 123456
123456 T FFFFFF EDF4FB DCEAF7 BBD6F1 AACBED 99C1E9 78ADE2 5698DB 3584D4 2A7ACB 2366AA 205C98 1C5187 194776 153E67 123456
C0C0C0 S 000000 090909 131313 262626 303030 393939 4C4C4C 606060 737373 7C7C7C 8F8F8F 999999 A3A3A3 ADADAD B6B6B6 C0C0C0
C0C0C0 T FFFFFF FBFBFB F8F8F8 F2F2F2 EFEFEF EBEBEB E5E5E5 DFDFDF D9D9D9 D5D5D5 CFCFCF CCCCCC C9C9C9 C6C6C6 C3C3C3 C0C0C0
3C8D2F S 000000 020702 060E04 0B1C09 0F230B 122A0E 173812 1E4617 23541C 275B1E 2C6923 2F7025 327728 357F2A 38852C 3C8D2F
3C8D2F T FFFFFF F3FAF2 E8F6E6 D2EECE C7EAC2 BCE6B6 A7DE9E 90D685 7BCE6E 70CA61 5AC24A 50BD3F 4BB03B 45A436 419933 3C8D2F
E6B8B7 S 000000 0F0505 1F0B0A 3D1615 4C1B1A 5C2120 7A2C2A 993735 B74240 C04E4B CB6B6A D07B79 D68A89 DB9998 E0A8A7 E6B8B7
E6B8B7 T FFFFFF FDFBFB FCF7F7 FAF0F0 F8ECEC F7E9E9 F5E2E2 F2DADA F0D4D3 EED0CF ECC9C9 EBC6C5 E9C2C1 E8BEBD E7BBBA E6B8B7
010203 S 000000 000000 000000 000000 000000 000000 000001 000001 000101 000101 000102 000102 000102 000102 010102 010203
010203 T FFFFFF EBF1F8 D8E5F2 B3CCE5 9FBFDF 8CB2D8 6799CC 407FBF 33669A 2D5987 204162 1A344E 13273B 0D1A28 070E16 010203
FEFDFC S 000000 130C06 26190C 4B3219 5F3F1F 724C26 976432 BE7E3F CB9764 D1A477 DEBD9C E4CAB0 EBD7C3 F1E4D6 F7EFE8 FEFDFC
FEFDFC T FFFFFF FFFEFE FEFEFE FEFEFE FEFEFE FEFEFE FEFEFD FEFDFD FEFDFD FEFDFD FEFDFC FEFDFC FEFDFC FEFDFC FEFCFC FEFDFC
FFFF00 S 000000 0D0D00 1A1A00 333300 404000 4D4D00 666600 808000 999900 A6A600 BFBF00 CCCC00 D9D900 E6E600 F2F200 FFFF00
FFFF00 T FFFFFF FFFFF2 FFFFE5 FFFFCC FFFFBF FFFFB2 FFFF99 FFFF7F FFFF66 FFFF59 FFFF40 FFFF33 FFFF26 FFFF19 FFFF0D FFFF00
";
    pub(crate) const THM_VALUES: [u8; 16] = [0x00, 0x0D, 0x1A, 0x33, 0x40, 0x4D, 0x66, 0x80, 0x99, 0xA6, 0xBF, 0xCC, 0xD9, 0xE6, 0xF2, 0xFF];

    /// Word's colour (`RRGGBB`) of `base` with the shade (`shade` true) or tint `value` (one of [`THM_VALUES`]) in [`THM`].
    pub(crate) fn thm_word(base: &str, shade: bool, value: u8) -> &'static str {
        let kind = if shade { "S" } else { "T" };
        let line = THM.lines().find(|l| l.starts_with(&format!("{} {kind} ", base.to_ascii_uppercase()))).unwrap_or_else(|| panic!("THM has no {base} {kind}"));
        let column = THM_VALUES.iter().position(|v| *v == value).unwrap_or_else(|| panic!("THM has no value {value:02X}"));
        line.split_whitespace().nth(2 + column).unwrap()
    }

    /// The channels of an `RRGGBB` colour.
    pub(crate) fn channels(rgb: &str) -> [i32; 3] {
        [0, 2, 4].map(|i| i32::from_str_radix(&rgb[i..i + 2], 16).unwrap())
    }

    /// Every THM triple within 1 per channel: 639 of the 768 equal and 129 one off, as the model document counts them (U46).
    #[test]
    fn word_16_theme_shades_and_tints_are_the_hsl_lightness_within_one() {
        let (mut total, mut equal, mut channels_off) = (0, 0, 0);
        let mut far = Vec::new();
        for line in THM.lines() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            assert_eq!(fields.len(), 18, "{line}");
            let (base, kind) = (fields[0], fields[1]);
            for (value, word) in THM_VALUES.iter().zip(&fields[2..]) {
                let got = match kind {
                    "S" => transform(base, Some(*value), None),
                    _ => transform(base, None, Some(*value)),
                };
                total += 1;
                let off: Vec<i32> = channels(&got).iter().zip(channels(word)).map(|(g, w)| (g - w).abs()).collect();
                channels_off += off.iter().filter(|d| **d != 0).count();
                if got == *word {
                    equal += 1;
                } else if off.iter().any(|d| *d > 1) {
                    far.push(format!("{base} {kind} {value:02X}: product {got}, Word {word}"));
                }
            }
        }
        assert!(far.is_empty(), "more than 1 off:\n{}", far.join("\n"));
        assert_eq!((total, equal, channels_off), (768, 639, 143), "triples, equal triples, channels 1 off");
    }

    /// The examples of word-layout-model.md §4.10 that the formula gives exactly, and the two it gives 1 off (ED7D31 shade BF: Word
    /// C45911, the formula C55911; ED7D31 tint 33: Word FBE4D5, the formula FBE5D5). 00 is black for a shade and white for a tint;
    /// FF, a missing value and a tint of FF beside no shade leave the colour; a tint wins over a shade, and a tint of FF lets the
    /// shade apply.
    #[test]
    fn word_16_theme_shade_and_tint_examples() {
        for (base, shade, tint, word) in [
            ("4472C4", Some(0x80), None, "1F3864"),
            ("4472C4", None, Some(0x66), "B4C6E7"),
            ("44546A", Some(0x80), None, "222A35"),
            ("44546A", None, Some(0x99), "8496B0"),
            ("FFC000", None, Some(0xCC), "FFCC33"),
            ("4472C4", Some(0x00), None, "000000"),
            ("4472C4", None, Some(0x00), "FFFFFF"),
            ("4472C4", Some(0xFF), None, "4472C4"),
            ("4472C4", None, Some(0xFF), "4472C4"),
            ("4472c4", None, None, "4472C4"),
            ("4472C4", Some(0x80), Some(0x66), "B4C6E7"),
            ("4472C4", Some(0x80), Some(0xFF), "1F3864"),
        ] {
            assert_eq!(transform(base, shade, tint), word, "{base} shade {shade:?} tint {tint:?}");
        }
        for (base, shade, tint, word) in [("ED7D31", Some(0xBF), None, "C45911"), ("ED7D31", None, Some(0x33), "FBE4D5")] {
            let got = transform(base, shade, tint);
            assert_ne!(got, word, "{base}: the formula is 1 off here (U46)");
            assert!(channels(&got).iter().zip(channels(word)).all(|(g, w)| (g - w).abs() <= 1), "{base}: product {got}, Word {word}");
        }
        assert_eq!(transform("auto", Some(0x80), None), "auto", "not a colour");
    }

    /// `color_with` resolves the name first: the shade and tint apply to a theme colour only, a value that is not two hexadecimal
    /// digits is none, and an unknown name gives nothing.
    #[test]
    fn theme_colors_take_their_shade_and_tint() {
        let bare = Theme::default();
        assert_eq!(bare.color_with("accent1", Some("80"), None).as_deref(), Some("1F3864"));
        assert_eq!(bare.color_with("text2", Some("80"), None).as_deref(), Some("222A35"));
        assert_eq!(bare.color_with("accent1", Some("80"), Some("66")).as_deref(), Some("B4C6E7"));
        assert_eq!(bare.color_with("accent1", Some("8"), Some("x6")).as_deref(), Some("4472C4"));
        assert_eq!(bare.color_with("accent1", None, None).as_deref(), Some("4472C4"));
        assert_eq!(bare.color_with("none", Some("80"), None), None);
    }
}
