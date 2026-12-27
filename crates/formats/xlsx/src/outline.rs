//! Row outline levels (Excel 16, Data > Group, Ungroup, Show levels). A level is the `outlineLevel` attribute of a row. `hidden`
//! hides a detail row; `collapsed` marks the summary row after a hidden group. `sheetFormatPr` records the deepest level in use
//! (`outlineLevelRow`, `outlineLevelCol`). Summary rows sit below their detail rows, the default `summaryBelow`.
use super::*;
use designllm_package::xml::{self, Splice};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// Excel keeps eight outline levels: 0 (not in a group) to 7.
pub(super) const MAX_LEVEL: u8 = 7;

/// Columns of a worksheet (XFD).
const MAX_COL: usize = 16_384;

/// The outline state of one row as the file stores it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RowOutline {
    pub(super) level: u8,
    pub(super) hidden: bool,
    pub(super) collapsed: bool,
}

fn flag(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true"))
}

/// Every `<row>` of the sheet keyed by its one-based number, with its outline state and byte range.
fn row_states(bytes: &[u8]) -> DltResult<BTreeMap<i32, (RowOutline, Range<usize>)>> {
    let doc = sheet::document(bytes)?;
    let data = sheet::child(doc.root_element(), "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let mut rows = BTreeMap::new();
    for n in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let index: i32 = n.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
        let level: u8 = n.attribute("outlineLevel").map_or(Ok(0), str::parse).map_err(invalid)?;
        let state = RowOutline { level, hidden: flag(n.attribute("hidden")), collapsed: flag(n.attribute("collapsed")) };
        rows.insert(index, (state, n.range()));
    }
    Ok(rows)
}

fn set_or_remove(text: &[u8], name: &str, value: Option<String>) -> DltResult<Vec<u8>> {
    let whole = 0..text.len();
    match value {
        Some(value) => xml::apply(text, vec![xml::set_attribute(text, &whole, name, &value)?]),
        None => match crate::filter::remove_attribute(text, &whole, name)? {
            Some(splice) => xml::apply(text, vec![splice]),
            None => Ok(text.to_vec()),
        },
    }
}

/// The start of a row element with the outline attributes set to `state`; attributes at their default are removed.
fn outline_attributes(original: &[u8], state: RowOutline) -> DltResult<Vec<u8>> {
    let text = set_or_remove(original, "outlineLevel", (state.level > 0).then(|| state.level.to_string()))?;
    let text = set_or_remove(&text, "hidden", state.hidden.then(|| "1".to_owned()))?;
    set_or_remove(&text, "collapsed", state.collapsed.then(|| "1".to_owned()))
}

fn new_row_xml(row: i32, state: RowOutline) -> String {
    let mut attributes = format!(r#" xmlns="{NS}" r="{row}""#);
    if state.level > 0 {
        attributes.push_str(&format!(r#" outlineLevel="{}""#, state.level));
    }
    if state.hidden {
        attributes.push_str(r#" hidden="1""#);
    }
    if state.collapsed {
        attributes.push_str(r#" collapsed="1""#);
    }
    format!("<row{attributes}/>")
}

/// Writes the states of the rows in `changes` in one pass. A row that is not in the file yet is created when it gets a
/// non-default state; the rows that stay at their default are not touched.
pub(super) fn set_row_states(pkg: &mut Package, part: &str, changes: &BTreeMap<i32, RowOutline>) -> DltResult<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let bytes = pkg.part(part)?.to_vec();
    let rows = row_states(&bytes)?;
    let data_range = {
        let doc = sheet::document(&bytes)?;
        sheet::child(doc.root_element(), "sheetData").ok_or_else(|| invalid("missing sheetData"))?.range()
    };
    let default = RowOutline::default();
    let mut splices = Vec::new();
    let mut tail = String::new();
    for (&row, &state) in changes {
        match rows.get(&row) {
            Some((_, range)) => {
                let original = &bytes[range.clone()];
                let updated = outline_attributes(original, state)?;
                if updated != original {
                    splices.push(Splice { range: range.clone(), replacement: updated });
                }
            }
            None if state == default => {}
            None => match rows.range(row + 1..).next() {
                Some((_, (_, successor))) => splices.push(xml::insert_child(&bytes, &data_range, Some(successor.start), &new_row_xml(row, state))?),
                None => tail.push_str(&new_row_xml(row, state)),
            },
        }
    }
    if !tail.is_empty() {
        splices.push(xml::insert_child(&bytes, &data_range, None, &tail)?);
    }
    pkg.set_part(part, xml::apply_checked(&bytes, splices)?)
}

/// Sets, or with `None` removes, the outline level of one row. `row` is one-based. A row that does not exist yet is created.
pub(super) fn set_row_level(pkg: &mut Package, part: &str, row: i32, level: Option<u8>) -> DltResult<()> {
    let current = {
        let bytes = pkg.part(part)?;
        row_states(bytes)?.get(&row).map_or(RowOutline::default(), |(state, _)| *state)
    };
    let next = RowOutline { level: level.unwrap_or(0), ..current };
    let changes = BTreeMap::from([(row, next)]);
    set_row_states(pkg, part, &changes)
}

/// Records the deepest outline level of rows (`outlineLevelRow`) or columns (`outlineLevelCol`) in `sheetFormatPr`; zero removes it.
pub(super) fn set_format_level(pkg: &mut Package, part: &str, attribute: &str, level: u8) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let format = sheet::child(doc.root_element(), "sheetFormatPr").ok_or_else(|| invalid("missing sheetFormatPr"))?;
    let range = format.range();
    let original = &bytes[range.clone()];
    let splice = if level == 0 {
        match crate::filter::remove_attribute(&bytes, &range, attribute)? {
            Some(splice) => splice,
            None => return Ok(()),
        }
    } else {
        Splice { range, replacement: xml::apply(original, vec![xml::set_attribute(original, &(0..original.len()), attribute, &level.to_string())?])? }
    };
    pkg.set_part(part, xml::apply_checked(&bytes, vec![splice])?)
}

/// Records the deepest row outline level in `sheetFormatPr`; zero removes the attribute.
pub(super) fn set_deepest_row_level(pkg: &mut Package, part: &str, level: u8) -> DltResult<()> {
    set_format_level(pkg, part, "outlineLevelRow", level)
}

/// Data > Group (`ungroup` false) and Data > Ungroup (`ungroup` true) for the rows `first..=last`: each row gets one level more
/// or one less. The group of a row that goes past seven levels is refused before any row changes.
pub(super) fn change_rows(pkg: &mut Package, part: &str, first: i32, last: i32, ungroup: bool) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let rows = row_states(&bytes)?;
    let mut changes = BTreeMap::new();
    for row in first..=last {
        let mut state = rows.get(&row).map_or(RowOutline::default(), |(state, _)| *state);
        if ungroup {
            if state.level == 1 {
                state.hidden = false;
                state.collapsed = false;
            }
            state.level = state.level.saturating_sub(1);
        } else {
            if state.level >= MAX_LEVEL {
                return Err(invalid("a row can have at most 7 outline levels"));
            }
            state.level += 1;
        }
        changes.insert(row, state);
    }
    let deepest = rows
        .iter()
        .filter(|(row, _)| !changes.contains_key(row))
        .map(|(_, (state, _))| state.level)
        .chain(changes.values().map(|state| state.level))
        .max()
        .unwrap_or(0);
    set_row_states(pkg, part, &changes)?;
    set_deepest_row_level(pkg, part, deepest)
}

/// Data > Outline > Show levels (row levels 1 to 8): rows deeper than `level` are hidden, and the summary row after a hidden
/// group is collapsed.
pub(super) fn show_row_levels(pkg: &mut Package, part: &str, level: u8) -> DltResult<()> {
    if !(1..=MAX_LEVEL + 1).contains(&level) {
        return Err(invalid("show levels is 1 to 8"));
    }
    let bytes = pkg.part(part)?.to_vec();
    let rows = row_states(&bytes)?;
    let current = |row: i32| rows.get(&row).map_or(RowOutline::default(), |(state, _)| *state);
    let hidden_group = |row: i32| current(row).level > 0 && current(row).level >= level;
    // Rows whose collapsed flag can change: every row in the file, and the row after each hidden group row.
    let mut judged: BTreeSet<i32> = rows.keys().copied().collect();
    for (&row, (state, _)) in &rows {
        if state.level > 0 && state.level >= level {
            judged.insert(row + 1);
        }
    }
    let mut changes = BTreeMap::new();
    for row in judged {
        let mut next = current(row);
        if next.level > 0 {
            next.hidden = next.level >= level;
        }
        next.collapsed = hidden_group(row - 1) && next.level == 0;
        if next != current(row) {
            changes.insert(row, next);
        }
    }
    set_row_states(pkg, part, &changes)
}

/// The attributes of one `<col>` record (`min` and `max` are kept apart), by name.
type ColAttrs = BTreeMap<String, String>;
type Columns = Vec<Option<ColAttrs>>;

/// Excel's default column width in a file made with the default font.
const DEFAULT_WIDTH: &str = "8.6640625";

/// The columns of a sheet: `cols[c]` (one-based, index 0 unused) holds the attributes of the record that covers column `c`.
fn read_cols(bytes: &[u8]) -> DltResult<(Columns, Option<Range<usize>>)> {
    let doc = sheet::document(bytes)?;
    let mut cols: Columns = vec![None; MAX_COL + 1];
    let Some(element) = sheet::child(doc.root_element(), "cols") else { return Ok((cols, None)) };
    for col in element.children().filter(|n| n.has_tag_name((NS, "col"))) {
        let min: usize = col.attribute("min").ok_or_else(|| invalid("missing col min"))?.parse().map_err(invalid)?;
        let max: usize = col.attribute("max").ok_or_else(|| invalid("missing col max"))?.parse().map_err(invalid)?;
        let attrs: ColAttrs = col.attributes().filter(|a| !matches!(a.name(), "min" | "max")).map(|a| (a.name().to_owned(), a.value().to_owned())).collect();
        for slot in cols.iter_mut().take(max.min(MAX_COL) + 1).skip(min.max(1)) {
            *slot = Some(attrs.clone());
        }
    }
    Ok((cols, Some(element.range())))
}

fn level_of(attrs: &ColAttrs) -> u8 {
    attrs.get("outlineLevel").and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn set_level(attrs: &mut ColAttrs, level: u8) {
    if level == 0 {
        attrs.remove("outlineLevel");
    } else {
        attrs.insert("outlineLevel".to_owned(), level.to_string());
    }
}

/// Hides a column the way Excel stores it: width 0, `hidden`, and a custom width.
fn hide_column(attrs: &mut ColAttrs) {
    attrs.insert("width".to_owned(), "0".to_owned());
    attrs.insert("hidden".to_owned(), "1".to_owned());
    attrs.insert("customWidth".to_owned(), "1".to_owned());
}

/// Shows a hidden column again at the default width (Excel keeps no width of a hidden column in the file).
fn show_column(attrs: &mut ColAttrs) {
    attrs.remove("hidden");
    if attrs.get("width").map(String::as_str) == Some("0") {
        attrs.insert("width".to_owned(), DEFAULT_WIDTH.to_owned());
    }
}

fn record_or_default(slot: &mut Option<ColAttrs>) -> &mut ColAttrs {
    slot.get_or_insert_with(|| BTreeMap::from([("width".to_owned(), DEFAULT_WIDTH.to_owned())]))
}

/// The summary column of a hidden group carries `collapsed`: a column of level 0 right after a hidden detail column.
fn recompute_collapsed(cols: &mut [Option<ColAttrs>]) {
    for column in 1..=MAX_COL {
        let after_hidden = column > 1 && cols[column - 1].as_ref().is_some_and(|a| level_of(a) > 0 && flag(a.get("hidden").map(String::as_str)));
        let is_summary = after_hidden && cols[column].as_ref().map_or(0, level_of) == 0;
        let collapsed_now = cols[column].as_ref().is_some_and(|a| flag(a.get("collapsed").map(String::as_str)));
        if is_summary && !collapsed_now {
            record_or_default(&mut cols[column]).insert("collapsed".to_owned(), "1".to_owned());
        } else if !is_summary && collapsed_now {
            if let Some(attrs) = cols[column].as_mut() {
                attrs.remove("collapsed");
            }
        }
    }
}

/// The `<cols>` element for `cols`: consecutive columns with the same attributes share a record, in Excel's attribute order.
/// A record that holds only the default width is left out, as Excel does.
fn write_cols(cols: &[Option<ColAttrs>]) -> DltResult<String> {
    const ORDER: [&str; 7] = ["width", "style", "hidden", "bestFit", "customWidth", "outlineLevel", "collapsed"];
    let default_only = BTreeMap::from([("width".to_owned(), DEFAULT_WIDTH.to_owned())]);
    let mut text = String::new();
    let mut column = 1;
    while column <= MAX_COL {
        let Some(attrs) = cols[column].as_ref().filter(|a| **a != default_only) else {
            column += 1;
            continue;
        };
        let mut end = column;
        while end < MAX_COL && cols[end + 1].as_ref() == Some(attrs) {
            end += 1;
        }
        text.push_str(&format!(r#"<col min="{column}" max="{end}""#));
        for name in ORDER.iter().copied().chain(attrs.keys().map(String::as_str).filter(|name| !ORDER.contains(name))) {
            if let Some(value) = attrs.get(name) {
                text.push_str(&format!(r#" {name}="{}""#, xml::escape_attr(value)?));
            }
        }
        text.push_str("/>");
        column = end + 1;
    }
    Ok(if text.is_empty() { String::new() } else { format!("<cols>{text}</cols>") })
}

/// Writes the `<cols>` element back: replaced, removed when empty, or inserted before `sheetData`.
fn store_cols(pkg: &mut Package, part: &str, bytes: &[u8], existing: Option<Range<usize>>, cols: &[Option<ColAttrs>]) -> DltResult<()> {
    let text = write_cols(cols)?;
    let splice = match (existing, text.is_empty()) {
        (Some(range), true) => xml::remove_element(&range),
        (Some(range), false) => Splice { range, replacement: text.into_bytes() },
        (None, true) => return Ok(()),
        (None, false) => {
            let doc = sheet::document(bytes)?;
            let root = doc.root_element();
            let data = sheet::child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
            xml::insert_child(bytes, &root.range(), Some(data.range().start), &text)?
        }
    };
    pkg.set_part(part, xml::apply_checked(bytes, vec![splice])?)
}

/// Data > Group (`ungroup` false) and Data > Ungroup (`ungroup` true) for the columns `first..=last`.
pub(super) fn change_columns(pkg: &mut Package, part: &str, first: i32, last: i32, ungroup: bool) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let (mut cols, existing) = read_cols(&bytes)?;
    let start = usize::try_from(first.max(1)).map_err(invalid)?;
    let end = usize::try_from(last.min(MAX_COL as i32)).map_err(invalid)?;
    if !ungroup && (start..=end).any(|c| cols[c].as_ref().map_or(0, level_of) >= MAX_LEVEL) {
        return Err(invalid("a column can have at most 7 outline levels"));
    }
    for column in cols.iter_mut().take(end + 1).skip(start) {
        if ungroup {
            if let Some(attrs) = column.as_mut() {
                let level = level_of(attrs);
                set_level(attrs, level.saturating_sub(1));
                if level == 1 {
                    show_column(attrs);
                }
            }
        } else {
            let attrs = record_or_default(column);
            let level = level_of(attrs);
            set_level(attrs, level + 1);
        }
    }
    recompute_collapsed(&mut cols);
    let deepest = cols.iter().flatten().map(level_of).max().unwrap_or(0);
    store_cols(pkg, part, &bytes, existing, &cols)?;
    set_format_level(pkg, part, "outlineLevelCol", deepest)
}

/// Data > Outline > Show levels for columns: columns deeper than `level` are hidden and their summary column is collapsed.
pub(super) fn show_column_levels(pkg: &mut Package, part: &str, level: u8) -> DltResult<()> {
    if !(1..=MAX_LEVEL + 1).contains(&level) {
        return Err(invalid("show levels is 1 to 8"));
    }
    let bytes = pkg.part(part)?.to_vec();
    let (mut cols, existing) = read_cols(&bytes)?;
    for attrs in cols.iter_mut().flatten() {
        let current = level_of(attrs);
        if current > 0 {
            if current >= level {
                hide_column(attrs);
            } else {
                show_column(attrs);
            }
        }
    }
    recompute_collapsed(&mut cols);
    store_cols(pkg, part, &bytes, existing, &cols)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet_xml(rows: &str) -> Vec<u8> {
        format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="{NS}"><sheetFormatPr defaultRowHeight="17"/><sheetData>{rows}</sheetData></worksheet>"#).into_bytes()
    }

    #[test]
    fn row_attribute_edits_keep_other_attributes_and_drop_defaults() {
        let original = br#"<row r="3" spans="1:2" ht="20" customHeight="1" outlineLevel="2" hidden="1"><c r="A3"/></row>"#;
        let updated = outline_attributes(original, RowOutline { level: 1, hidden: false, collapsed: true }).unwrap();
        let text = String::from_utf8(updated).unwrap();
        assert!(text.contains(r#"outlineLevel="1""#), "{text}");
        assert!(text.contains(r#"collapsed="1""#), "{text}");
        assert!(!text.contains("hidden="), "{text}");
        assert!(text.contains(r#"ht="20""#) && text.contains("<c r=\"A3\"/>"), "{text}");
    }

    #[test]
    fn new_rows_are_created_in_order_with_their_state() {
        let bytes = sheet_xml(r#"<row r="1"/><row r="5"/>"#);
        let mut pkg = package_with_sheet(&bytes);
        let changes = BTreeMap::from([(3, RowOutline { level: 1, hidden: false, collapsed: false }), (7, RowOutline { level: 1, hidden: true, collapsed: false })]);
        set_row_states(&mut pkg, "xl/worksheets/sheet1.xml", &changes).unwrap();
        let xml = String::from_utf8(pkg.part("xl/worksheets/sheet1.xml").unwrap().to_vec()).unwrap();
        let order: Vec<usize> = [r#"r="1""#, r#"r="3""#, r#"r="5""#, r#"r="7""#].iter().map(|needle| xml.find(needle).unwrap()).collect();
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{xml}");
        assert!(xml.contains(r#"<row xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" r="7" outlineLevel="1" hidden="1"/>"#), "{xml}");
    }

    /// Rows that carry an outline level, a hidden flag or a collapsed flag: (level, hidden, collapsed).
    fn outlined_rows(pkg: &Package) -> BTreeMap<i32, (u8, bool, bool)> {
        let bytes = pkg.part("xl/worksheets/sheet1.xml").unwrap();
        let doc = sheet::document(bytes).unwrap();
        doc.root_element()
            .descendants()
            .filter(|n| n.has_tag_name((NS, "row")))
            .map(|n| {
                let row: i32 = n.attribute("r").unwrap().parse().unwrap();
                let level: u8 = n.attribute("outlineLevel").map_or(0, |v| v.parse().unwrap());
                (row, (level, flag(n.attribute("hidden")), flag(n.attribute("collapsed"))))
            })
            .filter(|(_, (level, hidden, collapsed))| *level > 0 || *hidden || *collapsed)
            .collect()
    }

    fn six_rows() -> Package {
        package_with_sheet(&sheet_xml(&(1..=6).map(|r| format!(r#"<row r="{r}"/>"#)).collect::<String>()))
    }

    fn outline_row_depth(pkg: &Package) -> String {
        let xml = String::from_utf8(pkg.part("xl/worksheets/sheet1.xml").unwrap().to_vec()).unwrap();
        xml.split("outlineLevelRow=\"").nth(1).and_then(|rest| rest.split('"').next()).unwrap_or("none").to_owned()
    }

    #[test]
    fn grouping_a_second_time_nests_the_group_and_ungrouping_removes_one_level() {
        let mut pkg = six_rows();
        change_rows(&mut pkg, PART, 2, 3, false).unwrap();
        change_rows(&mut pkg, PART, 2, 5, false).unwrap();
        assert_eq!(outlined_rows(&pkg), BTreeMap::from([(2, (2, false, false)), (3, (2, false, false)), (4, (1, false, false)), (5, (1, false, false))]));
        assert_eq!(outline_row_depth(&pkg), "2");
        change_rows(&mut pkg, PART, 2, 5, true).unwrap();
        assert_eq!(outlined_rows(&pkg), BTreeMap::from([(2, (1, false, false)), (3, (1, false, false))]));
        assert_eq!(outline_row_depth(&pkg), "1");
    }

    #[test]
    fn ungrouping_a_single_level_group_clears_the_outline_and_its_depth() {
        let mut pkg = six_rows();
        change_rows(&mut pkg, PART, 2, 3, false).unwrap();
        change_rows(&mut pkg, PART, 2, 3, true).unwrap();
        assert!(outlined_rows(&pkg).is_empty());
        assert_eq!(outline_row_depth(&pkg), "none");
    }

    #[test]
    fn show_level_one_hides_the_detail_rows_and_collapses_their_summary_rows() {
        let mut pkg = six_rows();
        change_rows(&mut pkg, PART, 2, 3, false).unwrap();
        change_rows(&mut pkg, PART, 5, 6, false).unwrap();
        show_row_levels(&mut pkg, PART, 1).unwrap();
        assert_eq!(
            outlined_rows(&pkg),
            BTreeMap::from([(2, (1, true, false)), (3, (1, true, false)), (4, (0, false, true)), (5, (1, true, false)), (6, (1, true, false)), (7, (0, false, true))])
        );
    }

    #[test]
    fn show_level_two_after_one_shows_the_groups_again() {
        let mut pkg = six_rows();
        change_rows(&mut pkg, PART, 2, 3, false).unwrap();
        change_rows(&mut pkg, PART, 5, 6, false).unwrap();
        show_row_levels(&mut pkg, PART, 1).unwrap();
        show_row_levels(&mut pkg, PART, 2).unwrap();
        assert_eq!(outlined_rows(&pkg), BTreeMap::from([(2, (1, false, false)), (3, (1, false, false)), (5, (1, false, false)), (6, (1, false, false))]));
    }

    #[test]
    fn grouping_past_seven_levels_is_refused_and_changes_nothing() {
        let mut pkg = six_rows();
        for _ in 0..7 {
            change_rows(&mut pkg, PART, 2, 2, false).unwrap();
        }
        let before = pkg.part("xl/worksheets/sheet1.xml").unwrap().to_vec();
        assert!(change_rows(&mut pkg, PART, 1, 2, false).is_err());
        assert_eq!(pkg.part("xl/worksheets/sheet1.xml").unwrap(), before.as_slice());
    }

    const PART: &str = "xl/worksheets/sheet1.xml";

    /// Columns with a record: (level, hidden, collapsed, width).
    fn outlined_columns(pkg: &Package) -> BTreeMap<usize, (u8, bool, bool, String)> {
        let (cols, _) = read_cols(pkg.part(PART).unwrap()).unwrap();
        cols.iter()
            .enumerate()
            .filter_map(|(column, attrs)| {
                attrs.as_ref().map(|a| {
                    (column, (level_of(a), flag(a.get("hidden").map(String::as_str)), flag(a.get("collapsed").map(String::as_str)), a.get("width").cloned().unwrap_or_default()))
                })
            })
            .collect()
    }

    fn cols_xml(pkg: &Package) -> String {
        let xml = String::from_utf8(pkg.part(PART).unwrap().to_vec()).unwrap();
        xml.split("<cols>").nth(1).and_then(|rest| rest.split("</cols>").next()).map(|body| format!("<cols>{body}</cols>")).unwrap_or_default()
    }

    #[test]
    fn grouping_columns_writes_a_record_at_the_default_width_and_the_depth() {
        let mut pkg = package_with_sheet(&sheet_xml(""));
        change_columns(&mut pkg, PART, 2, 3, false).unwrap();
        assert_eq!(outlined_columns(&pkg), BTreeMap::from([(2, (1, false, false, DEFAULT_WIDTH.to_owned())), (3, (1, false, false, DEFAULT_WIDTH.to_owned()))]));
        assert_eq!(cols_xml(&pkg), format!(r#"<cols><col min="2" max="3" width="{DEFAULT_WIDTH}" outlineLevel="1"/></cols>"#));
        let xml = String::from_utf8(pkg.part(PART).unwrap().to_vec()).unwrap();
        assert!(xml.contains(r#"outlineLevelCol="1""#), "{xml}");
    }

    #[test]
    fn show_level_one_hides_grouped_columns_and_collapses_the_column_after_them() {
        let mut pkg = package_with_sheet(&sheet_xml(""));
        change_columns(&mut pkg, PART, 2, 3, false).unwrap();
        change_columns(&mut pkg, PART, 2, 4, false).unwrap();
        change_columns(&mut pkg, PART, 2, 3, false).unwrap();
        show_column_levels(&mut pkg, PART, 1).unwrap();
        assert_eq!(
            outlined_columns(&pkg),
            BTreeMap::from([
                (2, (3, true, false, "0".to_owned())),
                (3, (3, true, false, "0".to_owned())),
                (4, (1, true, false, "0".to_owned())),
                (5, (0, false, true, DEFAULT_WIDTH.to_owned())),
            ])
        );
    }

    #[test]
    fn ungrouping_after_showing_keeps_the_hidden_columns_and_collapses_the_next_one() {
        let mut pkg = package_with_sheet(&sheet_xml(""));
        change_columns(&mut pkg, PART, 2, 3, false).unwrap();
        change_columns(&mut pkg, PART, 2, 4, false).unwrap();
        change_columns(&mut pkg, PART, 2, 3, false).unwrap();
        show_column_levels(&mut pkg, PART, 1).unwrap();
        show_column_levels(&mut pkg, PART, 2).unwrap();
        change_columns(&mut pkg, PART, 2, 4, true).unwrap();
        assert_eq!(
            cols_xml(&pkg),
            format!(r#"<cols><col min="2" max="3" width="0" hidden="1" customWidth="1" outlineLevel="2"/><col min="4" max="4" width="{DEFAULT_WIDTH}" customWidth="1" collapsed="1"/></cols>"#)
        );
        let xml = String::from_utf8(pkg.part(PART).unwrap().to_vec()).unwrap();
        assert!(xml.contains(r#"outlineLevelCol="2""#), "{xml}");
    }

    fn package_with_sheet(bytes: &[u8]) -> Package {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        pkg.set_part("xl/worksheets/sheet1.xml", bytes.to_vec()).unwrap();
        pkg
    }
}
