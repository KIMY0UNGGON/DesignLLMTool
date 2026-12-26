//! Reads the text columns of a section for the layout (docs/office/hangul-columns-margin-model.md): the column definitions
//! (`hp:colPr`), the space between two of them (`hp:secPr spaceColumns`) and the column breaks (`hp:p columnBreak`). The document model
//! holds none of them, and the save leaves them as they are in the file.
use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{Id, Section, EMU_PER_HWPUNIT};
use designllm_flow::{ColumnZone, NotePlace, SectionColumns, ZoneDirection, ZoneKind, ZoneLine};
use roxmltree::Node as XNode;

use crate::header::{child_el, child_els, is_el};
use crate::section::PSection;
use crate::stories::{line_width, paragraph_controls};
use crate::xmlx::{Xml, NS_HP};

/// The columns of each section and the blocks with a column break before them.
#[derive(Default)]
pub struct Columns {
    pub sections: BTreeMap<Id, SectionColumns>,
    pub breaks: BTreeSet<Id>,
}

impl Columns {
    /// Reads the section `parsed`, which is `current` in the document. `places` gives each hidden item of a paragraph the paragraph it
    /// stands in now.
    pub(crate) fn read(&mut self, xml: &Xml<'_>, parsed: &PSection, current: &Section, places: &BTreeMap<&str, (Id, u32)>) {
        let root = xml.doc.root_element();
        let setup = &current.setup;
        let width = setup.size.width - setup.margin_left - setup.margin_right;
        let gap = root.descendants().find(|n| is_el(*n, NS_HP, "secPr")).and_then(|props| xml.attr_i64(props, "spaceColumns")).unwrap_or(0).max(0);
        let mut columns = SectionColumns { gap: gap * EMU_PER_HWPUNIT, ..SectionColumns::default() };
        // The first block of the document that each `hp:p` became, and the blocks that belong together.
        let here: BTreeSet<&str> = current.blocks.iter().map(designllm_flow::tree::block_id).collect();
        let mut hosts: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for block in parsed.blocks.iter().filter(|block| here.contains(block.id())) {
            hosts.entry(block.host_key()).or_default().push(block.id());
        }
        for (index, paragraph) in child_els(root, NS_HP, "p").into_iter().enumerate() {
            let blocks = xml.key(paragraph).and_then(|key| hosts.get(key));
            if paragraph.attribute("columnBreak") == Some("1") && paragraph.attribute("pageBreak") != Some("1") {
                self.breaks.extend(blocks.map(|blocks| blocks[0].to_string()));
            }
            for (node, ctrl) in paragraph_controls(paragraph) {
                if !is_el(node, NS_HP, "colPr") {
                    continue;
                }
                let zone = zone(xml, node, width);
                if index == 0 {
                    columns.first = zone;
                    continue;
                }
                // A definition in the middle of a paragraph is in force for all of it, also for the objects before it.
                let place = xml.key(ctrl).and_then(|key| places.get(key)).map(|(id, _)| id.as_str());
                let holder = match (blocks, place) {
                    (Some(blocks), Some(place)) if !blocks.contains(&place) => Some(place),
                    (Some(blocks), _) => Some(blocks[0]),
                    (None, place) => place,
                };
                if let Some(holder) = holder {
                    columns.rest.insert(holder.to_string(), zone);
                }
            }
        }
        self.sections.insert(parsed.id.clone(), columns);
    }
}

/// `hp:colPr` in a text area `width` wide.
fn zone(xml: &Xml<'_>, node: XNode<'_, '_>, width: i64) -> ColumnZone {
    let count = xml.attr_u32(node, "colCount").unwrap_or(1).clamp(1, 255) as usize;
    let number = |node, name: &str| xml.attr_i64(node, name).unwrap_or(0);
    let shares: Vec<(i64, i64)> = child_els(node, NS_HP, "colSz").into_iter().map(|size| (number(size, "width"), number(size, "gap"))).collect();
    ColumnZone {
        kind: match node.attribute("type") {
            Some("BALANCED_NEWSPAPER") => ZoneKind::Balanced,
            Some("PARALLEL") => ZoneKind::Parallel,
            _ => ZoneKind::Newspaper,
        },
        grid: if node.attribute("sameSz") == Some("0") && shares.len() >= count {
            ColumnZone::shares(width, &shares[..count])
        } else {
            ColumnZone::equal(width, count, number(node, "sameGap") * EMU_PER_HWPUNIT)
        },
        direction: match node.attribute("layout") {
            Some("RIGHT") => ZoneDirection::Right,
            Some("MIRROR") => ZoneDirection::Mirror,
            _ => ZoneDirection::Left,
        },
        line: child_el(node, NS_HP, "colLine").filter(|line| line.attribute("type") != Some("NONE")).map(|line| ZoneLine {
            width: line_width(line),
            color: line.attribute("color").filter(|c| c.starts_with('#')).unwrap_or("#000000").to_string(),
        }),
    }
}

/// `hp:placement place` of the footnotes.
pub(crate) fn note_place(place: Option<&str>) -> NotePlace {
    match place {
        Some("MERGED_COLUMN") => NotePlace::Merged,
        Some("RIGHT_MOST_COLUMN") => NotePlace::RightMost,
        _ => NotePlace::EachColumn,
    }
}
