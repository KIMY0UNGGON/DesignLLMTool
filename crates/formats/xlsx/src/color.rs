use designllm_contracts::WorkbookCell;
use designllm_package::{opc, Package};
use roxmltree::{Document, Node};

use crate::sheet;

pub(super) struct Colors {
    theme: Vec<Option<String>>,
    indexed: Vec<String>,
}

fn rgb(s: &str) -> Option<String> {
    let s = s.strip_prefix('#').unwrap_or(s);
    let s = if s.len() == 8 { &s[2..] } else { s };
    (s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", s.to_ascii_uppercase()))
}

fn tint(hex: &str, tint: f64) -> String {
    if tint == 0.0 { return hex.to_owned(); }
    let value = u32::from_str_radix(&hex[1..], 16).unwrap_or(0);
    let (r, g, b) = (((value >> 16) & 255) as f64 / 255.0, ((value >> 8) & 255) as f64 / 255.0, (value & 255) as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let l = (max + min) / 2.0;
    let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    let h = if d == 0.0 { 0.0 } else if max == r { ((g - b) / d).rem_euclid(6.0) } else if max == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    let l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint }.clamp(0.0, 1.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match h as u32 { 0 => (c, x, 0.0), 1 => (x, c, 0.0), 2 => (0.0, c, x), 3 => (0.0, x, c), 4 => (x, 0.0, c), _ => (c, 0.0, x) };
    let m = l - c / 2.0;
    format!("#{:02X}{:02X}{:02X}", ((r + m) * 255.0).round() as u8, ((g + m) * 255.0).round() as u8, ((b + m) * 255.0).round() as u8)
}

impl Colors {
    pub(super) fn new(package: &Package, styles: Option<&Document<'_>>) -> Self {
        let part = package.part("xl/_rels/workbook.xml.rels").ok().and_then(|b| opc::parse_rels(b).ok()).and_then(|rels| rels.into_iter().find(|r| !r.external && r.rel_type.ends_with("/theme"))).and_then(|r| opc::resolve_target("xl/workbook.xml", &r.target).ok()).unwrap_or_else(|| "xl/theme/theme1.xml".into());
        let doc = package.part(&part).ok().and_then(|b| sheet::document(b).ok());
        let scheme = doc.as_ref().and_then(|d| d.descendants().find(|n| n.is_element() && n.tag_name().name() == "clrScheme"));
        let theme = ["lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"].iter().map(|name| {
            scheme.and_then(|n| n.children().find(|c| c.is_element() && c.tag_name().name() == *name)).and_then(|n| n.children().find(Node::is_element)).and_then(|n| n.attribute("lastClr").or_else(|| n.attribute("val"))).and_then(rgb)
        }).collect();
        let indexed = styles.and_then(|d| d.descendants().find(|n| n.is_element() && n.tag_name().name() == "indexedColors")).map(|n| n.children().filter(Node::is_element).map(|n| n.attribute("rgb").and_then(rgb).unwrap_or_else(|| "#000000".into())).collect()).unwrap_or_default();
        Self { theme, indexed }
    }

    fn resolve(&self, n: Node<'_, '_>) -> Option<String> {
        let base = if let Some(value) = n.attribute("rgb") { rgb(value) } else if let Some(index) = n.attribute("theme").and_then(|v| v.parse::<usize>().ok()) { self.theme.get(index).cloned().flatten() } else if let Some(index) = n.attribute("indexed").and_then(|v| v.parse::<usize>().ok()) { self.indexed.get(index).cloned().or_else(|| (index < 64).then(|| ironcalc::base::colors::get_indexed_color(index as i32))) } else { None }?;
        Some(tint(&base, n.attribute("tint").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-1.0, 1.0)))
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
        assert_eq!(rgb("FF112233").as_deref(), Some("#112233"));
        assert_eq!(tint("#000000", 0.5), "#808080");
        assert_eq!(tint("#FF0000", -0.5), "#800000");
        assert_eq!(tint("#FF0000", 0.5), "#FF8080");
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
