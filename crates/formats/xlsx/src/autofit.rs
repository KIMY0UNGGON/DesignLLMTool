//! Row height after a font or wrap change, as Excel AutoFit sets it: the tallest cell of the row decides,
//! and the sheet's default row height is the floor. A row with a custom height is left alone.
//! Heights come from `autofit_table::FONTS` (Excel measurements); a font or size that is not measured
//! leaves the row unchanged.
use super::*;
use designllm_package::xml::{self, Splice};
use roxmltree::{Document, Node};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const STYLES: &str = "xl/styles.xml";

/// Excel's name for a font that is also listed under its English name.
fn canonical(name: &str) -> &str {
    match name {
        "Malgun Gothic" => "맑은 고딕",
        "Dotum" => "돋움",
        "Gulim" => "굴림",
        other => other,
    }
}

/// One-line AutoFit height for a font and size. Sizes between two measured points are interpolated.
pub(super) fn line_height(font: &str, size: f64) -> Option<f64> {
    let (_, points) = autofit_table::FONTS.iter().find(|(name, _)| *name == canonical(font))?;
    if let Some((_, height)) = points.iter().find(|(s, _)| (*s - size).abs() < 1e-9) {
        return Some(*height);
    }
    let below = points.iter().filter(|(s, _)| *s < size).next_back()?;
    let above = points.iter().find(|(s, _)| *s > size)?;
    Some(below.1 + (above.1 - below.1) * (size - below.0) / (above.0 - below.0))
}

fn child<'a>(node: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    node.children().find(|n| n.has_tag_name((NS, name)))
}

/// Font name and size for each `cellXfs` record, read from the styles part.
fn xf_fonts(styles: &[u8]) -> DltResult<Vec<Option<(String, f64)>>> {
    let text = std::str::from_utf8(styles).map_err(invalid)?;
    let doc = Document::parse(text).map_err(invalid)?;
    let root = doc.root_element();
    let fonts: Vec<Option<(String, f64)>> = child(root, "fonts").map(|group| {
        group.children().filter(|n| n.has_tag_name((NS, "font"))).map(|font| {
            let name = child(font, "name").and_then(|n| n.attribute("val")).map(str::to_owned);
            let size = child(font, "sz").and_then(|n| n.attribute("val")).and_then(|v| v.parse::<f64>().ok());
            name.zip(size)
        }).collect()
    }).unwrap_or_default();
    let xfs = child(root, "cellXfs").ok_or_else(|| invalid("missing cellXfs"))?;
    xfs.children().filter(|n| n.has_tag_name((NS, "xf"))).map(|xf| {
        let id: usize = xf.attribute("fontId").unwrap_or("0").parse().map_err(invalid)?;
        Ok(fonts.get(id).cloned().flatten())
    }).collect()
}

/// Sets the height of each non-custom row in `rows` (1-based, inclusive) to its AutoFit height.
pub(super) fn fit_rows(pkg: &mut Package, part: &str, rows: (i32, i32)) -> DltResult<()> {
    if !pkg.has_part(STYLES) { return Ok(()); }
    let styles = pkg.part(STYLES)?.to_vec();
    let fonts = xf_fonts(&styles)?;
    let sheet_bytes = pkg.part(part)?.to_vec();
    let doc = sheet::document(&sheet_bytes)?;
    let root = doc.root_element();
    let floor = child(root, "sheetFormatPr").and_then(|n| n.attribute("defaultRowHeight")).and_then(|v| v.parse::<f64>().ok()).unwrap_or(15.0);
    let data = child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let mut edits: Vec<Splice> = Vec::new();
    for row in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let index: i32 = row.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
        if index < rows.0 || index > rows.1 { continue; }
        if matches!(row.attribute("customHeight"), Some("1" | "true")) { continue; }
        let mut height = floor;
        let mut measured = true;
        for cell in row.children().filter(|n| n.has_tag_name((NS, "c"))) {
            let xf: usize = cell.attribute("s").unwrap_or("0").parse().map_err(invalid)?;
            let font = fonts.get(xf).cloned().flatten();
            match font.and_then(|(name, size)| line_height(&name, size)) {
                Some(line) => height = height.max(line),
                None => { measured = false; break; }
            }
        }
        if !measured { continue; }
        if row.attribute("ht").is_none() && (height - floor).abs() < 1e-9 { continue; }
        let text = height.to_string();
        if row.attribute("ht") == Some(text.as_str()) { continue; }
        edits.push(xml::set_attribute(&sheet_bytes, &row.range(), "ht", &text)?);
    }
    if edits.is_empty() { return Ok(()); }
    pkg.set_part(part, xml::apply_checked(&sheet_bytes, edits)?)
}
