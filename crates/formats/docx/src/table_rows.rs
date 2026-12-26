//! The row properties of one DOCX table for the flow layout (`flow::TableRowFlags`, `flow::LayoutOptions::table_rows`) and its
//! horizontal frame (`TableFrame`, `flow::LayoutOptions::table_insets`), read from its `w:tbl` element. The body (`engine.rs`)
//! and the parts laid out on their own (headers and footers, notes, text boxes, see `parse::parse_part` and
//! `parse::parse_note_part`) read them the same way: Word applies the body's table rules in every story
//! (docs/office/word-table-stories.md §3.1).

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{DltResult, Id, EMU_PER_TWIP};
use designllm_flow as flow;

use crate::styles::StyleTable;
use crate::tree;

/// The row properties of the table `table` (`w:tbl`) (`w:trPr`): the leading `w:tblHeader` rows, the `w:cantSplit` flag and the
/// `w:trHeight` of each row (a row without its own `w:cantSplit` or `w:tblHeader` takes its table style's, and a first row
/// without its own `w:trHeight` the style's `firstRow` height when the table look turns the first row on), the layout widths of
/// the table's horizontal border edges (its own `w:tblBorders` over its table style), and the line of each row boundary
/// (`boundary_lines`).
pub(crate) fn table_flags(table: roxmltree::Node<'_, '_>, styles: &StyleTable) -> flow::TableRowFlags {
    table_flags_of(table, styles, &|_| true)
}

/// [`table_flags`] for the rows of `table` whose index `keep` takes (the others are not laid out: deleted by a tracked change,
/// engine.rs `remove_deleted_rows`).
pub(crate) fn table_flags_of(table: roxmltree::Node<'_, '_>, styles: &StyleTable, keep: &dyn Fn(usize) -> bool) -> flow::TableRowFlags {
    fn tr_pr<'a, 'i>(tr: roxmltree::Node<'a, 'i>) -> Option<roxmltree::Node<'a, 'i>> {
        tree::elements(tr).into_iter().find(|n| tree::is_w(*n, "trPr"))
    }
    // A row's own on/off property, None when its `w:trPr` does not give it.
    let own_flag = |tr: roxmltree::Node<'_, '_>, name: &str| {
        tr_pr(tr).and_then(|pr| tree::elements(pr).into_iter().find(|n| tree::is_w(*n, name))).map(|n| crate::props::on_off(tree::w_attr(n, "val")))
    };
    let rows: Vec<_> = crate::parse::table_rows(table).into_iter().enumerate().filter(|(k, _)| keep(*k)).map(|(_, (_, tr))| tr).collect();
    let tbl_pr = tree::elements(table).into_iter().find(|n| tree::is_w(*n, "tblPr"));
    let look = crate::styles::TableLook::parse(tbl_pr);
    let style = look.style.as_deref();
    let row_props = styles.table_row_props(style);
    let header = rows.iter().take_while(|tr| own_flag(**tr, "tblHeader").or(row_props.header).unwrap_or(false)).count();
    let cant_split: Vec<bool> = rows.iter().map(|tr| own_flag(*tr, "cantSplit").or(row_props.cant_split).unwrap_or(false)).collect();
    let mut heights: Vec<Option<flow::RowHeight>> = rows.iter().map(|tr| tr_pr(*tr).and_then(crate::styles::tr_height)).collect();
    // The style's `firstRow` height (word-layout-model.md §4.2, TSTY); the style's own row height is not used, as in Word.
    let first_own = rows.first().and_then(|tr| tr_pr(*tr)).is_some_and(|pr| tree::elements(pr).into_iter().any(|n| tree::is_w(n, "trHeight")));
    if let (false, true, Some(first)) = (first_own, look.first_row, heights.first_mut()) {
        *first = styles.first_row_height(style);
    }
    let own = crate::styles::table_border_edges(tbl_pr);
    let edges = styles.resolved_table_borders(style, &own);
    let layout = |name: &str| edges.get(name).cloned().flatten().map_or(0, |line| line.layout);
    let stroke = styles.table_border_line(style, &own).map_or(0, |line| line.width);
    let borders = flow::TableBorders { top: layout("top"), inside_h: layout("insideH"), bottom: layout("bottom"), stroke };
    let margins = crate::parse::CellMargins::read(tbl_pr.and_then(|pr| pr.children().find(|n| tree::is_w(*n, "tblCellMar"))));
    let top = margins.top.unwrap_or_else(|| styles.table_cell_margins(style)[0]);
    let mut flags = flow::TableRowFlags { header, cant_split, heights, borders: Some(borders), ..Default::default() };
    flags.lines = boundary_lines(&rows, &borders, top, styles, &mut flags.hide_marks);
    flags
}

/// What sets the x of one DOCX table (word-layout-model.md §4.6, XCOL), in EMU: its indent (`w:tblInd`, its table style's when
/// it has none), the layout width of the left line of its first cell (that cell's `w:tcBorders/w:left`, else the table's left
/// edge over its style), and the left margin of its first cell (`w:tcMar/w:left`, else the table's `w:tblCellMar/w:left`, else
/// its table style's, [`StyleTable::table_cell_margins`], as the cell's padding is read). [`TableFrame::insets`] places the table by the document's compatibility mode.
/// `legacy_moves`: the table or its style chain gives an indent, or the table has a table style (bug record 331).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TableFrame {
    pub(crate) indent: i64,
    pub(crate) left_line: i64,
    pub(crate) first_margin: i64,
    pub(crate) legacy_moves: bool,
}

impl TableFrame {
    /// The flow frame of the table: its column grid starts at `outside_left` from the left edge of the text area. Word 2013 and
    /// later (compatibility mode 15) put the outer edge of the left border at the indent, so the grid lies half the border width
    /// right of it (sz4 0.24 pt, sz12 0.72 pt; Word's 0.12 pt grid is not applied, §6 U23). In an older mode (`legacy`) the
    /// first cell's text lines up with the indent: the grid lies that cell's left margin left of it, whatever the border. A table
    /// with no indent of its own in a document with no table style (HWP-converted forms) is not moved: its grid starts at the
    /// text area's edge (word-balance-model.md §8, `hwp_form_cases.py` `ltx2`, `ltx3`).
    pub(crate) fn insets(self, legacy: bool) -> flow::TableInsets {
        let outside_left = match (legacy, self.legacy_moves) {
            (true, true) => self.indent.saturating_sub(self.first_margin),
            (true, false) => self.indent,
            (false, _) => self.indent.saturating_add(self.left_line / 2),
        };
        flow::TableInsets { cell_padding: flow::CELL_PADDING, outside_left, outside_top: 0, outside_bottom: 0 }
    }
}

/// The flow frames (`flow::LayoutOptions::table_insets`) of the tables of `frames`, placed as [`TableFrame::insets`] does.
pub(crate) fn insets(frames: &BTreeMap<Id, TableFrame>, legacy: bool) -> BTreeMap<Id, flow::TableInsets> {
    frames.iter().map(|(id, frame)| (id.clone(), frame.insets(legacy))).collect()
}

/// The [`TableFrame`] of the table `table` (`w:tbl`).
pub(crate) fn table_frame(table: roxmltree::Node<'_, '_>, styles: &StyleTable) -> TableFrame {
    let kids = tree::elements(table);
    let tbl_pr = kids.iter().copied().find(|n| tree::is_w(*n, "tblPr"));
    let look = crate::styles::TableLook::parse(tbl_pr);
    let style = look.style.as_deref();
    let indent = crate::styles::table_indent(tbl_pr).or_else(|| styles.table_indent(style));
    let legacy_moves = indent.is_some() || styles.has_table_style(style);
    let indent = indent.unwrap_or(0);
    let first_cell = crate::parse::table_rows(table).first().map(|(_, tr)| *tr).and_then(|tr| crate::parse::row_children(tr).into_iter().map(|(_, n)| n).find(|n| tree::is_w(*n, "tc")));
    let tc_pr = first_cell.and_then(|tc| tree::elements(tc).into_iter().find(|n| tree::is_w(*n, "tcPr")));
    let width = |line: Option<crate::styles::BorderLine>| line.map_or(0, |line| line.layout);
    // A cell's own left edge (a `nil` one included) wins over the table's.
    let left_line = match crate::styles::border_edges(tc_pr, "tcBorders").remove("left") {
        Some(line) => width(line),
        None => width(styles.resolved_table_borders(style, &crate::styles::table_border_edges(tbl_pr)).remove("left").flatten()),
    };
    let margins = |pr: Option<roxmltree::Node<'_, '_>>, tag: &str| crate::parse::CellMargins::read(pr.and_then(|pr| tree::elements(pr).into_iter().find(|n| tree::is_w(*n, tag)))).left;
    let first_margin = margins(tc_pr, "tcMar").or_else(|| margins(tbl_pr, "tblCellMar")).unwrap_or_else(|| styles.table_cell_margins(style)[1]);
    TableFrame { indent, left_line, first_margin, legacy_moves }
}

/// Whether the tables of a document are laid out as before Word 2013: its settings part (`settings`, None when the package has
/// none) gives a `w:compatSetting` `compatibilityMode` below 15, or gives none (Word opens such a document in compatibility mode).
pub(crate) fn legacy_tables(settings: Option<&[u8]>) -> DltResult<bool> {
    let Some(bytes) = settings else { return Ok(true) };
    let tree = tree::Tree::parse(bytes)?;
    let mode = tree
        .root()
        .descendants()
        .find(|n| tree::is_w(*n, "compatSetting") && tree::w_attr(*n, "name") == Some("compatibilityMode"))
        .and_then(|n| tree::w_attr(n, "val"))
        .and_then(crate::units::parse_int);
    Ok(mode.is_none_or(|mode| mode < 15))
}

/// The layout width of the line at each row boundary of a table (word-layout-model.md §4.2, TCB, PREX): `nrows + 1` widths, the
/// first above the first row, the last below the last row. At each boundary every grid column takes the wider of the upper cell's
/// `w:tcBorders/w:bottom` and the lower cell's `w:tcBorders/w:top`; a cell side without its own value takes its row's inside
/// edge (the row's `w:tblPrEx/w:tblBorders/w:insideH`, else the table's `insideH`). The first row's cell tops and the last row's
/// cell bottoms replace the table's top and bottom edges, which a cell without its own value takes. A `nil` or `none` line is 0,
/// and the boundary is its widest column. The lower cell's top margin absorbs the excess of the upper border.
/// The same rule holds across a vertical merge, even where the horizontal line is not drawn (#335).
pub(crate) fn boundary_lines(
    rows: &[roxmltree::Node<'_, '_>], edges: &flow::TableBorders, default_top: i64, styles: &StyleTable,
    hide_marks: &mut BTreeSet<(usize, usize)>,
) -> Vec<i64> {
    struct Side { start: usize, end: usize, top: Option<i64>, bottom: Option<i64>, margin: i64 }
    // Word measures cell borders in whole twips, including odd sizes in eighths of a point.
    let width = |line: Option<crate::styles::BorderLine>| line.map_or(0, |line| line.layout / EMU_PER_TWIP * EMU_PER_TWIP);
    let mut cells: Vec<Vec<Side>> = Vec::with_capacity(rows.len());
    let mut inside: Vec<i64> = Vec::with_capacity(rows.len());
    for tr in rows {
        let kids = tree::elements(*tr);
        let prex = kids.iter().copied().find(|n| tree::is_w(*n, "tblPrEx"));
        let mut prex_edges = crate::styles::border_edges(prex, "tblBorders");
        inside.push(prex_edges.remove("insideH").map_or(edges.inside_h, width));
        let mut row = Vec::new();
        let mut column = crate::parse::grid_skip(*tr, "gridBefore");
        for tc in crate::parse::row_children(*tr).into_iter().map(|(_, n)| n).filter(|n| tree::is_w(*n, "tc")) {
            let tc_pr = tree::elements(tc).into_iter().find(|n| tree::is_w(*n, "tcPr"));
            let child = |name: &str| tc_pr.and_then(|pr| tree::elements(pr).into_iter().find(|n| tree::is_w(*n, name)));
            let span = child("gridSpan").and_then(|n| tree::w_attr(n, "val")).and_then(crate::units::parse_int).filter(|v| *v >= 1).unwrap_or(1);
            let margin = crate::parse::CellMargins::read(child("tcMar")).top.unwrap_or(default_top).max(0);
            if child("hideMark").is_some_and(|n| crate::props::on_off(tree::w_attr(n, "val"))) {
                // Even an inherited pBdr with nil edges keeps the final empty paragraph's line in Word.
                let ppr = tc.children().rfind(|n| tree::is_w(*n, "p")).and_then(|p| p.children().find(|n| tree::is_w(*n, "pPr")));
                let pstyle = ppr.and_then(|pr| pr.children().find(|n| tree::is_w(*n, "pStyle"))).and_then(|n| tree::w_attr(n, "val"));
                if !ppr.is_some_and(|pr| pr.children().any(|n| tree::is_w(n, "pBdr"))) && !styles.para_has_borders(pstyle) {
                    hide_marks.insert((cells.len(), column));
                }
            }
            let mut own = crate::styles::border_edges(tc_pr, "tcBorders");
            let end = column.saturating_add(usize::try_from(span).unwrap_or(1));
            row.push(Side { start: column, end, top: own.remove("top").map(width), bottom: own.remove("bottom").map(width), margin });
            column = end;
        }
        cells.push(row);
    }
    let nrows = rows.len();
    let columns = cells.iter().flatten().map(|side| side.end).max().unwrap_or(0);
    let at = |r: usize, c: usize| cells[r].iter().find(|side| side.start <= c && c < side.end);
    let mut lines = Vec::with_capacity(nrows + 1);
    for k in 0..=nrows {
        let column_line = |c: usize| {
            if k == 0 {
                return at(0, c).and_then(|side| side.top).unwrap_or(edges.top);
            }
            if k == nrows {
                return at(nrows - 1, c).and_then(|side| side.bottom).unwrap_or(edges.bottom);
            }
            let (upper, lower) = (at(k - 1, c), at(k, c));
            let margin = lower.map_or(0, |side| side.margin);
            let upper = upper.and_then(|side| side.bottom).unwrap_or(inside[k - 1]);
            let lower = lower.and_then(|side| side.top).unwrap_or(inside[k]);
            upper.saturating_sub(margin).max(lower)
        };
        let line = if columns == 0 {
            match k {
                0 => edges.top,
                k if k == nrows => edges.bottom,
                k => inside[k - 1].max(inside[k]),
            }
        } else {
            (0..columns).map(column_line).max().unwrap_or(0)
        };
        lines.push(line);
    }
    lines
}
