//! Cell alignment that the workbook model does not carry (X5-E): the indent level and the text rotation. ironcalc keeps
//! only horizontal, vertical and wrap, so these come from the `cellXfs` records of `xl/styles.xml`. A cell reaches its
//! record through the `s` attribute of its `c` element in the worksheet part.

use designllm_contracts::DltResult;
use crate::invalid;
use designllm_package::Package;
use roxmltree::Document;
use std::collections::HashMap;

/// Indent level, text rotation, number format id and lock state of one `cellXfs` record. `text_rotation` is the file's value: 0
/// to 180 degrees (1 to 90 turns the text up, 91 to 180 turns it down), or 255 for stacked text. `num_fmt_id` below 164 is a
/// built-in format (see `builtin_formats`). `unlocked` is Excel's Locked = False (`protection locked="0"`); a record with no
/// `protection` element is locked, as Excel's default is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Extras {
    pub indent: u32,
    pub text_rotation: u16,
    pub num_fmt_id: u32,
    pub unlocked: bool,
}

/// The alignment extras of every `cellXfs` record, in index order. Empty when the workbook has no styles part.
pub(crate) fn cell_xfs(package: &Package) -> DltResult<Vec<Extras>> {
    let Ok(bytes) = package.part("xl/styles.xml") else { return Ok(Vec::new()) };
    let text = std::str::from_utf8(bytes).map_err(invalid)?;
    let doc = Document::parse(text).map_err(invalid)?;
    Ok(xfs_of(&doc))
}

fn xfs_of(doc: &Document<'_>) -> Vec<Extras> {
    let Some(list) = doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "cellXfs") else { return Vec::new() };
    list.children()
        .filter(|n| n.is_element() && n.tag_name().name() == "xf")
        .map(|xf| {
            let alignment = xf.children().find(|n| n.is_element() && n.tag_name().name() == "alignment");
            Extras {
                indent: alignment.and_then(|a| a.attribute("indent")).and_then(|v| v.parse().ok()).unwrap_or(0),
                text_rotation: alignment.and_then(|a| a.attribute("textRotation")).and_then(|v| v.parse().ok()).unwrap_or(0),
                num_fmt_id: xf.attribute("numFmtId").and_then(|v| v.parse().ok()).unwrap_or(0),
                unlocked: xf
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "protection")
                    .and_then(|p| p.attribute("locked"))
                    .is_some_and(|v| v == "0" || v == "false"),
            }
        })
        .collect()
}

/// The extras of every cell of worksheet `part` that has a non-default record, keyed by one-based (row, column).
pub(crate) fn sheet_extras(package: &Package, part: &str, xfs: &[Extras]) -> DltResult<HashMap<(u32, u32), Extras>> {
    if xfs.iter().all(|x| *x == Extras::default()) {
        return Ok(HashMap::new());
    }
    let text = std::str::from_utf8(package.part(part)?).map_err(invalid)?;
    let doc = Document::parse(text).map_err(invalid)?;
    Ok(extras_by_position(doc.root_element(), xfs))
}

pub(crate) fn extras_by_position(root: roxmltree::Node, xfs: &[Extras]) -> HashMap<(u32, u32), Extras> {
    let mut out = HashMap::new();
    if xfs.iter().all(|x| *x == Extras::default()) { return out; }
    for cell in root.descendants().filter(|n| n.is_element() && n.tag_name().name() == "c") {
        let Some(style) = cell.attribute("s").and_then(|s| s.parse::<usize>().ok()) else { continue };
        let Some(extras) = xfs.get(style).copied().filter(|x| *x != Extras::default()) else { continue };
        if let Some(position) = cell.attribute("r").and_then(position) {
            out.insert(position, extras);
        }
    }
    out
}

/// `B12` to (row 12, column 2). Letters are case-insensitive; `None` for anything that is not an A1 address.
fn position(address: &str) -> Option<(u32, u32)> {
    let letters: String = address.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let digits = &address[letters.len()..];
    if letters.is_empty() || letters.len() > 3 || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let column = letters.to_ascii_uppercase().bytes().fold(0u32, |acc, b| acc * 26 + u32::from(b - b'A' + 1));
    let row: u32 = digits.parse().ok()?;
    (row >= 1).then_some((row, column))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_map_to_one_based_row_and_column() {
        assert_eq!(position("A1"), Some((1, 1)));
        assert_eq!(position("Z10"), Some((10, 26)));
        assert_eq!(position("aa2"), Some((2, 27)));
        assert_eq!(position("1A"), None);
        assert_eq!(position("A0"), None);
    }

    #[test]
    fn alignment_of_each_xf_record_is_read_by_index() {
        let xml = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="3"><xf numFmtId="0"/><xf><alignment indent="2" horizontal="left"/></xf><xf><alignment textRotation="90" wrapText="1"/></xf></cellXfs></styleSheet>"#;
        let doc = Document::parse(xml).unwrap();
        assert_eq!(
            xfs_of(&doc),
            vec![Extras::default(), Extras { indent: 2, ..Extras::default() }, Extras { text_rotation: 90, ..Extras::default() }]
        );
    }
}
