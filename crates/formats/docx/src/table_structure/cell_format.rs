//! Home > Borders and Home > Shading on table cells (`Operation::SetBordersShading` whose `paragraph_ids` are cells), and the
//! lines the layout draws for cells with borders of their own.
//!
//! Word 16 (Korean, measured 2026-12-25 with `word-oracle/cell_format_cases.py` and `merged_cell_and_break_cases.py`):
//! - Shading writes `<w:shd w:val="clear" w:color="auto" w:fill="RRGGBB"/>` in the `w:tcPr` of each cell, and of each `w:tc` a cell
//!   merged over rows goes on in; no fill writes `w:fill="auto"`.
//! - A border goes on the sides of the selection that no selected cell faces: the cell takes the side in `w:tcBorders`, and the
//!   cell facing it takes the opposite side. A facing cell wider than the selection is left alone.
//! - A line taken away is `w:val="nil"` where the table draws one there, and no element where it does not.
//! - A line the table draws already is not written.
//! - The button of one side takes the line away when it is drawn already; Outside Borders does not.
//! - No Border takes the lines between the selected cells too.

use designllm_contracts::{BorderMode, BorderSide};

use super::*;
use crate::styles::{border_edges, table_border_edges, BorderLine, StyleTable, TableBorderEdges};

/// What an edit does to cells. `shading`: `Some(None)` takes the fill away.
pub(crate) struct CellFormat<'a> {
    pub(crate) ids: &'a [Id],
    pub(crate) borders: Option<&'a [BorderSide]>,
    pub(crate) mode: BorderMode,
    pub(crate) shading: Option<Option<String>>,
}

const SIDES: [BorderSide; 4] = [BorderSide::Top, BorderSide::Left, BorderSide::Bottom, BorderSide::Right];

/// Whether one of `ids` is a table cell of the document.
pub(crate) fn names_a_cell(artifact: &Artifact, ids: &[Id]) -> DltResult<bool> {
    let document = document_of(artifact)?;
    Ok(ids.iter().any(|id| document.sections.iter().any(|s| table_of_cell(&s.blocks, id).is_some())))
}

/// Applies `format` to its cells, all of one table.
pub(crate) fn format_cells(engine: &DocxEngine, artifact: &Artifact, original: &Original, format: &CellFormat<'_>, context: &EngineContext<'_>) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let table = cells_table(artifact, format.ids)?.ok_or_else(|| DltError::invalid("set_borders_shading takes paragraphs or table cells, not both"))?;
    let (next, _, diagnostics) = apply(engine, artifact, original, &table, TableEdit::FormatCells(format), context)?;
    Ok((next, format.ids.to_vec(), diagnostics))
}

fn name(side: BorderSide) -> &'static str {
    match side {
        BorderSide::Top => "top",
        BorderSide::Left => "left",
        BorderSide::Bottom => "bottom",
        BorderSide::Right => "right",
    }
}

fn facing(side: BorderSide) -> BorderSide {
    match side {
        BorderSide::Top => BorderSide::Bottom,
        BorderSide::Left => BorderSide::Right,
        BorderSide::Bottom => BorderSide::Top,
        BorderSide::Right => BorderSide::Left,
    }
}

/// The place (row, cell) of a `w:tc`.
type Place = (usize, usize);

impl TableXml<'_> {
    /// The places of the cells `chosen`, with those a cell merged over rows goes on in.
    fn chosen_places(&self, chosen: &dyn Fn(usize, usize) -> bool) -> BTreeSet<Place> {
        let mut out = BTreeSet::new();
        for (r, row) in self.rows.iter().enumerate() {
            for (c, cell) in row.cells.iter().enumerate() {
                let above = || {
                    let r = r.checked_sub(1)?;
                    Some((r, self.rows[r].cells.iter().position(|above| above.start == cell.start)?))
                };
                if if cell.merge() == Merge::Continued { above().is_some_and(|above| out.contains(&above)) } else { chosen(r, c) } {
                    out.insert((r, c));
                }
            }
        }
        out
    }

    /// The cells that lie against `side` of the cell at `place`.
    fn facing_cells(&self, (r, c): Place, side: BorderSide) -> Vec<Place> {
        let cell = &self.rows[r].cells[c];
        let row = match side {
            BorderSide::Left => return c.checked_sub(1).map(|c| (r, c)).into_iter().collect(),
            BorderSide::Right => return (c + 1 < self.rows[r].cells.len()).then_some((r, c + 1)).into_iter().collect(),
            BorderSide::Top => r.checked_sub(1),
            BorderSide::Bottom => (r + 1 < self.rows.len()).then_some(r + 1),
        };
        let (from, to) = (cell.start, cell.start + cell.span());
        row.into_iter().flat_map(|r| self.rows[r].cells.iter().enumerate().filter(|(_, other)| other.start < to && from < other.start + other.span()).map(move |(c, _)| (r, c))).collect()
    }

    /// The line the table itself draws at `side` of the cell at `place`: `edges`, with the row's exceptions over them.
    fn table_line(&self, (r, c): Place, side: BorderSide, edges: &TableBorderEdges) -> Option<BorderLine> {
        let inside = match side {
            BorderSide::Top => r > 0,
            BorderSide::Bottom => r + 1 < self.rows.len(),
            BorderSide::Left => c > 0,
            BorderSide::Right => c + 1 < self.rows[r].cells.len(),
        };
        let edge = match side {
            _ if !inside => name(side),
            BorderSide::Top | BorderSide::Bottom => "insideH",
            BorderSide::Left | BorderSide::Right => "insideV",
        };
        let own = self.rows[r].node.and_then(|row| child_of(row, "tblPrEx"));
        border_edges(own, "tblBorders").remove(edge).unwrap_or_else(|| edges.get(edge).cloned().flatten())
    }

    /// The cell's own line at `side`: `None` when it gives none, `Some(None)` for `nil`.
    fn own_line(&self, (r, c): Place, side: BorderSide) -> Option<Option<BorderLine>> {
        border_edges(self.rows[r].cells[c].node.and_then(|cell| child_of(cell, "tcPr")), "tcBorders").remove(name(side))
    }

    /// The line drawn at `side` of the cell at `place`.
    fn line(&self, place: Place, side: BorderSide, edges: &TableBorderEdges) -> Option<BorderLine> {
        self.own_line(place, side).unwrap_or_else(|| self.table_line(place, side, edges))
    }

    fn table_edges(&self, styles: &StyleTable) -> TableBorderEdges {
        let properties = child_of(self.node, "tblPr");
        styles.resolved_table_borders(crate::styles::TableLook::parse(properties).style.as_deref(), &table_border_edges(properties))
    }

    /// Home > Borders and Home > Shading on the cells `chosen` (row, place in the row).
    pub(super) fn format_cells(&mut self, chosen: &dyn Fn(usize, usize) -> bool, format: &CellFormat<'_>, styles: &StyleTable) -> DltResult<()> {
        let places = self.chosen_places(chosen);
        if let Some(fill) = &format.shading {
            let fill = fill.as_deref().unwrap_or("auto");
            for place in &places {
                self.set_property(*place, |pr| pr.set("w:shd", format!(r#"<w:shd w:val="clear" w:color="auto" w:fill="{fill}"/>"#)));
            }
        }
        let Some(sides) = format.borders else { return Ok(()) };
        let edges = self.table_edges(styles);
        // The sides of the selection: those of its cells that face no cell of it.
        let outer: Vec<(Place, BorderSide)> = places
            .iter()
            .flat_map(|place| SIDES.map(|side| (*place, side)))
            .filter(|(place, side)| sides.contains(side) && !self.facing_cells(*place, *side).iter().any(|other| places.contains(other)))
            .collect();
        let mut lines: BTreeMap<(Place, BorderSide), bool> = BTreeMap::new();
        if format.mode == BorderMode::Replace {
            lines.extend(places.iter().flat_map(|place| SIDES.map(|side| ((*place, side), false))));
        }
        let drawn = |(place, side): &(Place, BorderSide)| {
            self.line(*place, *side, &edges).is_some() || self.facing_cells(*place, *side).iter().any(|other| self.own_line(*other, facing(*side)).flatten().is_some())
        };
        // Outside Borders (all four sides) stays on when pressed again, unlike the buttons of one side.
        let add = format.mode != BorderMode::Toggle || SIDES.iter().all(|side| sides.contains(side)) || !outer.iter().all(drawn);
        lines.extend(outer.into_iter().map(|side| (side, add)));
        // The cells that face them, where none reaches beyond the selection.
        let columns = |place: &Place| self.rows[place.0].cells[place.1].start..self.rows[place.0].cells[place.1].start + self.rows[place.0].cells[place.1].span();
        let mut mirrored = Vec::new();
        for ((place, side), add) in &lines {
            for other in self.facing_cells(*place, *side).into_iter().filter(|other| !places.contains(other)) {
                let covered = matches!(side, BorderSide::Left | BorderSide::Right)
                    || columns(&other).all(|column| places.iter().any(|chosen| chosen.0 == place.0 && columns(chosen).contains(&column)));
                if covered {
                    mirrored.push(((other, facing(*side)), *add));
                }
            }
        }
        lines.extend(mirrored);
        let mut changes: BTreeMap<Place, Vec<(BorderSide, Option<&'static str>)>> = BTreeMap::new();
        for ((place, side), add) in lines {
            let table = self.table_line(place, side, &edges);
            let same = table.as_ref().is_some_and(|line| line.color.eq_ignore_ascii_case("#000000") && line.width == 6_350 && line.layout == 6_350);
            let value = match add {
                true if same && self.own_line(place, side).is_none() => continue,
                true => Some(r#"w:val="single" w:sz="4" w:space="0" w:color="auto""#),
                false if table.is_some() => Some(r#"w:val="nil""#),
                false => None,
            };
            changes.entry(place).or_default().push((side, value));
        }
        for ((r, c), changes) in changes {
            let node = self.rows[r].cells[c].node.and_then(|cell| child_of(child_of(cell, "tcPr")?, "tcBorders"));
            let mut parts = node.map(|node| parts_of(self.tree, node, border_rank)).unwrap_or_default();
            for (side, value) in changes {
                // Strict and right-to-left files name the sides start and end.
                let logical = match side {
                    BorderSide::Left => "w:start",
                    BorderSide::Right => "w:end",
                    _ => "",
                };
                let key = if has_part(&parts, logical) { logical.to_string() } else { format!("w:{}", name(side)) };
                match value {
                    Some(value) => set_part(&mut parts, &key, border_rank(&key).unwrap_or(u32::MAX), format!("<{key} {value}/>").into_bytes()),
                    None => remove_part(&mut parts, &key),
                }
            }
            self.set_property((r, c), |pr| if parts.is_empty() { pr.remove(&["w:tcBorders"]) } else { pr.set("w:tcBorders", joined("w:tcBorders", &parts)) });
        }
        Ok(())
    }

    fn set_property(&mut self, (r, c): Place, change: impl FnOnce(&mut Props)) {
        self.change_row(r, &mut None, |row| {
            change(&mut row.cells[c].pr);
            row.cells[c].raw = None;
        });
    }
}

/// The lines of a cell: top, left, bottom, right.
pub(crate) type CellLines = [Option<BorderLine>; 4];

/// The lines of the cells of `table` (the `w:tbl` `node`) by cell id, when one of its cells has borders of its own. `None` for a
/// table without them, and for one whose cells are not those of the model (an edit that is not saved yet).
pub(crate) fn own_cell_lines(tree: &Tree<'_>, node: Node<'_, '_>, table: &Table, styles: &StyleTable) -> Option<BTreeMap<Id, CellLines>> {
    let own = elements(node).into_iter().filter(|n| is_w(*n, "tr")).flat_map(elements).filter(|n| is_w(*n, "tc"));
    if !own.into_iter().any(|cell| child_of(cell, "tcPr").and_then(|pr| child_of(pr, "tcBorders")).is_some_and(|b| SIDES.iter().any(|s| child_of(b, name(*s)).is_some()) || child_of(b, "start").is_some() || child_of(b, "end").is_some())) {
        return None;
    }
    let xml = TableXml::read(tree, node).ok()?;
    let cells = xml.model_cells();
    let counts: Vec<usize> = xml.rows.iter().enumerate().map(|(r, row)| usize::from(row.before > 0) + cells.keys().filter(|(row, _)| *row == r).count()).collect();
    if counts != table.rows.iter().map(Vec::len).collect::<Vec<_>>() {
        return None;
    }
    let edges = xml.table_edges(styles);
    let mut out = BTreeMap::new();
    for ((r, c), index) in &cells {
        let model = table.rows.get(*r)?.get(*index)?;
        // The bottom of a cell merged over rows is that of the last cell it goes on in.
        let mut last = (*r, *c);
        while let Some(next) = xml.rows.get(last.0 + 1).and_then(|row| row.cells.iter().position(|cell| cell.start == xml.rows[*r].cells[*c].start && cell.merge() == Merge::Continued)) {
            last = (last.0 + 1, next);
        }
        out.insert(model.id.clone(), SIDES.map(|side| xml.line(if side == BorderSide::Bottom { last } else { (*r, *c) }, side, &edges)));
    }
    Some(out)
}
