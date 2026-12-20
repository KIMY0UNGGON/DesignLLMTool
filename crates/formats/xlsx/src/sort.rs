//! Sorting and duplicate removal (Excel 16, Data tab). Rows of a range move inside the range: cells outside it do not move.
//! A formula that moves with its row has its relative references shifted by the row offset, as Excel does.
use super::*;
use designllm_package::xml::{self, Splice};
use ironcalc::base::cell::CellValue;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// One sort key: an absolute sheet column, its direction, an optional custom order (matched without case), and for a colour
/// key the colour that sorts first (`None` sorts the cells with no colour first).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SortKey {
    pub column: i32,
    pub descending: bool,
    pub custom: Option<Vec<String>>,
    pub colour: Option<ColourSort>,
}

/// A colour key compares the fill or the font colour of each cell (Excel's Sort On: Cell Color, Font Color).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ColourSort {
    Fill(Option<String>),
    Font(Option<String>),
}

/// The colour a sort key compares, in the form `Colours::colour` writes it: `rgb:AARRGGBB`, `theme:N:TINT` or `indexed:N`.
/// An unset colour sorts the cells with no colour first. A values key takes no colour.
pub(super) fn colour_sort(key: &designllm_contracts::SortKeySpec) -> DltResult<Option<ColourSort>> {
    let colour = match key.colour.as_deref() {
        None => None,
        Some(value) if value.strip_prefix("rgb:").is_some_and(|hex| hex.len() == 8 && hex.chars().all(|c| c.is_ascii_hexdigit())) => {
            Some(format!("rgb:{}", value[4..].to_uppercase()))
        }
        Some(value) if value.strip_prefix("indexed:").is_some_and(|n| n.parse::<u32>().is_ok()) => Some(value.to_owned()),
        Some(value)
            if value
                .strip_prefix("theme:")
                .and_then(|rest| rest.split_once(':'))
                .is_some_and(|(n, t)| n.parse::<u32>().is_ok() && t.parse::<f64>().is_ok()) =>
        {
            Some(value.to_owned())
        }
        Some(_) => return Err(invalid("a sort colour is rgb:AARRGGBB, theme:N:TINT or indexed:N")),
    };
    match key.on {
        designllm_contracts::SortOn::Values if key.colour.is_some() => Err(invalid("a values key takes no colour")),
        designllm_contracts::SortOn::Values => Ok(None),
        designllm_contracts::SortOn::CellColor => Ok(Some(ColourSort::Fill(colour))),
        designllm_contracts::SortOn::FontColor => Ok(Some(ColourSort::Font(colour))),
    }
}

/// How a range is laid out for a permutation: the merge band height (1 without merges) and whether merges exist.
#[derive(Clone, Copy)]
struct Layout {
    band: i32,
    merged: bool,
}

/// Excel sorts a range with merged cells only when its merges cut it into identical bands of rows: one merge per band,
/// each spanning every column of the range. Returns the band height. A merge that crosses the range, differs in size,
/// or leaves a row without a merge is refused.
fn merge_band(merges: &[((i32, i32), (i32, i32))], top: i32, left: i32, bottom: i32, right: i32) -> DltResult<i32> {
    let refused = || DltError::unsupported("sorting a range with merged cells needs merges of one size, one per band of rows, each spanning every column of the range");
    let height = merges[0].1.0 - merges[0].0.0 + 1;
    let bands = (bottom - top + 1) / height;
    if (bottom - top + 1) % height != 0 || merges.len() as i32 != bands { return Err(refused()); }
    for &((r1, c1), (r2, c2)) in merges {
        let inside = r1 >= top && r2 <= bottom && c1 >= left && c2 <= right;
        if !inside || r2 - r1 + 1 != height || c1 != left || c2 != right || (r1 - top) % height != 0 { return Err(refused()); }
    }
    Ok(height)
}

/// Refuses sheets and ranges that a permutation cannot keep valid, and reads the merge layout of the range.
fn guard(pkg: &Package, part: &str, range: ((i32, i32), (i32, i32))) -> DltResult<Layout> {
    let ((top, left), (bottom, right)) = range;
    let doc = sheet::document(pkg.part(part)?)?;
    let root = doc.root_element();
    if sheet::child(root, "sheetProtection").is_some()
        && (!crate::protect::allows(root, "sort") || !crate::protect::range_is_unlocked(pkg, part, range)?) {
        return Err(DltError::unsupported("sorting a protected worksheet requires unlocked cells and sort permission"));
    }
    // These features attach information to cell addresses rather than the cell XML.
    if root.descendants().any(|n| n.is_element() && matches!(n.tag_name().name(), "hyperlink" | "conditionalFormatting" | "tablePart")) {
        return Err(DltError::unsupported("sorting sheets with merged cells or address-bound metadata is not supported"));
    }
    crate::metadata_guard::disjoint(pkg, part, &[range], false)?;
    let mut merges = Vec::new();
    for merge in root.descendants().filter(|n| n.has_tag_name((NS, "mergeCell"))) {
        let bounds = sheet::bounds(merge.attribute("ref").ok_or_else(|| invalid("missing merge ref"))?)?;
        let ((r1, c1), (r2, c2)) = bounds;
        if r1 <= bottom && r2 >= top && c1 <= right && c2 >= left { merges.push(bounds); }
    }
    let merged = !merges.is_empty();
    // With merges, each unit of the sort is one band of rows (Excel); without merges a unit is one row.
    let band = if merged { merge_band(&merges, top, left, bottom, right)? } else { 1 };
    Ok(Layout { band, merged })
}

/// Text collation: letters compare without case; with `match_case`, a lower-case letter sorts before the same upper-case one.
fn collation(text: &str, match_case: bool) -> Vec<(char, u8)> {
    text.chars()
        .map(|c| {
            let lower = c.to_lowercase().next().unwrap_or(c);
            (lower, u8::from(match_case && lower != c))
        })
        .collect()
}

/// Excel's order for values of one key: numbers, then text, then logical values; blanks are not compared (see `compare`).
fn plain(a: &CellValue, b: &CellValue, match_case: bool) -> Ordering {
    let rank = |v: &CellValue| match v {
        CellValue::Number(_) => 0,
        CellValue::String(_) => 1,
        CellValue::Boolean(_) => 2,
        CellValue::None => 3,
    };
    rank(a).cmp(&rank(b)).then_with(|| match (a, b) {
        (CellValue::Number(a), CellValue::Number(b)) => a.partial_cmp(b).unwrap_or(Ordering::Equal),
        (CellValue::String(a), CellValue::String(b)) => collation(a, match_case).cmp(&collation(b, match_case)),
        (CellValue::Boolean(a), CellValue::Boolean(b)) => a.cmp(b),
        _ => Ordering::Equal,
    })
}

/// Position of a text value in a custom order list (case-insensitive); anything else sorts after the list.
fn custom_rank(value: &CellValue, list: &[String]) -> usize {
    match value {
        CellValue::String(text) => list.iter().position(|item| item.to_lowercase() == text.to_lowercase()).unwrap_or(list.len()),
        _ => list.len(),
    }
}

/// Orders two values for one key. Blanks come last in both directions, as in Excel; descending reverses the rest.
fn compare(a: &CellValue, b: &CellValue, key: &SortKey, match_case: bool) -> Ordering {
    match (a, b) {
        (CellValue::None, CellValue::None) => return Ordering::Equal,
        (CellValue::None, _) => return Ordering::Greater,
        (_, CellValue::None) => return Ordering::Less,
        _ => {}
    }
    let order = match &key.custom {
        Some(list) => custom_rank(a, list).cmp(&custom_rank(b, list)).then_with(|| plain(a, b, match_case)),
        None => plain(a, b, match_case),
    };
    if key.descending { order.reverse() } else { order }
}

/// Moves the rows of `range` into `order`: each entry is the first source row (or merged band) of a unit, placed from the top
/// in list order. Rows of the range that are not listed end up empty. Cells outside the range never move.
fn permute(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32)), band: i32, order: &[i32]) -> DltResult<()> {
    let ((top, left), (bottom, right)) = range;
    let bytes = pkg.part(part)?;
    let doc = sheet::document(bytes)?;
    let root = doc.root_element();
    let destinations: BTreeMap<i32, i32> = order.iter().enumerate().flat_map(|(i, row)| (0..band).map(move |k| (*row + k, top + i as i32 * band + k))).collect();
    let data = sheet::child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let mut row_nodes = BTreeMap::new();
    for row in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let index: i32 = row.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
        if row_nodes.insert(index, row).is_some() { return Err(invalid("duplicate worksheet row")); }
    }
    let mut cells: BTreeMap<i32, Vec<(i32, Vec<u8>)>> = BTreeMap::new();
    for cell in data.children().filter(|n| n.has_tag_name((NS, "row"))).flat_map(|row| row.children().filter(|n| n.has_tag_name((NS, "c")))) {
        let address = cell.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?;
        let (row, col) = sheet::coordinate(address)?;
        let parent_row: i32 = cell.parent().and_then(|n| n.attribute("r")).ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
        if row != parent_row { return Err(invalid("cell reference does not match its row")); }
        if !(top..=bottom).contains(&row) || !(left..=right).contains(&col) { continue; }
        if cell.attribute("cm").is_some() || cell.attribute("vm").is_some() {
            return Err(DltError::unsupported("sorting cells with metadata is not supported"));
        }
        // Rows that are dropped (duplicates) keep no cells; their cells are cleared below.
        let Some(&destination) = destinations.get(&row) else { continue };
        let mut raw = bytes[cell.range()].to_vec();
        if let Some(formula) = sheet::child(cell, "f") {
            if formula.attributes().len() != 0 { return Err(DltError::unsupported("sorting shared or array formulas is not supported")); }
            let translated = refshift::translate(formula.text().unwrap_or(""), i64::from(destination - row), 0)?;
            let span = formula.range().start - cell.range().start..formula.range().end - cell.range().start;
            let content = xml::content_range(&raw, &span)?.ok_or_else(|| invalid("empty formula"))?;
            raw = xml::apply(&raw, vec![Splice { range: content, replacement: xml::escape_text(&translated)?.into_bytes() }])?;
        }
        if cell.attribute("s").is_none() {
            let source_style = crate::protect::effective_style(root, row_nodes.get(&row).copied(), Some(cell), col)?;
            let destination_style = crate::protect::effective_style(root, row_nodes.get(&destination).copied(), None, col)?;
            if source_style != destination_style {
                let edit = xml::set_attribute(&raw, &(0..raw.len()), "s", &source_style.to_string())?;
                raw = xml::apply(&raw, vec![edit])?;
            }
        }
        cells.entry(row).or_default().push((col, raw));
    }
    let mut incoming: BTreeMap<i32, String> = BTreeMap::new();
    for (offset, &source) in order.iter().enumerate() {
        for k in 0..band {
            let destination = top + offset as i32 * band + k;
            let mut fragments = String::new();
            if let Some(source_cells) = cells.get(&(source + k)) {
                for (col, cell) in source_cells {
                    let address = format!("{}{destination}", number_to_column(*col).ok_or_else(|| invalid("invalid column"))?);
                    let updated = xml::apply(cell, vec![xml::set_attribute(cell, &(0..cell.len()), "r", &address)?])?;
                    fragments.push_str(std::str::from_utf8(&updated).map_err(invalid)?);
                }
            }
            if !fragments.is_empty() { incoming.insert(destination, fragments); }
        }
    }
    let mut edits = Vec::new();
    for (&index, row) in row_nodes.range(top..=bottom) {
        let mut before = None;
        for cell in row.children().filter(|n| n.is_element()) {
            if !cell.has_tag_name((NS, "c")) { before.get_or_insert(cell.range().start); continue; }
            let addr = cell.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?;
            let (_, col) = sheet::coordinate(addr)?;
            if (left..=right).contains(&col) {
                before.get_or_insert(cell.range().start);
                edits.push(xml::remove_element(&cell.range()));
            } else if col > right { before.get_or_insert(cell.range().start); }
        }
        if let Some(fragments) = incoming.remove(&index) {
            edits.push(xml::insert_child(bytes, &row.range(), before, &fragments)?);
        }
    }
    for (index, fragments) in incoming {
        let before = row_nodes.range(index..).next().map(|(_, row)| row.range().start);
        let fragment = format!("<row xmlns=\"{NS}\" r=\"{index}\">{fragments}</row>");
        edits.push(xml::insert_child(bytes, &data.range(), before, &fragment)?);
    }
    pkg.set_part(part, xml::apply_checked(bytes, edits)?)
}

/// Single-key sort (the Data tab's A to Z and Z to A buttons).
pub(super) fn apply(pkg: &mut Package, part: &str, sheet_index: usize, range: ((i32, i32), (i32, i32)), key: u32, descending: bool, header: bool) -> DltResult<()> {
    let column = i32::try_from(key).map_err(invalid)?;
    apply_keys(pkg, part, sheet_index, range, &[SortKey { column, descending, custom: None, colour: None }], header, false)
}

/// Multi-key sort (Excel's Sort dialog): rows are ordered by the first key, ties by the next key, and equal rows keep their order.
/// With `header`, the first row of the range stays in place.
pub(super) fn apply_keys(pkg: &mut Package, part: &str, sheet_index: usize, range: ((i32, i32), (i32, i32)), keys: &[SortKey], header: bool, match_case: bool) -> DltResult<()> {
    let ((top, left), (bottom, right)) = range;
    if keys.is_empty() { return Err(invalid("sort needs at least one key")); }
    if keys.iter().any(|key| !(left..=right).contains(&key.column)) { return Err(invalid("sort key must be a column within the range")); }
    let top = top + i32::from(header);
    if top > bottom { return Ok(()); }
    let range = ((top, left), (bottom, right));
    let layout = guard(pkg, part, range)?;
    let model = read_model(&pkg.encode()?)?;
    let colours = if keys.iter().any(|key| key.colour.is_some()) { Some(Colours::read(pkg, part)?) } else { None };
    let mut rows = Vec::new();
    for row in (top..=bottom).step_by(layout.band as usize) {
        let mut values = Vec::with_capacity(keys.len());
        for key in keys {
            // A merged band takes its key from the band's top-left cell, which holds the merged value.
            let column = if layout.merged { left } else { key.column };
            match (&key.colour, &colours) {
                (Some(sort), Some(table)) => {
                    let (cell, chosen) = match sort {
                        ColourSort::Fill(chosen) => (table.colour(row, column, true), chosen),
                        ColourSort::Font(chosen) => (table.colour(row, column, false), chosen),
                    };
                    values.push(CellValue::Number(colour_rank(cell, chosen.as_ref())));
                }
                _ => values.push(model.get_cell_value_by_index(sheet_index as u32, row, column).map_err(invalid)?),
            }
        }
        rows.push((row, values));
    }
    rows.sort_by(|a, b| {
        keys.iter().enumerate().map(|(k, key)| compare(&a.1[k], &b.1[k], key, match_case)).find(|order| !order.is_eq()).unwrap_or(Ordering::Equal)
    });
    let order: Vec<i32> = rows.into_iter().map(|(row, _)| row).collect();
    permute(pkg, part, range, layout.band, &order)
}

/// The rank of a cell for a colour key: the chosen colour ranks first and every other cell after it, so ascending puts the chosen
/// colour on top and descending on the bottom, with the other cells in their own order. Without a chosen colour, the cells with no
/// colour rank first.
fn colour_rank(cell: Option<String>, chosen: Option<&String>) -> f64 {
    match (chosen, cell) {
        (Some(wanted), Some(cell)) if &cell == wanted => 0.0,
        (Some(_), _) => 1.0,
        (None, None) => 0.0,
        (None, Some(_)) => 1.0,
    }
}

/// The fill and the font colour of the cells of a sheet, read once from the sheet and the styles. A colour is written as
/// `rgb:FFRRGGBB`, `theme:N:TINT` or `indexed:N`; a cell with no solid fill or no font colour has none.
struct Colours {
    cells: HashMap<(i32, i32), usize>,
    xfs: Vec<(usize, usize)>,
    fills: Vec<Option<String>>,
    fonts: Vec<Option<String>>,
}

impl Colours {
    fn read(pkg: &Package, part: &str) -> DltResult<Self> {
        let sheet_doc = sheet::document(pkg.part(part)?)?;
        let mut cells = HashMap::new();
        for cell in sheet_doc.root_element().descendants().filter(|n| n.has_tag_name((NS, "c"))) {
            if let (Some(address), Some(style)) = (cell.attribute("r"), cell.attribute("s")) {
                let ((row, col), _) = sheet::bounds(address)?;
                cells.insert((row, col), style.parse::<usize>().map_err(invalid)?);
            }
        }
        let styles_doc = sheet::document(pkg.part("xl/styles.xml")?)?;
        let root = styles_doc.root_element();
        let xfs = group_children(root, "cellXfs", "xf")
            .iter()
            .map(|xf| (xf.attribute("fillId").and_then(|v| v.parse().ok()).unwrap_or(0), xf.attribute("fontId").and_then(|v| v.parse().ok()).unwrap_or(0)))
            .collect();
        let fills = group_children(root, "fills", "fill")
            .iter()
            .map(|fill| {
                let pattern = fill.children().find(|n| n.has_tag_name((NS, "patternFill")) && n.attribute("patternType") == Some("solid"))?;
                colour_of(pattern.children().find(|n| n.has_tag_name((NS, "fgColor")))?)
            })
            .collect();
        let fonts = group_children(root, "fonts", "font")
            .iter()
            .map(|font| colour_of(font.children().find(|n| n.has_tag_name((NS, "color")))?))
            .collect();
        Ok(Self { cells, xfs, fills, fonts })
    }

    fn colour(&self, row: i32, col: i32, fill: bool) -> Option<String> {
        let (fill_id, font_id) = self.xfs.get(self.cells.get(&(row, col)).copied().unwrap_or(0)).copied().unwrap_or((0, 0));
        let table = if fill { &self.fills } else { &self.fonts };
        table.get(if fill { fill_id } else { font_id }).cloned().flatten()
    }
}

fn group_children<'a, 'b>(root: roxmltree::Node<'a, 'b>, group: &str, child: &str) -> Vec<roxmltree::Node<'a, 'b>> {
    root.children().find(|n| n.has_tag_name((NS, group))).map(|g| g.children().filter(|n| n.has_tag_name((NS, child))).collect()).unwrap_or_default()
}

fn colour_of(node: roxmltree::Node<'_, '_>) -> Option<String> {
    if let Some(rgb) = node.attribute("rgb") {
        return Some(format!("rgb:{}", rgb.to_uppercase()));
    }
    if let Some(theme) = node.attribute("theme") {
        return Some(format!("theme:{theme}:{}", node.attribute("tint").unwrap_or("0")));
    }
    node.attribute("indexed").map(|index| format!("indexed:{index}"))
}

/// Equality used by duplicate removal: text ignores case, numbers compare by value, blanks equal blanks.
#[derive(Clone, PartialEq, Eq, Hash)]
enum DuplicateKey {
    Blank,
    Number(u64),
    Text(String),
    Boolean(bool),
}

fn duplicate_key(value: &CellValue) -> DuplicateKey {
    match value {
        CellValue::None => DuplicateKey::Blank,
        // 0.0 and -0.0 are the same value.
        CellValue::Number(n) => DuplicateKey::Number(if *n == 0.0 { 0 } else { n.to_bits() }),
        CellValue::String(text) => DuplicateKey::Text(text.to_lowercase()),
        CellValue::Boolean(flag) => DuplicateKey::Boolean(*flag),
    }
}

/// Data > Remove Duplicates: the first row of each group of equal rows (compared on `columns`) stays; later copies are removed
/// and the kept rows move up. Returns the number of rows removed.
pub(super) fn remove_duplicates(pkg: &mut Package, part: &str, sheet_index: usize, range: ((i32, i32), (i32, i32)), columns: &[i32], header: bool) -> DltResult<usize> {
    let ((top, left), (bottom, right)) = range;
    if columns.is_empty() { return Err(invalid("choose at least one column to compare")); }
    if columns.iter().any(|column| !(left..=right).contains(column)) { return Err(invalid("duplicate column must be within the range")); }
    let top = top + i32::from(header);
    if top > bottom { return Ok(0); }
    let range = ((top, left), (bottom, right));
    let layout = guard(pkg, part, range)?;
    if layout.merged { return Err(DltError::unsupported("removing duplicates from a range with merged cells is not supported")); }
    let model = read_model(&pkg.encode()?)?;
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for row in top..=bottom {
        let mut key = Vec::with_capacity(columns.len());
        for column in columns {
            key.push(duplicate_key(&model.get_cell_value_by_index(sheet_index as u32, row, *column).map_err(invalid)?));
        }
        if seen.insert(key) { kept.push(row); }
    }
    let removed = (bottom - top + 1) as usize - kept.len();
    if removed > 0 { permute(pkg, part, range, 1, &kept)?; }
    Ok(removed)
}
