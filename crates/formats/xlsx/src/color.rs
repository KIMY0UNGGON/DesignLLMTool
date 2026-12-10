use designllm_contracts::{DltResult, WorkbookCell};
use designllm_package::{opc, Package};
use roxmltree::{Document, Node};

use crate::{invalid, sheet};

pub(super) struct Colors {
    theme: Vec<Option<String>>,
    indexed: Vec<String>,
}

use designllm_contracts::color::{parse_argb, parse_hex, parse_rgb6, rgb_to_hex};

/// `#RRGGBB` (upper case) of a colour attribute written `AARRGGBB` or `RRGGBB`, with or without `#`. Any other text,
/// non-ASCII text included, gives None.
pub(super) fn hex_of_argb(value: &str) -> Option<String> {
    parse_argb(value.strip_prefix('#').unwrap_or(value)).map(rgb_to_hex)
}

/// `RRGGBB` (upper case) of a colour given as `#RRGGBB` or `RRGGBB`.
pub(super) fn rgb_of_hex(colour: &str) -> DltResult<String> {
    let hex = colour.strip_prefix('#').unwrap_or(colour);
    parse_rgb6(hex).map(|_| hex.to_ascii_uppercase()).ok_or_else(|| invalid("colours are #RRGGBB"))
}

/// Excel's tint of a colour (ECMA-376 §18.3.1.15): the HLS luminance moves toward black for a negative tint and toward
/// white for a positive one; hue and saturation stay. The one tint of the crate: cell colours here and the cell style
/// gallery (cell_styles.rs) both use it. The tint is clamped to -1..=1, and a non-finite tint is none.
pub(super) fn excel_tint(rgb: [u8; 3], tint: f64) -> [u8; 3] {
    use designllm_contracts::color::{hsl_to_rgb, rgb_of_unit, rgb_to_hsl, unit_rgb};
    let tint = if tint.is_finite() { tint.clamp(-1.0, 1.0) } else { 0.0 };
    if tint == 0.0 {
        return rgb;
    }
    let [h, s, l] = rgb_to_hsl(unit_rgb(rgb));
    let l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint }.clamp(0.0, 1.0);
    rgb_of_unit(hsl_to_rgb([h, s, l]))
}

/// `#RRGGBB` text tinted (`excel_tint`); text that is not a colour is kept as it is.
fn tint(hex: &str, tint: f64) -> String {
    match parse_hex(hex) {
        Some(colour) if tint != 0.0 => rgb_to_hex(excel_tint(colour.rgb(), tint)),
        _ => hex.to_owned(),
    }
}

impl Colors {
    pub(super) fn new(package: &Package, styles: Option<&Document<'_>>) -> Self {
        let part = package.part("xl/_rels/workbook.xml.rels").ok().and_then(|b| opc::parse_rels(b).ok()).and_then(|rels| rels.into_iter().find(|r| !r.external && r.rel_type.ends_with("/theme"))).and_then(|r| opc::resolve_target("xl/workbook.xml", &r.target).ok()).unwrap_or_else(|| "xl/theme/theme1.xml".into());
        let doc = package.part(&part).ok().and_then(|b| sheet::document(b).ok());
        let scheme = doc.as_ref().and_then(|d| d.descendants().find(|n| n.is_element() && n.tag_name().name() == "clrScheme"));
        let theme = ["lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"].iter().map(|name| {
            scheme.and_then(|n| n.children().find(|c| c.is_element() && c.tag_name().name() == *name)).and_then(|n| n.children().find(Node::is_element)).and_then(|n| n.attribute("lastClr").or_else(|| n.attribute("val"))).and_then(hex_of_argb)
        }).collect();
        let indexed = styles.and_then(|d| d.descendants().find(|n| n.is_element() && n.tag_name().name() == "indexedColors")).map(|n| n.children().filter(Node::is_element).map(|n| n.attribute("rgb").and_then(hex_of_argb).unwrap_or_else(|| "#000000".into())).collect()).unwrap_or_default();
        Self { theme, indexed }
    }

    fn resolve(&self, n: Node<'_, '_>) -> Option<String> {
        let base = if let Some(value) = n.attribute("rgb") { hex_of_argb(value) } else if let Some(index) = n.attribute("theme").and_then(|v| v.parse::<usize>().ok()) { self.theme.get(index).cloned().flatten() } else if let Some(index) = n.attribute("indexed").and_then(|v| v.parse::<usize>().ok()) { self.indexed.get(index).cloned().or_else(|| (index < 64).then(|| ironcalc::base::colors::get_indexed_color(index as i32))) } else { None }?;
        Some(tint(&base, n.attribute("tint").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0)))
    }

    pub(super) fn apply(&self, root: Node<'_, '_>, xf: Option<Node<'_, '_>>, cell: &mut WorkbookCell) {
        let item = |collection, attr| {
            let index = xf.and_then(|n| n.attribute(attr)).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            sheet::child(root, collection).and_then(|n| n.children().filter(Node::is_element).nth(index))
        };
        if let Some(color) = item("fonts", "fontId").and_then(|n| sheet::child(n, "color")).and_then(|n| self.resolve(n)) { cell.color = Some(color); }
        if let Some(color) = item("fills", "fillId").and_then(|n| sheet::child(n, "patternFill")).and_then(|n| sheet::child(n, "fgColor")).and_then(|n| self.resolve(n)) { cell.fill = Some(color); }
        if let Some(border) = item("borders", "borderId") {
            for side in ["left", "right", "top", "bottom", "diagonal"] {
                if let Some(color) = sheet::child(border, side).and_then(|n| sheet::child(n, "color")).and_then(|n| self.resolve(n)) {
                    if let Some(value) = cell.border.get_mut(side).and_then(|v| v.as_object_mut()) { value.insert("color".into(), color.into()); }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hsl_tints_and_rgb_alpha() {
        assert_eq!(hex_of_argb("FF112233").as_deref(), Some("#112233"));
        assert_eq!(tint("#000000", 0.5), "#808080");
        assert_eq!(tint("#FF0000", -0.5), "#800000");
        assert_eq!(tint("#FF0000", 0.5), "#FF8080");
    }

    /// Colour text from a file is checked as bytes before it is sliced: an 8-byte value that is not ASCII is no colour
    /// (it used to panic on a char boundary).
    #[test]
    fn colour_text_that_is_not_hex_is_no_colour() {
        assert_eq!(hex_of_argb("aBcDeF").as_deref(), Some("#ABCDEF"));
        assert_eq!(hex_of_argb("#ff00ff").as_deref(), Some("#FF00FF"));
        // "A\u{e9}23456" is eight bytes with a character across byte 2.
        for value in ["A\u{e9}23456", "\u{e9}112233", "FF11223", "GG112233", ""] {
            assert_eq!(hex_of_argb(value), None, "{value}");
        }
        assert_eq!(rgb_of_hex("#a1b2c3").unwrap(), "A1B2C3");
        assert!(rgb_of_hex("\u{e9}1b2c").is_err() && rgb_of_hex("FFA1B2C3").is_err());
    }

    #[test]
    fn resolves_theme_and_indexed_colors_on_all_cell_parts() {
        let colors = Colors { theme: vec![Some("#FF0000".into())], indexed: vec!["#112233".into()] };
        let doc = Document::parse(r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts><font><color theme="0" tint="0.5"/></font></fonts><fills><fill><patternFill><fgColor indexed="0"/></patternFill></fill></fills><borders><border><left style="thin"><color rgb="FFABCDEF"/></left></border></borders><cellXfs><xf fontId="0" fillId="0" borderId="0"/></cellXfs></styleSheet>"#).unwrap();
        let root = doc.root_element();
        let xf = sheet::child(root, "cellXfs").unwrap().first_element_child();
        let mut cell: WorkbookCell = serde_json::from_value(serde_json::json!({"input":"", "display":"", "bold":false, "italic":false, "color":null, "fill":null, "border":{"left":{"style":"thin"}}})).unwrap();
        colors.apply(root, xf, &mut cell);
        assert_eq!(cell.color.as_deref(), Some("#FF8080"));
        assert_eq!(cell.fill.as_deref(), Some("#112233"));
        assert_eq!(cell.border["left"]["color"], "#ABCDEF");
    }

    #[test]
    fn reads_drawingml_theme_scheme_from_workbook() {
        let pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let styles = sheet::document(pkg.part("xl/styles.xml").unwrap()).unwrap();
        let colors = Colors::new(&pkg, Some(&styles));
        assert!(colors.theme.iter().all(Option::is_some));
    }
}
