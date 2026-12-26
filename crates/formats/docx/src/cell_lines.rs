//! The lines of table cells that have borders of their own (`w:tcBorders`). The flow layout draws one line around every cell of a
//! table (`Table::style`); here the cells of a table with such a cell get their own four lines: each side takes the cell's border,
//! else the row's exceptions, the table's borders and its style's (`cell_format::own_cell_lines`).

use std::collections::BTreeMap;

use designllm_contracts::{Artifact, DltResult, EngineContext, FlowBlock, Id, Point, Primitive, RenderScene, Style, Table};

use crate::engine;
use crate::model::{self, Rec};
use crate::table_structure::cell_format::{own_cell_lines, CellLines};
use crate::tree::{is_w, node_at, Tree};

/// Replaces the line around each cell of such tables with the cell's lines, drawn over the table's cells.
pub(crate) fn draw(scene: &mut RenderScene, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<()> {
    let Some(native) = artifact.native.as_ref() else { return Ok(()) };
    let mut tables = Vec::new();
    engine::document_of(artifact)?.sections.iter().for_each(|section| collect(&section.blocks, &mut tables));
    if tables.is_empty() {
        return Ok(());
    }
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = crate::guard::open_input_package(&original.bytes)?;
    let part = package.part(&original.doc_part)?;
    if !part.windows(b"tcBorders".len()).any(|bytes| bytes == b"tcBorders") {
        return Ok(());
    }
    let tree = Tree::parse(part)?;
    let records = model::records_from_mappings(&native.mappings)?;
    for table in tables {
        let Some(Rec::Table { path: Some(path), .. }) = records.get(&table.id) else { continue };
        let Some(lines) = node_at(tree.root(), path).filter(|n| is_w(*n, "tbl")).and_then(|node| own_cell_lines(&tree, node, table, &original.styles)) else { continue };
        scene.pages.iter_mut().for_each(|page| draw_table(&mut page.primitives, &lines));
    }
    Ok(())
}

fn collect<'a>(blocks: &'a [FlowBlock], out: &mut Vec<&'a Table>) {
    for block in blocks {
        if let FlowBlock::Table(table) = block {
            out.push(table);
            table.rows.iter().flatten().for_each(|cell| collect(&cell.blocks, out));
        }
    }
}

fn draw_table(primitives: &mut Vec<Primitive>, cells: &BTreeMap<Id, CellLines>) {
    let mut drawn = Vec::new();
    let mut last = 0;
    for (index, primitive) in primitives.iter_mut().enumerate() {
        let Primitive::Shape { node_id, bounds, style, .. } = primitive else { continue };
        let Some(lines) = cells.get(node_id) else { continue };
        style.stroke = "none".into();
        style.stroke_width = 0;
        last = index + 1;
        let (left, top, right, bottom) = (bounds.x, bounds.y, bounds.x + bounds.width, bounds.y + bounds.height);
        // Top, left, bottom, right, as `CellLines` has them.
        let ends = [(left, top, right, top), (left, top, left, bottom), (left, bottom, right, bottom), (right, top, right, bottom)];
        for (line, (x0, y0, x1, y1)) in lines.iter().zip(ends) {
            if let Some(line) = line {
                let style = Style { stroke: line.color.clone(), stroke_width: line.width, ..Style::default() };
                drawn.push(Primitive::Line { node_id: node_id.clone(), from: Point { x: x0, y: y0 }, to: Point { x: x1, y: y1 }, style, arrow: false });
            }
        }
    }
    primitives.splice(last..last, drawn);
}
