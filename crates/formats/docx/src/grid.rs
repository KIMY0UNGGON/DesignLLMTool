//! Word's document grid (`w:docGrid`, docs/office/word-docgrid-model.md).
//!
//! A section's line grid (`w:type` `lines`, `linesAndChars` or `snapToChars`) makes every line of its body and footnote paragraphs a
//! whole number of grid pitches (`w:linePitch`), the text centred in them (`flow::LayoutOptions::line_grid`). A table cell takes it
//! only when the settings turn on `w:adjustLineHeightInTable`; headers and footers never do; a paragraph whose `w:snapToGrid` is off
//! does not.
use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{Artifact, DltResult, EngineContext, FlowBlock, FlowDocument, Id};
use roxmltree::Node;

use crate::engine;
use crate::guard;
use crate::model::{self, Rec};
use crate::tree::{self, is_w, w_attr, Tree};
use crate::units;
use crate::write;

/// The grid of one section.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SectionGrid {
    /// The line pitch in EMU when the section has a line grid.
    pub(crate) line_pitch: Option<i64>,
    /// The space added after every character in EMU (`w:charSpace` / 4096 pt) when the section's grid is `linesAndChars` and it is
    /// not 0 (docs/office/word-docgrid-model.md §3.6).
    pub(crate) char_space: Option<i64>,
    /// `w:charSpace` / 4096 pt in EMU (0 when absent) when the section's grid is `snapToChars`, whose cells place the characters
    /// (docs/office/word-snapchars-model.md, `flow::CharCells`).
    pub(crate) snap_chars: Option<i64>,
}

/// The grid of a `w:sectPr` (`None`: no grid). `w:type` `default` or absent is no grid, whatever `w:linePitch` says (Word 16,
/// `type/none_*`, `type/default_*`).
pub(crate) fn grid_of(sect: Option<Node<'_, '_>>) -> SectionGrid {
    let Some(grid) = sect.and_then(|sect| tree::elements(sect).into_iter().find(|n| is_w(*n, "docGrid"))) else { return SectionGrid::default() };
    let line_grid = matches!(w_attr(grid, "type"), Some("lines" | "linesAndChars" | "snapToChars"));
    let pitch = w_attr(grid, "linePitch").and_then(units::parse_int).filter(|&twips| twips > 0).and_then(|twips| units::twips_to_emu(twips).ok());
    let space = w_attr(grid, "charSpace").and_then(units::parse_int).map(|space| (2 * space * designllm_contracts::EMU_PER_PT + 4096).div_euclid(8192));
    let char_space = (w_attr(grid, "type") == Some("linesAndChars")).then_some(space).flatten().filter(|&space| space != 0);
    let snap_chars = (w_attr(grid, "type") == Some("snapToChars")).then(|| space.unwrap_or(0));
    SectionGrid { line_pitch: if line_grid { pitch } else { None }, char_space, snap_chars }
}

/// The grid of each section of the artifact's document, from the original `w:sectPr` of each (a section without one has none).
pub(crate) fn section_grids(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<SectionGrid>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(Vec::new()) };
    let document = engine::document_of(artifact)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let tree = Tree::parse(package.part(&original.doc_part)?)?;
    Ok(document
        .sections
        .iter()
        .map(|section| match records.get(&section.id) {
            Some(Rec::Section { sect: Some(path), .. } | Rec::Section { sect: None, like: Some(path) }) => grid_of(tree::node_at(tree.root(), path)),
            _ => SectionGrid::default(),
        })
        .collect())
}

/// Whether the settings turn on `w:adjustLineHeightInTable` (the line grid in table cells).
pub(crate) fn grid_in_tables(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<bool> {
    let Some(native) = artifact.native.as_ref() else { return Ok(false) };
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let rels = write::read_rels(&package, &original.doc_part)?;
    let settings_part = write::related_part(&rels, &original.doc_part, engine::REL_SETTINGS).unwrap_or_else(|| engine::SETTINGS_PART.to_string());
    let Ok(bytes) = package.part(&settings_part) else { return Ok(false) };
    let tree = Tree::parse(bytes)?;
    Ok(tree.root().descendants().find(|n| is_w(*n, "adjustLineHeightInTable")).is_some_and(|n| crate::props::on_off(w_attr(n, "val"))))
}

/// The line pitch of each paragraph that snaps to its section's line grid: the paragraphs of the sections with one, those in table
/// cells when `in_tables`, that are in `snapping` (`w:snapToGrid` on).
pub(crate) fn line_grid_paragraphs(document: &FlowDocument, grids: &[SectionGrid], in_tables: bool, snapping: &BTreeSet<Id>) -> BTreeMap<Id, i64> {
    fn walk(blocks: &[FlowBlock], pitch: i64, in_tables: bool, snapping: &BTreeSet<Id>, out: &mut BTreeMap<Id, i64>) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) if snapping.contains(&p.id) => {
                    out.insert(p.id.clone(), pitch);
                }
                FlowBlock::Table(t) if in_tables => {
                    for row in &t.rows {
                        for cell in row {
                            walk(&cell.blocks, pitch, in_tables, snapping, out);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = BTreeMap::new();
    for (section, grid) in document.sections.iter().zip(grids) {
        if let Some(pitch) = grid.line_pitch {
            walk(&section.blocks, pitch, in_tables, snapping, &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(xml: &str) -> SectionGrid {
        let doc = format!(r#"<w:sectPr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{xml}</w:sectPr>"#);
        let parsed = roxmltree::Document::parse(&doc).unwrap();
        grid_of(Some(parsed.root_element()))
    }

    #[test]
    fn only_a_line_grid_type_gives_a_pitch() {
        let pitch = Some(units::twips_to_emu(360).unwrap());
        assert_eq!(grid(r#"<w:docGrid w:linePitch="360"/>"#).line_pitch, None, "Word's Korean template: no type, no grid");
        assert_eq!(grid(r#"<w:docGrid w:type="default" w:linePitch="360"/>"#).line_pitch, None);
        for kind in ["lines", "linesAndChars", "snapToChars"] {
            assert_eq!(grid(&format!(r#"<w:docGrid w:type="{kind}" w:linePitch="360"/>"#)).line_pitch, pitch, "{kind}");
        }
        assert_eq!(grid(r#"<w:docGrid w:type="lines"/>"#).line_pitch, None, "no pitch");
        assert_eq!(grid("").line_pitch, None);
    }

    #[test]
    fn only_lines_and_chars_spaces_the_characters() {
        let half_pt = designllm_contracts::EMU_PER_PT / 2;
        assert_eq!(grid(r#"<w:docGrid w:type="linesAndChars" w:linePitch="360" w:charSpace="2048"/>"#).char_space, Some(half_pt));
        assert_eq!(grid(r#"<w:docGrid w:type="linesAndChars" w:linePitch="360" w:charSpace="-2048"/>"#).char_space, Some(-half_pt));
        assert_eq!(grid(r#"<w:docGrid w:type="linesAndChars" w:linePitch="360" w:charSpace="0"/>"#).char_space, None);
        assert_eq!(grid(r#"<w:docGrid w:type="snapToChars" w:linePitch="360" w:charSpace="2048"/>"#).char_space, None);
        assert_eq!(grid(r#"<w:docGrid w:type="snapToChars" w:linePitch="360" w:charSpace="2048"/>"#).snap_chars, Some(half_pt));
        assert_eq!(grid(r#"<w:docGrid w:type="snapToChars" w:linePitch="360"/>"#).snap_chars, Some(0));
        assert_eq!(grid(r#"<w:docGrid w:type="linesAndChars" w:linePitch="360" w:charSpace="2048"/>"#).snap_chars, None);
        assert_eq!(grid(r#"<w:docGrid w:type="lines" w:linePitch="360" w:charSpace="2048"/>"#).char_space, None);
    }
}
