//! Theme fonts from `word/theme/theme1.xml` (ECMA-376 fontScheme). A theme reference on a run font (`w:asciiTheme`,
//! `w:hAnsiTheme`, `w:eastAsiaTheme`, `w:cstheme`) names a major or minor face of this scheme, and Word uses that face
//! before any literal name on the same element.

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

/// Font scheme of a document theme. A missing theme part gives an empty scheme that resolves nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Theme {
    pub major: ThemeFonts,
    pub minor: ThemeFonts,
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
    /// Parses `theme1.xml`. A missing part gives an empty scheme.
    pub fn parse(bytes: Option<&[u8]>) -> DltResult<Self> {
        let Some(bytes) = bytes else { return Ok(Self::default()) };
        let tree = Tree::parse(bytes)?;
        let root = tree.root();
        let scheme = tree::elements(root)
            .into_iter()
            .find(|n| is_ns(*n, NS_A, "themeElements"))
            .and_then(|elements| tree::elements(elements).into_iter().find(|n| is_ns(*n, NS_A, "fontScheme")));
        let Some(scheme) = scheme else { return Ok(Self::default()) };
        let collection = |local: &str| tree::elements(scheme).into_iter().find(|n| is_ns(*n, NS_A, local));
        Ok(Self { major: ThemeFonts::parse(collection("majorFont")), minor: ThemeFonts::parse(collection("minorFont")) })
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
mod tests {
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

    #[test]
    fn a_missing_theme_resolves_nothing() {
        let theme = Theme::parse(None).unwrap();
        assert_eq!(theme.resolve("minorHAnsi"), None);
    }
}
