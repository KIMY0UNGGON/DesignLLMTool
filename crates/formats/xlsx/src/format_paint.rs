//! 서식 복사 (X5-G 홈 > 클립보드 > 서식 복사). Cell formats are cellXfs indexes shared by the whole workbook, so a destination
//! cell takes the index of its source cell; a source larger than one cell repeats over the destination. Conditional formats
//! that cover the source's first cell are copied to the destination range (on any sheet), with new priorities.
use crate::{invalid, sheet, style};
use designllm_contracts::DltResult;
use designllm_package::{xml, Package};
use roxmltree::Node;
use std::collections::BTreeMap;

type Bounds = ((i32, i32), (i32, i32));

/// Elements that follow the conditional formats in CT_Worksheet order.
const AFTER_CONDITIONAL: [&str; 12] = [
    "dataValidations",
    "hyperlinks",
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "drawing",
    "legacyDrawing",
    "tableParts",
    "extLst",
];

fn range_text(b: Bounds) -> String {
    let a = format!("{}{}", crate::sqref::column_letters(b.0 .1), b.0 .0);
    if b.0 == b.1 {
        return a;
    }
    format!("{a}:{}{}", crate::sqref::column_letters(b.1 .1), b.1 .0)
}

fn inside(b: Bounds, (r, c): (i32, i32)) -> bool {
    r >= b.0 .0 && r <= b.1 .0 && c >= b.0 .1 && c <= b.1 .1
}

/// The cellXfs index of every cell of `bounds` on the sheet part `part` (0 for a cell with no record).
fn indexes(pkg: &Package, part: &str, bounds: Bounds) -> DltResult<BTreeMap<(i32, i32), usize>> {
    let bytes = pkg.part(part)?;
    let d = sheet::document(bytes)?;
    let mut out = BTreeMap::new();
    let Some(data) = sheet::child(d.root_element(), "sheetData") else { return Ok(out) };
    for row in data.children().filter(Node::is_element) {
        for cell in row.children().filter(Node::is_element) {
            if cell.tag_name().name() != "c" {
                continue;
            }
            let (r, c) = sheet::coordinate(cell.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?)?;
            if inside(bounds, (r, c)) {
                out.insert((r, c), cell.attribute("s").and_then(|v| v.parse().ok()).unwrap_or(0));
            }
        }
    }
    Ok(out)
}

/// Copies the format of `source` (on `source_part`) to `dest` (on `part`). A multi-cell source repeats over the destination.
pub(crate) fn paint(pkg: &mut Package, source_part: &str, source: Bounds, part: &str, dest: Bounds) -> DltResult<()> {
    let grid = indexes(pkg, source_part, source)?;
    let height = source.1 .0 - source.0 .0 + 1;
    let width = source.1 .1 - source.0 .1 + 1;
    for r in dest.0 .0..=dest.1 .0 {
        for c in dest.0 .1..=dest.1 .1 {
            let sr = source.0 .0 + (r - dest.0 .0).rem_euclid(height);
            let sc = source.0 .1 + (c - dest.0 .1).rem_euclid(width);
            let index = grid.get(&(sr, sc)).copied().unwrap_or(0);
            style::set_index(pkg, part, ((r, c), (r, c)), index)?;
        }
    }
    copy_conditional(pkg, source_part, source, part, dest)
}

/// The conditional-format blocks of `source_part` that cover the source's first cell, moved to `dest`.
fn copy_conditional(pkg: &mut Package, source_part: &str, source: Bounds, part: &str, dest: Bounds) -> DltResult<()> {
    let first = source.0;
    let blocks: Vec<String> = {
        let bytes = pkg.part(source_part)?;
        let d = sheet::document(bytes)?;
        let mut out = Vec::new();
        for block in d.root_element().children().filter(|n| n.is_element() && n.tag_name().name() == "conditionalFormatting") {
            let covers = block.attribute("sqref").unwrap_or("").split_whitespace().any(|item| {
                sheet::bounds(item).map(|b| inside(b, first)).unwrap_or(false)
            });
            if covers {
                out.push(std::str::from_utf8(&bytes[block.range()]).map_err(invalid)?.to_string());
            }
        }
        out
    };
    if blocks.is_empty() {
        return Ok(());
    }
    let target = pkg.part(part)?.to_vec();
    let (mut priority, before) = {
        let d = sheet::document(&target)?;
        let root = d.root_element();
        let max = root
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "cfRule")
            .filter_map(|n| n.attribute("priority").and_then(|v| v.parse::<u32>().ok()))
            .max()
            .unwrap_or(0);
        let before = root.children().filter(Node::is_element).find(|n| AFTER_CONDITIONAL.contains(&n.tag_name().name())).map(|n| n.range().start);
        (max, before)
    };
    let mut fragments = String::new();
    for block in &blocks {
        let rebuilt = retarget(block, dest, &mut priority)?;
        fragments.push_str(&rebuilt);
    }
    let parent = {
        let d = sheet::document(&target)?;
        d.root_element().range()
    };
    let insert = xml::insert_child(&target, &parent, before, &fragments)?;
    pkg.set_part(part, xml::apply_checked(&target, vec![insert])?)
}

/// The block with its `sqref` set to `dest` and every rule's `priority` renumbered after `priority`.
fn retarget(block: &str, dest: Bounds, priority: &mut u32) -> DltResult<String> {
    let mut text = block.to_string();
    let start = text.find("sqref=\"").ok_or_else(|| invalid("conditional format has no sqref"))?;
    let value_start = start + "sqref=\"".len();
    let value_end = text[value_start..].find('"').ok_or_else(|| invalid("malformed sqref"))? + value_start;
    text.replace_range(value_start..value_end, &range_text(dest));
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(pos) = rest.find(" priority=\"") {
        let value_start = pos + " priority=\"".len();
        let value_end = rest[value_start..].find('"').ok_or_else(|| invalid("malformed priority"))? + value_start;
        *priority += 1;
        out.push_str(&rest[..value_start]);
        out.push_str(&priority.to_string());
        rest = &rest[value_end..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::StylePatch;

    fn fixture() -> (Package, String) {
        let blank = crate::blank().expect("blank");
        let pkg = Package::open(&blank).expect("open");
        let part = sheet::parts(&pkg).expect("parts")[0].clone();
        (pkg, part)
    }

    fn formats(pkg: &Package, part: &str, bounds: Bounds) -> Vec<usize> {
        indexes(pkg, part, bounds).expect("indexes").into_values().collect()
    }

    #[test]
    fn painting_one_cell_gives_every_destination_cell_its_format() {
        let (mut pkg, part) = fixture();
        style::apply(&mut pkg, &part, ((1, 1), (1, 1)), &StylePatch { bold: Some(true), ..Default::default() }).expect("format A1");
        let source = indexes(&pkg, &part, ((1, 1), (1, 1))).expect("source").remove(&(1, 1)).expect("A1 format");
        assert_ne!(source, 0);
        paint(&mut pkg, &part, ((1, 1), (1, 1)), &part, ((2, 2), (3, 3))).expect("paint");
        assert_eq!(formats(&pkg, &part, ((2, 2), (3, 3))), vec![source; 4]);
        assert_eq!(formats(&pkg, &part, ((1, 1), (1, 1))), vec![source]);
    }

    #[test]
    fn a_multi_cell_source_repeats_over_the_destination() {
        let (mut pkg, part) = fixture();
        style::apply(&mut pkg, &part, ((1, 1), (1, 1)), &StylePatch { bold: Some(true), ..Default::default() }).expect("format A1");
        style::apply(&mut pkg, &part, ((1, 2), (1, 2)), &StylePatch { italic: Some(true), ..Default::default() }).expect("format B1");
        let source = indexes(&pkg, &part, ((1, 1), (1, 2))).expect("source");
        let (first, second) = (source[&(1, 1)], source[&(1, 2)]);
        assert_ne!(first, second);
        paint(&mut pkg, &part, ((1, 1), (1, 2)), &part, ((3, 1), (3, 4))).expect("paint");
        assert_eq!(formats(&pkg, &part, ((3, 1), (3, 4))), vec![first, second, first, second]);
    }

    #[test]
    fn conditional_formats_on_the_source_cell_move_to_the_destination() {
        let (mut pkg, part) = fixture();
        let sheet_xml = String::from_utf8(pkg.part(&part).expect("sheet").to_vec()).expect("utf8");
        let block = "<conditionalFormatting sqref=\"A1:A3\"><cfRule type=\"cellIs\" dxfId=\"0\" priority=\"1\" operator=\"greaterThan\"><formula>5</formula></cfRule></conditionalFormatting>";
        pkg.set_part(&part, sheet_xml.replacen("</worksheet>", &format!("{block}</worksheet>"), 1).into_bytes()).expect("add rule");
        paint(&mut pkg, &part, ((1, 1), (1, 1)), &part, ((1, 3), (1, 3))).expect("paint");
        let text = String::from_utf8(pkg.part(&part).expect("sheet").to_vec()).expect("utf8");
        assert!(text.contains("<conditionalFormatting sqref=\"C1\">"), "{text}");
        assert!(text.contains("priority=\"2\""), "{text}");
    }
}
