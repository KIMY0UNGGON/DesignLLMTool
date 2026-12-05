//! The sheet view of a worksheet (X5-G, 보기): gridlines, row and column headings, the zoom, and the window split.
//! Excel keeps them on the first `sheetView` of the worksheet part. An edit touches only those attributes and the `pane`
//! and `selection` children of the view; the rest of the part is copied byte for byte.
//!
//! The split positions `xSplit` and `ySplit` are twips that the desktop computes from its row heights and column widths; the
//! engine writes them as given.
use crate::{invalid, sheet};
use designllm_contracts::{DltResult, WorkbookPaneSelections, WorkbookSplitPanes};
use designllm_package::{xml, Package};
use roxmltree::Node;
use std::ops::Range;

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

fn view_node<'a>(root: Node<'a, 'a>) -> DltResult<Node<'a, 'a>> {
    let views = sheet::child(root, "sheetViews").ok_or_else(|| invalid("worksheet has no sheetViews"))?;
    views
        .children()
        .find(|n| n.is_element() && n.has_tag_name((NS, "sheetView")))
        .ok_or_else(|| invalid("worksheet has no sheetView"))
}

/// Removes the attribute `name` of the start tag at `element`, with the space in front of it.
fn remove_attribute(bytes: &[u8], element: &Range<usize>, name: &str) -> DltResult<Option<xml::Splice>> {
    let Some(value) = xml::attr_value_range(bytes, element.start, name)? else { return Ok(None) };
    let start = value.start.checked_sub(3 + name.len()).ok_or_else(|| invalid("malformed attribute"))?;
    if bytes.get(start) != Some(&b' ') || bytes.get(value.end) != Some(&b'"') {
        return Err(invalid("unexpected attribute layout"));
    }
    Ok(Some(xml::Splice { range: start..value.end + 1, replacement: Vec::new() }))
}

/// `A1`-style address of a zero-based (row, column).
fn address(row: u32, column: u32) -> String {
    format!("{}{}", crate::sqref::column_letters(column as i32 + 1), row + 1)
}

/// Zero-based (row, column) of an A1 address.
fn cell_position(text: &str) -> DltResult<(u32, u32)> {
    let (row, column) = sheet::coordinate(text)?;
    let row = u32::try_from(row - 1).map_err(|_| invalid("invalid cell address"))?;
    let column = u32::try_from(column - 1).map_err(|_| invalid("invalid cell address"))?;
    Ok((row, column))
}

/// Sets the gridlines, headings and zoom of the first sheet view of the worksheet part `part`. `None` keeps a flag.
/// Gridlines and headings are written as `0` when off and removed when on (their default). A zoom of 100 is written as
/// `zoomScaleNormal` only, as Excel does.
pub(crate) fn set_sheet_view(pkg: &mut Package, part: &str, show_grid_lines: Option<bool>, show_headers: Option<bool>, zoom: Option<u32>) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let range = view_node(doc.root_element())?.range();
    let mut splices = Vec::new();
    for (name, flag) in [("showGridLines", show_grid_lines), ("showRowColHeaders", show_headers)] {
        match flag {
            Some(true) => splices.extend(remove_attribute(&bytes, &range, name)?),
            Some(false) => splices.push(xml::set_attribute(&bytes, &range, name, "0")?),
            None => {}
        }
    }
    if let Some(zoom) = zoom {
        if !(10..=400).contains(&zoom) {
            return Err(invalid("zoom must be 10 to 400 percent"));
        }
        if zoom == 100 {
            splices.extend(remove_attribute(&bytes, &range, "zoomScale")?);
        } else {
            splices.push(xml::set_attribute(&bytes, &range, "zoomScale", &zoom.to_string())?);
        }
        splices.push(xml::set_attribute(&bytes, &range, "zoomScaleNormal", &zoom.to_string())?);
    }
    pkg.set_part(part, xml::apply_checked(&bytes, splices)?)
}

/// Splits the window of the worksheet part `part` (보기 > 나누기). `x` and `y` are the split positions in twips (0 = no split on
/// that axis), written as given. `row` and `column` are the zero-based top-left cells of the bottom and right panes; they may be
/// scrolled past the split, and must be 0 on an axis that is not split. `view` is the zero-based top-left cell of the window and
/// `active` the zero-based active cell: it lies in the bottom pane when its row is at or below `row`, and in the right pane when
/// its column is at or right of `column`. 0, 0 removes the split and keeps the window position. Any frozen panes are replaced.
/// A pane with a cell in `selections` gets that cell; a pane without one keeps the selection it already has in the view, and a
/// pane with no selection there gets the cell derived from the window.
pub(crate) fn set_window_split(pkg: &mut Package, part: &str, split: WindowSplit) -> DltResult<()> {
    let mut bytes = pkg.part(part)?.to_vec();
    // The window origin: sheetView/@topLeftCell, written only when it is not A1. It is applied on its own first: an empty
    // sheetView is replaced as a whole element by insert_child, which would overlap an attribute splice inside it.
    let origin = (split.view.0, split.view.1);
    let window = {
        let doc = sheet::document(&bytes)?;
        let view = view_node(doc.root_element())?;
        let range = view.range();
        match (origin != (0, 0), remove_attribute(&bytes, &range, "topLeftCell")?) {
            (true, _) => Some(xml::set_attribute(&bytes, &range, "topLeftCell", &address(origin.0, origin.1))?),
            (false, Some(removed)) => Some(removed),
            (false, None) => None,
        }
    };
    if let Some(splice) = window {
        bytes = xml::apply_checked(&bytes, vec![splice])?;
    }
    let doc = sheet::document(&bytes)?;
    let view = view_node(doc.root_element())?;
    let range = view.range();
    if (split.row > 0 && split.y == 0) || (split.column > 0 && split.x == 0) {
        return Err(invalid("a pane origin needs its split position (x or y)"));
    }
    let has_row = split.y > 0;
    let has_column = split.x > 0;
    let has_split = has_row || has_column;
    let sent = split.selections;
    if has_split
        && ((sent.bottom_left.is_some() && !has_row)
            || (sent.top_right.is_some() && !has_column)
            || (sent.bottom_right.is_some() && !(has_row && has_column)))
    {
        return Err(invalid("a pane selection needs its pane in the split"));
    }
    // The bottom and right panes start at `row` and `column`; the top and left panes at the window origin.
    let bottom = if has_row { split.row } else { split.view.0 };
    let right = if has_column { split.column } else { split.view.1 };
    let active = split.active;
    let in_bottom = has_row && active.0 >= bottom;
    let in_right = has_column && active.1 >= right;
    // The pane and selection children of the view, and the selections that carry a pane name (kept when the op gives none).
    let mut old: Vec<Range<usize>> = Vec::new();
    let mut existing: Vec<(String, String)> = Vec::new();
    for node in view.children().filter(|n| n.is_element()) {
        if node.has_tag_name((NS, "pane")) {
            old.push(node.range());
        } else if node.has_tag_name((NS, "selection")) {
            old.push(node.range());
            if let Some(pane) = node.attribute("pane") {
                let text = std::str::from_utf8(&bytes[node.range()]).map_err(|_| invalid("worksheet is not UTF-8"))?;
                existing.push((pane.to_owned(), text.to_owned()));
            }
        }
    }
    old.sort_by_key(|r| r.start);
    let mut fragment = String::new();
    if has_split {
        let mut pane = String::from("<pane");
        if has_column {
            pane.push_str(&format!(" xSplit=\"{}\"", split.x));
        }
        if has_row {
            pane.push_str(&format!(" ySplit=\"{}\"", split.y));
        }
        pane.push_str(&format!(" topLeftCell=\"{}\"", address(bottom, right)));
        let active_pane = match (in_bottom, in_right) {
            (true, true) => Some("bottomRight"),
            (true, false) => Some("bottomLeft"),
            (false, true) => Some("topRight"),
            (false, false) => None,
        };
        if let Some(name) = active_pane {
            pane.push_str(&format!(" activePane=\"{name}\""));
        }
        pane.push_str("/>");
        fragment.push_str(&pane);
        let selection = |name: Option<&str>, cell: (u32, u32)| {
            let text = address(cell.0, cell.1);
            match name {
                Some(name) => format!("<selection pane=\"{name}\" activeCell=\"{text}\" sqref=\"{text}\"/>"),
                None => format!("<selection activeCell=\"{text}\" sqref=\"{text}\"/>"),
            }
        };
        // The plain selection is the top-left pane's: the active cell when it lies in that pane and is not A1. Excel writes
        // none for a split with the active cell elsewhere (X5G_SPLIT_AFTER_SCROLL, X5G_SPLIT_SCROLLED_UPPER_PANE).
        if active != (0, 0) && active_pane.is_none() {
            fragment.push_str(&selection(None, active));
        }
        // Each split pane: its cell from the op, else its existing selection, else the cell derived from the window.
        let panes = [
            ("topRight", has_column, sent.top_right, if in_right && !in_bottom { active } else { (split.view.0, right) }),
            ("bottomLeft", has_row, sent.bottom_left, if in_bottom && !in_right { active } else { (bottom, split.view.1) }),
            ("bottomRight", has_row && has_column, sent.bottom_right, if in_bottom && in_right { active } else { (bottom, right) }),
        ];
        for (name, present, cell, derived) in panes {
            if !present {
                continue;
            }
            match (cell, existing.iter().find(|(pane, _)| pane.as_str() == name)) {
                (Some(cell), _) => fragment.push_str(&selection(Some(name), cell)),
                (None, Some((_, text))) => fragment.push_str(text),
                (None, None) => fragment.push_str(&selection(Some(name), derived)),
            }
        }
    }
    // Replace every pane and selection child with the new fragment, at the position of the first one.
    let mut splices = Vec::new();
    if let Some(first) = old.first().cloned() {
        for element in &old {
            splices.push(xml::remove_element(element));
        }
        if !fragment.is_empty() {
            splices.push(xml::insert_at(first.start, &fragment));
        }
    } else if !fragment.is_empty() {
        splices.push(xml::insert_child(&bytes, &range, None, &fragment)?);
    }
    pkg.set_part(part, xml::apply_checked(&bytes, splices)?)
}

/// The split request of [`set_window_split`]: zero-based cells, twips for the bars.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WindowSplit {
    pub row: u32,
    pub column: u32,
    pub x: u32,
    pub y: u32,
    pub view: (u32, u32),
    pub active: (u32, u32),
    pub selections: PaneCells,
}

/// The active cell of each split pane, zero-based. `None` keeps the pane's existing selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PaneCells {
    pub top_right: Option<(u32, u32)>,
    pub bottom_left: Option<(u32, u32)>,
    pub bottom_right: Option<(u32, u32)>,
}

/// The `SetWindowSplit` edit: `active` is the A1 address of the active cell (absent = A1), `selections` the A1 addresses of the
/// active cells of the split panes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn split_op(pkg: &mut Package, part: &str, row: u32, column: u32, x: u32, y: u32, view: (u32, u32), active: Option<&str>, selections: Option<&WorkbookPaneSelections>) -> DltResult<()> {
    let active = match active {
        Some(text) => cell_position(text)?,
        None => (0, 0),
    };
    let mut cells = PaneCells::default();
    if let Some(selections) = selections {
        cells.top_right = selections.top_right.as_deref().map(cell_position).transpose()?;
        cells.bottom_left = selections.bottom_left.as_deref().map(cell_position).transpose()?;
        cells.bottom_right = selections.bottom_right.as_deref().map(cell_position).transpose()?;
    }
    set_window_split(pkg, part, WindowSplit { row, column, x, y, view, active, selections: cells })
}

/// The split of a worksheet view (`pane` without `state="frozen"`), if the view has one.
pub(crate) fn split_panes(root: Node<'_, '_>) -> Option<WorkbookSplitPanes> {
    let view = view_node(root).ok()?;
    let pane = view.children().find(|n| n.is_element() && n.has_tag_name((NS, "pane")))?;
    if matches!(pane.attribute("state"), Some("frozen" | "frozenSplit")) {
        return None;
    }
    Some(WorkbookSplitPanes {
        x_split: pane.attribute("xSplit").and_then(|v| v.parse().ok()).unwrap_or(0.0),
        y_split: pane.attribute("ySplit").and_then(|v| v.parse().ok()).unwrap_or(0.0),
        top_left_cell: pane.attribute("topLeftCell").map(str::to_owned),
        active_pane: pane.attribute("activePane").map(str::to_owned),
        view_top_left_cell: view.attribute("topLeftCell").map(str::to_owned),
    })
}

/// Gridlines, headings and zoom of the first sheet view: (show gridlines, show headings, zoom in percent when set).
pub(crate) fn flags(root: Node<'_, '_>) -> (bool, bool, Option<u32>) {
    let Ok(view) = view_node(root) else { return (true, true, None) };
    let grid = view.attribute("showGridLines") != Some("0") && view.attribute("showGridLines") != Some("false");
    let headers = view.attribute("showRowColHeaders") != Some("0") && view.attribute("showRowColHeaders") != Some("false");
    (grid, headers, view.attribute("zoomScale").and_then(|v| v.parse().ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView tabSelected="1" workbookViewId="0"/></sheetViews><sheetData/></worksheet>"#;

    fn package(sheet_xml: &str) -> Package {
        let blank = crate::blank().expect("blank workbook");
        let mut pkg = Package::open(&blank).expect("open");
        let part = sheet::parts(&pkg).expect("parts")[0].clone();
        pkg.set_part(&part, sheet_xml.as_bytes().to_vec()).expect("set");
        pkg
    }

    fn part_text(pkg: &Package) -> String {
        let part = sheet::parts(pkg).expect("parts")[0].clone();
        String::from_utf8(pkg.part(&part).expect("part").to_vec()).expect("utf8")
    }

    #[test]
    fn gridlines_and_headings_toggle_their_attributes() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        set_sheet_view(&mut pkg, &part, Some(false), Some(false), None).unwrap();
        let text = part_text(&pkg);
        assert!(text.contains(r#"<sheetView showGridLines="0" showRowColHeaders="0" tabSelected="1" workbookViewId="0"/>"#), "{text}");
        set_sheet_view(&mut pkg, &part, Some(true), Some(true), None).unwrap();
        assert!(!part_text(&pkg).contains("showGridLines"));
        assert!(!part_text(&pkg).contains("showRowColHeaders"));
    }

    #[test]
    fn zoom_is_stored_like_excel_and_100_drops_zoom_scale() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        set_sheet_view(&mut pkg, &part, None, None, Some(85)).unwrap();
        assert!(part_text(&pkg).contains(r#"zoomScale="85" zoomScaleNormal="85""#));
        set_sheet_view(&mut pkg, &part, None, None, Some(100)).unwrap();
        let text = part_text(&pkg);
        assert!(!text.contains("zoomScale=\"85\"") && text.contains(r#"zoomScaleNormal="100""#), "{text}");
        assert!(set_sheet_view(&mut pkg, &part, None, None, Some(5)).is_err());
    }

    #[test]
    fn split_at_b2_writes_pane_and_three_selections() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        let split = WindowSplit { row: 1, column: 1, x: 1520, y: 680, view: (0, 0), active: (1, 1), ..Default::default() };
        set_window_split(&mut pkg, &part, split).unwrap();
        let text = part_text(&pkg);
        assert!(text.contains(r#"<pane xSplit="1520" ySplit="680" topLeftCell="B2" activePane="bottomRight"/><selection pane="topRight" activeCell="B1" sqref="B1"/><selection pane="bottomLeft" activeCell="A2" sqref="A2"/><selection pane="bottomRight" activeCell="B2" sqref="B2"/>"#), "{text}");
    }

    #[test]
    fn the_active_pane_follows_the_bottom_and_right_origins() {
        // The bottom pane starts at row 6 and the right pane at column H. The active cell decides the pane by those origins.
        for (active, pane) in [((6, 8), Some("bottomRight")), ((3, 8), Some("topRight")), ((6, 3), Some("bottomLeft")), ((3, 3), None)] {
            let mut pkg = package(SHEET);
            let part = sheet::parts(&pkg).unwrap()[0].clone();
            let split = WindowSplit { row: 5, column: 7, x: 2400, y: 680, view: (0, 0), active, ..Default::default() };
            set_window_split(&mut pkg, &part, split).unwrap();
            let text = part_text(&pkg);
            let attribute = pane.map(|name| format!(r#" activePane="{name}""#)).unwrap_or_default();
            assert!(text.contains(&format!(r#"<pane xSplit="2400" ySplit="680" topLeftCell="H6"{attribute}/>"#)), "{active:?}: {text}");
            let cell = address(active.0, active.1);
            if pane.is_none() {
                assert!(text.contains(&format!(r#"<selection activeCell="{cell}" sqref="{cell}"/>"#)), "{active:?}: {text}");
            } else {
                assert!(!text.contains("<selection activeCell="), "{active:?}: {text}");
            }
        }
    }

    #[test]
    fn a_pane_origin_without_its_split_position_is_refused() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        let split = WindowSplit { row: 3, column: 0, x: 0, y: 0, view: (0, 0), active: (0, 0), ..Default::default() };
        assert!(set_window_split(&mut pkg, &part, split).is_err());
    }

    #[test]
    fn a_split_made_on_a_frozen_window_replaces_the_freeze() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        sheet::freeze_panes(&mut pkg, &part, 2, 1, 0, 0, (2, 1)).unwrap();
        assert!(part_text(&pkg).contains(r#"state="frozen""#));
        set_window_split(&mut pkg, &part, WindowSplit { row: 1, column: 1, x: 1520, y: 680, view: (0, 0), active: (1, 1), ..Default::default() }).unwrap();
        let text = part_text(&pkg);
        assert!(!text.contains("frozen") && text.contains(r#"<pane xSplit="1520" ySplit="680" topLeftCell="B2" activePane="bottomRight"/>"#), "{text}");
        assert_eq!(text.matches("<pane").count(), 1, "{text}");
    }

    #[test]
    fn a_split_from_a_scrolled_view_on_an_empty_sheet_view_is_written() {
        // X5G_SPLIT_AFTER_SCROLL (Excel truth): window origin E12, bar after 2 rows and 1 column, bottom-right origin F14, active A1.
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        set_window_split(&mut pkg, &part, WindowSplit { row: 13, column: 5, x: 1590, y: 990, view: (11, 4), active: (0, 0), ..Default::default() }).unwrap();
        let text = part_text(&pkg);
        assert!(text.contains(r#"topLeftCell="E12""#), "{text}");
        assert!(text.contains(r#"<pane xSplit="1590" ySplit="990" topLeftCell="F14"/>"#), "{text}");
        assert!(text.contains(r#"<selection pane="topRight" activeCell="F12" sqref="F12"/><selection pane="bottomLeft" activeCell="E14" sqref="E14"/><selection pane="bottomRight" activeCell="F14" sqref="F14"/>"#), "{text}");
        assert!(!text.contains(r#"<selection activeCell="#), "a split writes no plain selection: {text}");
    }

    #[test]
    fn the_selection_of_each_pane_comes_from_the_op() {
        // X5G_SPLIT_SCROLLED_UPPER_PANE (Excel truth): split at B3, then the window scrolled to E12. The split keeps the
        // selections it was made with (topRight B1, bottomLeft A3, bottomRight B3); the window alone would derive B12 and E3.
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        let selections = PaneCells { top_right: Some((0, 1)), bottom_left: Some((2, 0)), bottom_right: Some((2, 1)) };
        let split = WindowSplit { row: 2, column: 1, x: 1590, y: 990, view: (11, 4), active: (2, 1), selections, ..Default::default() };
        set_window_split(&mut pkg, &part, split).unwrap();
        let text = part_text(&pkg);
        assert!(text.contains(r#"topLeftCell="E12""#), "{text}");
        assert!(text.contains(r#"<pane xSplit="1590" ySplit="990" topLeftCell="B3" activePane="bottomRight"/><selection pane="topRight" activeCell="B1" sqref="B1"/><selection pane="bottomLeft" activeCell="A3" sqref="A3"/><selection pane="bottomRight" activeCell="B3" sqref="B3"/>"#), "{text}");
    }

    #[test]
    fn a_pane_without_a_cell_in_the_op_keeps_its_existing_selection() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        let first = PaneCells { top_right: Some((0, 1)), bottom_left: Some((2, 0)), bottom_right: Some((2, 1)) };
        set_window_split(&mut pkg, &part, WindowSplit { row: 2, column: 1, x: 1590, y: 990, view: (0, 0), active: (2, 1), selections: first, ..Default::default() }).unwrap();
        // The second edit moves the vertical bar and sends only the top-right cell: the bottom panes keep their selections.
        let second = PaneCells { top_right: Some((0, 4)), ..Default::default() };
        set_window_split(&mut pkg, &part, WindowSplit { row: 2, column: 1, x: 2400, y: 990, view: (0, 0), active: (2, 1), selections: second, ..Default::default() }).unwrap();
        let text = part_text(&pkg);
        assert!(text.contains(r#"<selection pane="topRight" activeCell="E1" sqref="E1"/><selection pane="bottomLeft" activeCell="A3" sqref="A3"/><selection pane="bottomRight" activeCell="B3" sqref="B3"/>"#), "{text}");
        assert_eq!(text.matches("<selection").count(), 3, "{text}");
    }

    #[test]
    fn a_selection_for_a_pane_the_split_does_not_have_is_refused() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        let selections = PaneCells { bottom_left: Some((2, 0)), ..Default::default() };
        // A split on the columns only has no bottom pane.
        let split = WindowSplit { row: 0, column: 1, x: 1520, y: 0, view: (0, 0), active: (0, 1), selections, ..Default::default() };
        assert!(set_window_split(&mut pkg, &part, split).is_err());
        // Removing the split ignores the selections.
        set_window_split(&mut pkg, &part, WindowSplit { selections, ..Default::default() }).unwrap();
        assert!(!part_text(&pkg).contains("<pane"));
    }

    #[test]
    fn the_op_selections_are_read_from_a1_addresses() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        let selections = WorkbookPaneSelections { top_right: Some("B1".to_owned()), bottom_left: Some("A3".to_owned()), bottom_right: None };
        split_op(&mut pkg, &part, 2, 1, 1590, 990, (0, 0), Some("B3"), Some(&selections)).unwrap();
        let text = part_text(&pkg);
        assert!(text.contains(r#"<selection pane="topRight" activeCell="B1" sqref="B1"/><selection pane="bottomLeft" activeCell="A3" sqref="A3"/><selection pane="bottomRight" activeCell="B3" sqref="B3"/>"#), "{text}");
    }

    #[test]
    fn removing_the_split_keeps_the_window_origin_and_drops_panes() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        set_window_split(&mut pkg, &part, WindowSplit { row: 3, column: 2, x: 2560, y: 1360, view: (0, 0), active: (0, 0), ..Default::default() }).unwrap();
        assert!(part_text(&pkg).contains("<pane"));
        set_window_split(&mut pkg, &part, WindowSplit { row: 0, column: 0, x: 0, y: 0, view: (0, 0), active: (0, 0), ..Default::default() }).unwrap();
        assert!(!part_text(&pkg).contains("<pane") && !part_text(&pkg).contains("<selection"));
    }
}
