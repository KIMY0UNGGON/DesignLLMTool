//! The split of an unmerged cell, the height of a row and the alignment of cells: applied, saved, verified and opened again.
use designllm_contracts::*;

use crate::hangul_axes::Product;
use crate::table_structure::tests::fixture;

struct Doc {
    product: Product,
    artifact: Artifact,
}

impl Doc {
    /// The table of `fixture`, with the text "r{row}c{column}" in each cell.
    fn new(rows: u16, columns: u16, merge: Option<(u16, u16, u16, u16)>) -> Self {
        let product = Product::new();
        let artifact = product.open(&fixture(rows, columns, merge).0).unwrap();
        Doc { product, artifact }
    }

    fn table(&self) -> Table {
        table_of(&self.artifact)
    }

    /// Applies `op`, saves and opens the file again: the table reads back the same.
    fn apply(&mut self, op: Operation) -> Vec<u8> {
        let (artifact, bytes) = self.product.save(&self.artifact, &[op]).unwrap();
        self.artifact = artifact;
        let reopened = table_of(&self.product.open(&bytes).unwrap());
        assert_eq!(shape(&reopened), shape(&self.table()));
        bytes
    }

    fn edit(&mut self, edit: OfficeEdit) -> Vec<u8> {
        let object_id = self.table().id;
        self.apply(Operation::EditOfficeObject { object_id, edit })
    }

    fn refused(&self, op: Operation) -> String {
        self.product.save(&self.artifact, &[op]).unwrap_err()
    }
}

fn table_of(artifact: &Artifact) -> Table {
    let ArtifactBody::Flow(flow) = &artifact.body else { panic!("no document") };
    flow.sections[0].blocks.iter().find_map(|b| if let FlowBlock::Table(t) = b { Some(t.clone()) } else { None }).unwrap()
}

/// Row, rows, columns, alignment and text of each cell.
fn shape(table: &Table) -> Vec<(usize, u32, u32, Option<String>, String)> {
    let text = |cell: &TableCell| cell.blocks.iter().map(|b| if let FlowBlock::Paragraph(p) = b { p.runs.iter().map(|r| r.text.as_str()).collect() } else { String::new() }).collect::<Vec<_>>().join("\n");
    table.rows.iter().enumerate().flat_map(|(r, row)| row.iter().map(move |cell| (r, cell.row_span, cell.column_span, cell.vertical_align.clone(), text(cell)))).collect()
}

/// The heights of the cells in the file, by row and column, and that of the table.
fn heights(bytes: &[u8]) -> (std::collections::BTreeMap<(u16, u16), u32>, u32) {
    let core = crate::edit::open_core(bytes).unwrap();
    let table = core.document().sections[0].paragraphs.iter().flat_map(|p| &p.controls).find_map(|c| if let rhwp::model::control::Control::Table(t) = c { Some(t) } else { None }).unwrap();
    (table.cells.iter().map(|cell| ((cell.row, cell.col), cell.height)).collect(), table.common.height)
}

#[test]
fn an_unmerged_cell_splits() {
    for (rows, columns) in [(1, 3), (3, 1), (2, 2)] {
        let mut doc = Doc::new(3, 3, None);
        let before = doc.table();
        let bytes = doc.edit(OfficeEdit::Split { row: 1, column: 1, into: Some(SplitInto { rows, columns }) });
        let after = doc.table();
        assert_eq!((after.rows.len() as u32, after.column_widths.len() as u32), (2 + rows, 2 + columns));
        assert_eq!(after.column_widths.iter().sum::<i64>(), before.column_widths.iter().sum::<i64>());
        assert_eq!(after.rows.iter().flatten().map(|cell| cell.row_span * cell.column_span).sum::<u32>(), (2 + rows) * (2 + columns));
        for cell in before.rows.iter().flatten() {
            assert!(after.rows.iter().flatten().any(|now| now.id == cell.id), "the cells that were there keep their ids");
        }
        assert!(shape(&after).iter().any(|cell| cell.4 == "r1c1" && (cell.1, cell.2) == (1, 1)));
        let (cells, _) = heights(&bytes);
        assert_eq!((1..1 + rows as u16).map(|r| cells[&(r, 1)]).sum::<u32>(), cells[&(1, 0)]);
        // The new cells take text and merge again.
        doc.edit(OfficeEdit::TableText { row: rows, column: columns, text: "새 칸".into() });
        doc.edit(OfficeEdit::Merge { row: 1, column: 1, row_span: rows, column_span: columns });
        assert!(shape(&doc.table()).iter().any(|cell| cell.4.contains("새 칸")));
    }
}

#[test]
fn a_merged_cell_is_not_cut() {
    let mut doc = Doc::new(3, 3, Some((0, 0, 0, 1)));
    let id = doc.table().id;
    let into = Some(SplitInto { rows: 1, columns: 2 });
    let split = |row, column| Operation::EditOfficeObject { object_id: id.clone(), edit: OfficeEdit::Split { row, column, into } };
    assert!(doc.refused(split(0, 0)).contains("merged cell"));
    doc.apply(split(1, 1));
    assert_eq!(doc.table().rows[0][0].column_span, 3);
}

#[test]
fn a_row_takes_a_height() {
    let mut doc = Doc::new(3, 2, Some((0, 0, 1, 0)));
    let (before, whole) = heights(&fixture(3, 2, Some((0, 0, 1, 0))).0);
    let bytes = doc.edit(OfficeEdit::RowHeight { row: 1, height: 60.0 });
    let (after, now) = heights(&bytes);
    let more = 6000 - before[&(1, 1)];
    assert_eq!((after[&(1, 1)], after[&(0, 1)], after[&(0, 0)]), (6000, before[&(0, 1)], before[&(0, 0)] + more));
    assert_eq!(now, whole + more);
    let id = doc.table().id;
    assert!(doc.refused(Operation::EditOfficeObject { object_id: id, edit: OfficeEdit::RowHeight { row: 3, height: 10.0 } }).contains("outside the table"));
}

#[test]
fn cells_align_their_text() {
    let mut doc = Doc::new(2, 2, None);
    let table = doc.table();
    let align = |id: &str, to| Operation::SetStyle { node_ids: vec![id.into()], patch: StylePatch { vertical_align: Some(to), ..StylePatch::default() } };
    let cell = table.rows[1][0].id.clone();
    for (to, read) in [(VerticalAlign::Bottom, Some("bottom")), (VerticalAlign::Top, None), (VerticalAlign::Middle, Some("center"))] {
        doc.apply(align(&cell, to));
        assert_eq!(doc.table().rows[1][0].vertical_align.as_deref(), read);
        assert_eq!(doc.table().rows[0][1].vertical_align, table.rows[0][1].vertical_align, "the other cells stay");
    }
    doc.apply(align(&table.id, VerticalAlign::Bottom));
    assert!(doc.table().rows.iter().flatten().all(|cell| cell.vertical_align.as_deref() == Some("bottom")));
    assert_eq!(doc.table().rows[1][0].id, cell);
    let FlowBlock::Paragraph(inside) = &table.rows[0][0].blocks[0] else { panic!("no paragraph") };
    assert!(doc.refused(align(&inside.id, VerticalAlign::Top)).contains("cells of a top-level table"));
}

/// Writes a sample of the edits to `DLT_NATIVE_SAMPLES` for a check in Hangul itself.
#[test]
#[ignore = "writes files for the check in Hangul"]
fn write_samples() {
    let Some(dir) = std::env::var_os("DLT_NATIVE_SAMPLES") else { return };
    std::fs::write(std::path::Path::new(&dir).join("table_hwp_before.hwp"), fixture(3, 3, None).0).unwrap();
    let mut doc = Doc::new(3, 3, None);
    doc.edit(OfficeEdit::Split { row: 1, column: 1, into: Some(SplitInto { rows: 2, columns: 2 }) });
    doc.edit(OfficeEdit::RowHeight { row: 0, height: 60.0 });
    let id = doc.table().rows[0][1].id.clone();
    let bytes = doc.apply(Operation::SetStyle { node_ids: vec![id], patch: StylePatch { vertical_align: Some(VerticalAlign::Bottom), ..StylePatch::default() } });
    std::fs::write(std::path::Path::new(&dir).join("table_hwp.hwp"), bytes).unwrap();
}
