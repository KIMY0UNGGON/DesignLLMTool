//! Pivot computation (X5-F). Turns a source table and a `WorkbookPivotSpec` into the body that Excel 16 (Korean) shows for the
//! compact, outline and tabular forms, with subtotals, grand totals, percent displays and the `rowItems` / `colItems` records the
//! pivot table part stores. Pure functions over the source values; nothing here touches the package.
//!
//! The rules follow Excel output measured for 18 layouts (one source table, see the tests in `pivot_tests.rs`).
use designllm_contracts::{DltError, DltResult, WorkbookPivotFunction, WorkbookPivotLayout, WorkbookPivotShowAs, WorkbookPivotSpec};
use std::cmp::Ordering;

/// Caption of blank items (Excel's Korean text for empty cells).
pub(crate) const BLANK_LABEL: &str = "(빈 셀)";
/// Caption of the compact row header and of the compact column header.
pub(crate) const ROW_HEADER: &str = "행 레이블";
pub(crate) const COLUMN_HEADER: &str = "열 레이블";
/// Caption of the Values field in the outline and tabular forms (`dataCaption`).
pub(crate) const VALUES_CAPTION: &str = "값";
/// Prefix of a grand total column caption when several value fields are shown.
pub(crate) const GRAND_PREFIX: &str = "전체 ";
pub(crate) const GRAND_LABEL: &str = "총합계";
pub(crate) const SUBTOTAL_SUFFIX: &str = " 요약";

/// One cell value of the source or of a pivot item: the identity of an item.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Key {
    Blank,
    Number(f64),
    Text(String),
    Bool(bool),
}

impl Key {
    fn rank(&self) -> u8 {
        match self {
            Key::Number(_) => 0,
            Key::Text(_) => 1,
            Key::Bool(_) => 2,
            Key::Blank => 3,
        }
    }

    /// The text an item shows in the report.
    pub(crate) fn label(&self) -> String {
        match self {
            Key::Blank => BLANK_LABEL.into(),
            Key::Bool(true) => "TRUE".into(),
            Key::Bool(false) => "FALSE".into(),
            Key::Text(text) => text.clone(),
            Key::Number(n) => number_text(*n),
        }
    }
}

impl Eq for Key {}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Key {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Key::Number(a), Key::Number(b)) => a.total_cmp(b),
            (Key::Text(a), Key::Text(b)) => a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)),
            (Key::Bool(a), Key::Bool(b)) => a.cmp(b),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

/// A number as Excel's General format writes it in an item label.
pub(crate) fn number_text(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    let text = format!("{n:.15}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The source table: its field names (the header row) and the value of every data row.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Source {
    pub(crate) fields: Vec<String>,
    pub(crate) records: Vec<Vec<Key>>,
}

/// The displayed value of a body cell.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Out {
    Blank,
    Text(String),
    Number(f64),
}

/// One body cell: its value, its number format (value cells) and its indent level (labels of the compact form).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Cell {
    pub(crate) value: Out,
    pub(crate) number_format: Option<String>,
    pub(crate) indent: u32,
}

impl Cell {
    fn blank() -> Self {
        Cell { value: Out::Blank, number_format: None, indent: 0 }
    }
    fn text(text: impl Into<String>) -> Self {
        Cell { value: Out::Text(text.into()), number_format: None, indent: 0 }
    }
    /// An item label: numbers stay numbers, everything else is text.
    fn label(key: &Key) -> Self {
        match key {
            Key::Number(n) => Cell { value: Out::Number(*n), number_format: None, indent: 0 },
            other => Cell::text(other.label()),
        }
    }
}

/// A resolved value field (a `dataField`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ValueField {
    pub(crate) field: usize,
    pub(crate) function: WorkbookPivotFunction,
    pub(crate) name: String,
    pub(crate) number_format: Option<String>,
    pub(crate) show_as: WorkbookPivotShowAs,
}

/// The `Summarize by` caption of a function, as Excel 16 Korean writes it into a default data field name.
pub(crate) fn function_caption(function: WorkbookPivotFunction) -> &'static str {
    match function {
        WorkbookPivotFunction::Sum => "합계",
        WorkbookPivotFunction::Count => "개수",
        WorkbookPivotFunction::Average => "평균",
        WorkbookPivotFunction::Max => "최대",
        WorkbookPivotFunction::Min => "최소",
        WorkbookPivotFunction::Product => "곱",
        WorkbookPivotFunction::CountNums => "숫자 개수",
        WorkbookPivotFunction::StdDev => "표준 편차",
        WorkbookPivotFunction::StdDevP => "표준 편차(모집단)",
        WorkbookPivotFunction::Var => "분산",
        WorkbookPivotFunction::VarP => "분산(모집단)",
    }
}

/// The `subtotal` attribute of a `dataField` for a function (ST_DataConsolidateFunction). None = sum, the default.
pub(crate) fn subtotal_name(function: WorkbookPivotFunction) -> Option<&'static str> {
    match function {
        WorkbookPivotFunction::Sum => None,
        WorkbookPivotFunction::Count => Some("count"),
        WorkbookPivotFunction::Average => Some("average"),
        WorkbookPivotFunction::Max => Some("max"),
        WorkbookPivotFunction::Min => Some("min"),
        WorkbookPivotFunction::Product => Some("product"),
        WorkbookPivotFunction::CountNums => Some("countNums"),
        WorkbookPivotFunction::StdDev => Some("stdDev"),
        WorkbookPivotFunction::StdDevP => Some("stdDevP"),
        WorkbookPivotFunction::Var => Some("var"),
        WorkbookPivotFunction::VarP => Some("varP"),
    }
}

/// The kind of an `i` record of `rowItems` / `colItems`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ItemKind {
    Item,
    Subtotal,
    Grand,
}

/// One `i` record of `rowItems` / `colItems`. `repeat` leading levels repeat the previous record; `path` holds the item positions
/// (indices into the field's item list) of the remaining levels; `data` is the value field index (`i` attribute).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ItemRecord {
    pub(crate) repeat: usize,
    pub(crate) path: Vec<usize>,
    pub(crate) kind: ItemKind,
    pub(crate) data: usize,
}

/// The computed body of a pivot table.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Layout {
    pub(crate) layout: WorkbookPivotLayout,
    /// Row label columns (`firstDataCol`): one for the compact form, one per row field otherwise.
    pub(crate) label_columns: usize,
    /// Header rows above the first data row (`firstDataRow`).
    pub(crate) header_rows: usize,
    /// The body, row by row: `header_rows` header rows, then the item rows. Every row has `label_columns` + data columns cells.
    pub(crate) body: Vec<Vec<Cell>>,
    pub(crate) row_items: Vec<ItemRecord>,
    pub(crate) col_items: Vec<ItemRecord>,
    /// Source field indices of the row, column and page fields, in order.
    pub(crate) row_fields: Vec<usize>,
    pub(crate) col_fields: Vec<usize>,
    /// Page fields with the selected item's position in the field's item list (None = all).
    pub(crate) page_fields: Vec<(usize, Option<usize>)>,
    /// Item lists of every axis field (display order, all distinct values, hidden ones included). Empty for other fields.
    pub(crate) items: Vec<Vec<Key>>,
    /// Hidden item labels per source field.
    pub(crate) hidden: Vec<Vec<String>>,
    pub(crate) value_fields: Vec<ValueField>,
    pub(crate) row_grand: bool,
    pub(crate) column_grand: bool,
    /// Subtotal switch per source field (false = `defaultSubtotal="0"`).
    pub(crate) subtotal: Vec<bool>,
    /// Descending order per source field.
    pub(crate) descending: Vec<bool>,
    /// Source records that pass the page selections and the hidden items.
    pub(crate) kept_records: usize,
}

impl Layout {
    /// The rows above the body: one per page field, then a blank row (none without page fields).
    pub(crate) fn page_rows(&self) -> usize {
        if self.page_fields.is_empty() { 0 } else { self.page_fields.len() + 1 }
    }
}

struct Plan {
    layout: WorkbookPivotLayout,
    rows: Vec<usize>,
    cols: Vec<usize>,
    pages: Vec<(usize, Option<String>)>,
    values: Vec<ValueField>,
    row_grand: bool,
    column_grand: bool,
    subtotal: Vec<bool>,
    hidden: Vec<Vec<String>>,
    descending: Vec<bool>,
    /// Whether the spec sorts the field (`sorts`); a sort overrides the order kept from an earlier table.
    sorted: Vec<bool>,
}

fn field_index(source: &Source, name: &str) -> DltResult<usize> {
    source
        .fields
        .iter()
        .position(|f| f == name)
        .ok_or_else(|| DltError::invalid(format!("XLSX: pivot field {name} is not in the source header")))
}

fn plan(source: &Source, spec: &WorkbookPivotSpec) -> DltResult<Plan> {
    let invalid = |m: String| DltError::invalid(format!("XLSX: {m}"));
    if spec.rows.is_empty() && (spec.columns.is_empty() || spec.values.len() != 1) {
        return Err(invalid("a pivot without row fields requires columns and one value field".into()));
    }
    if spec.values.is_empty() {
        return Err(invalid("a pivot table needs at least one value field".into()));
    }
    let rows = spec.rows.iter().map(|n| field_index(source, n)).collect::<DltResult<Vec<_>>>()?;
    let cols = spec.columns.iter().map(|n| field_index(source, n)).collect::<DltResult<Vec<_>>>()?;
    let pages = spec
        .pages
        .iter()
        .map(|p| Ok((field_index(source, &p.field)?, p.item.clone())))
        .collect::<DltResult<Vec<_>>>()?;
    let mut used = std::collections::BTreeSet::new();
    for &f in rows.iter().chain(cols.iter()).chain(pages.iter().map(|(f, _)| f)) {
        if !used.insert(f) {
            return Err(invalid(format!("pivot field {} is used more than once", source.fields[f])));
        }
    }
    let mut values = Vec::new();
    for value in &spec.values {
        let field = field_index(source, &value.field)?;
        let name = value.name.clone().unwrap_or_else(|| format!("{} : {}", function_caption(value.function), value.field));
        values.push(ValueField { field, function: value.function, name, number_format: value.number_format.clone(), show_as: value.show_as });
    }
    let mut subtotal = vec![true; source.fields.len()];
    for name in &spec.subtotals_off {
        subtotal[field_index(source, name)?] = false;
    }
    let mut hidden = vec![Vec::new(); source.fields.len()];
    for filter in &spec.filters {
        hidden[field_index(source, &filter.field)?] = filter.hidden.clone();
    }
    let mut descending = vec![false; source.fields.len()];
    let mut sorted = vec![false; source.fields.len()];
    for sort in &spec.sorts {
        let f = field_index(source, &sort.field)?;
        descending[f] = sort.descending;
        sorted[f] = true;
    }
    Ok(Plan {
        layout: spec.layout,
        rows,
        cols,
        pages,
        values,
        row_grand: spec.row_grand_totals,
        column_grand: spec.column_grand_totals,
        subtotal,
        hidden,
        descending,
        sorted,
    })
}

/// Whether a record passes the page selections and the hidden items of the row and column fields.
fn passes(record: &[Key], plan: &Plan) -> bool {
    plan.pages.iter().all(|(f, item)| item.as_ref().is_none_or(|label| record[*f].label() == *label))
        && plan.rows.iter().chain(plan.cols.iter()).all(|f| !plan.hidden[*f].contains(&record[*f].label()))
}

/// The aggregate of a value field over the records that reach a cell. None means Excel shows the cell blank.
pub(crate) fn aggregate(function: WorkbookPivotFunction, values: &[&Key]) -> Option<f64> {
    use WorkbookPivotFunction as F;
    if values.is_empty() {
        return None;
    }
    let numbers: Vec<f64> = values.iter().filter_map(|k| if let Key::Number(n) = k { Some(*n) } else { None }).collect();
    let present = values.iter().filter(|k| !matches!(k, Key::Blank)).count() as f64;
    let n = numbers.len() as f64;
    // Starts at +0.0: an empty f64 sum is -0.0, which would be written as "-0".
    let sum: f64 = numbers.iter().fold(0.0, |acc, x| acc + x);
    let mean = if n > 0.0 { sum / n } else { 0.0 };
    let squares: f64 = numbers.iter().map(|x| (x - mean) * (x - mean)).sum();
    match function {
        // A record that holds only blank cells is shown blank; text or numbers give a sum (text adds 0).
        F::Sum => (present > 0.0).then_some(sum),
        F::Count => Some(present),
        F::CountNums => Some(n),
        F::Average => (n > 0.0).then_some(mean),
        F::Max => numbers.iter().copied().reduce(f64::max),
        F::Min => numbers.iter().copied().reduce(f64::min),
        F::Product => (n > 0.0).then(|| numbers.iter().product()),
        F::Var => (n > 1.0).then(|| squares / (n - 1.0)),
        F::VarP => (n > 0.0).then(|| squares / n),
        F::StdDev => (n > 1.0).then(|| (squares / (n - 1.0)).sqrt()),
        F::StdDevP => (n > 0.0).then(|| (squares / n).sqrt()),
    }
}

/// Distinct values of a field over the records, in item order. Without a previous order the items are ascending (or descending
/// when sorted so). With one, the items keep their earlier order and the new items follow in ascending order (bug 103).
fn ordered_items(records: &[&Vec<Key>], field: usize, descending: bool, previous: Option<&[String]>) -> Vec<Key> {
    let mut items: Vec<Key> = Vec::new();
    for record in records {
        if !items.contains(&record[field]) {
            items.push(record[field].clone());
        }
    }
    items.sort();
    match previous {
        Some(labels) if !labels.is_empty() => {
            items.sort_by_key(|k| labels.iter().position(|l| *l == k.label()).unwrap_or(usize::MAX));
        }
        _ => {
            if descending {
                items.reverse();
            }
        }
    }
    items
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// An item of the innermost axis field (a row, or a column of one value field).
    Leaf,
    /// An item of an outer row field in the compact and outline forms: its values are the subtotal.
    Node,
    /// A subtotal of an outer field: a row after its items (tabular) or a column after its items (rows and columns).
    Subtotal,
    /// A grand total row or column.
    Grand,
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    path: Vec<Key>,
    kind: Kind,
    /// Whether the entry shows values (false for a Node whose subtotal is switched off).
    shows: bool,
    /// The value field a column entry belongs to (0 for row entries).
    value: usize,
}

/// The distinct values of `field` among `records`, in item order.
fn groups(records: &[&Vec<Key>], field: usize, items: &[Key]) -> Vec<Key> {
    items.iter().filter(|k| records.iter().any(|r| r[field] == **k)).cloned().collect()
}

fn row_entries(records: &[&Vec<Key>], level: usize, plan: &Plan, items: &[Vec<Key>], prefix: &mut Vec<Key>, out: &mut Vec<Entry>) {
    let field = plan.rows[level];
    let innermost = level + 1 == plan.rows.len();
    for key in groups(records, field, &items[field]) {
        let subset: Vec<&Vec<Key>> = records.iter().copied().filter(|r| r[field] == key).collect();
        prefix.push(key);
        let subtotal = plan.subtotal[field];
        if innermost {
            out.push(Entry { path: prefix.clone(), kind: Kind::Leaf, shows: true, value: 0 });
        } else if plan.layout == WorkbookPivotLayout::Tabular {
            row_entries(&subset, level + 1, plan, items, prefix, out);
            if subtotal {
                out.push(Entry { path: prefix.clone(), kind: Kind::Subtotal, shows: true, value: 0 });
            }
        } else {
            out.push(Entry { path: prefix.clone(), kind: Kind::Node, shows: subtotal, value: 0 });
            row_entries(&subset, level + 1, plan, items, prefix, out);
        }
        prefix.pop();
    }
}

fn column_entries(records: &[&Vec<Key>], level: usize, plan: &Plan, items: &[Vec<Key>], prefix: &mut Vec<Key>, out: &mut Vec<Entry>) {
    let field = plan.cols[level];
    let innermost = level + 1 == plan.cols.len();
    for key in groups(records, field, &items[field]) {
        let subset: Vec<&Vec<Key>> = records.iter().copied().filter(|r| r[field] == key).collect();
        prefix.push(key);
        if innermost {
            for value in 0..plan.values.len() {
                out.push(Entry { path: prefix.clone(), kind: Kind::Leaf, shows: true, value });
            }
        } else {
            column_entries(&subset, level + 1, plan, items, prefix, out);
            if plan.subtotal[field] {
                for value in 0..plan.values.len() {
                    out.push(Entry { path: prefix.clone(), kind: Kind::Subtotal, shows: true, value });
                }
            }
        }
        prefix.pop();
    }
}

/// Whether the record's keys on `fields` start with `path`.
fn matches(record: &[Key], fields: &[usize], path: &[Key]) -> bool {
    fields.iter().zip(path.iter()).all(|(f, key)| record[*f] == *key)
}

fn position(items: &[Key], key: &Key) -> usize {
    items.iter().position(|k| k == key).unwrap_or(0)
}

/// The `i` record of an entry: the item positions of its path, the repeat count against the previous item record.
fn item_record(positions: &[usize], previous: &mut Option<Vec<usize>>, kind: ItemKind, data: usize) -> ItemRecord {
    if kind == ItemKind::Grand {
        return ItemRecord { repeat: 0, path: Vec::new(), kind, data };
    }
    let repeat = match previous {
        Some(prev) => prev.iter().zip(positions.iter()).take_while(|(a, b)| a == b).count(),
        None => 0,
    };
    *previous = Some(positions.to_vec());
    ItemRecord { repeat, path: positions[repeat.min(positions.len())..].to_vec(), kind, data }
}

/// Computes the body of a pivot table from its source and spec. Errors name the bad field.
pub(crate) fn compute(source: &Source, spec: &WorkbookPivotSpec) -> DltResult<Layout> {
    compute_keeping_order(source, spec, &[])
}

/// As `compute`, with the item labels of each source field in the order of the table being recomputed (`previous[field]`, empty when
/// none). Items keep that order; a field the spec sorts ignores it.
pub(crate) fn compute_keeping_order(source: &Source, spec: &WorkbookPivotSpec, previous: &[Vec<String>]) -> DltResult<Layout> {
    let plan = plan(source, spec)?;
    let all: Vec<&Vec<Key>> = source.records.iter().collect();
    let kept: Vec<&Vec<Key>> = all.iter().copied().filter(|r| passes(r, &plan)).collect();
    let mut items: Vec<Vec<Key>> = vec![Vec::new(); source.fields.len()];
    for &f in plan.rows.iter().chain(plan.cols.iter()).chain(plan.pages.iter().map(|(f, _)| f)) {
        let order = previous.get(f).filter(|_| !plan.sorted[f]).map(|labels| labels.as_slice());
        items[f] = ordered_items(&all, f, plan.descending[f], order);
    }

    let mut row_list = Vec::new();
    let has_rows = !plan.rows.is_empty();
    if has_rows {
        row_entries(&kept, 0, &plan, &items, &mut Vec::new(), &mut row_list);
    }
    if !has_rows || plan.column_grand {
        row_list.push(Entry { path: Vec::new(), kind: Kind::Grand, shows: true, value: 0 });
    }
    let mut col_list = Vec::new();
    let has_cols = !plan.cols.is_empty();
    if has_cols {
        column_entries(&kept, 0, &plan, &items, &mut Vec::new(), &mut col_list);
        if plan.row_grand {
            for value in 0..plan.values.len() {
                col_list.push(Entry { path: Vec::new(), kind: Kind::Grand, shows: true, value });
            }
        }
    } else {
        for value in 0..plan.values.len() {
            col_list.push(Entry { path: Vec::new(), kind: Kind::Leaf, shows: true, value });
        }
    }

    if col_list.is_empty() {
        return Err(DltError::invalid("XLSX: a pivot must have at least one visible value column"));
    }
    let value_count = plan.values.len();
    let multi = value_count > 1;
    let compact = plan.layout == WorkbookPivotLayout::Compact;
    let label_columns = if compact { 1 } else { plan.rows.len().max(1) };
    let header_rows = if has_cols { 1 + plan.cols.len() + usize::from(multi) } else { 1 };
    let last_header = header_rows - 1;
    let width = label_columns + col_list.len();
    let mut body: Vec<Vec<Cell>> = vec![vec![Cell::blank(); width]; header_rows];

    // Header: the top row, the column items, the value captions row (several values), and the row captions.
    if has_cols {
        body[0][0] = if has_rows && value_count == 1 { Cell::text(plan.values[0].name.clone()) } else { Cell::blank() };
        let caption = if compact { COLUMN_HEADER.to_owned() } else { source.fields[plan.cols[0]].clone() };
        body[0][label_columns] = Cell::text(caption);
        if multi && !compact {
            body[0][label_columns + 1] = Cell::text(VALUES_CAPTION);
        }
    } else {
        for (j, entry) in col_list.iter().enumerate() {
            body[last_header][label_columns + j] = Cell::text(plan.values[entry.value].name.clone());
        }
    }
    if compact && has_rows {
        body[last_header][0] = Cell::text(ROW_HEADER);
    } else {
        for (j, &f) in plan.rows.iter().enumerate() {
            body[last_header][j] = Cell::text(source.fields[f].clone());
        }
    }
    if has_cols {
        let mut labelled: Vec<Vec<Key>> = Vec::new();
        for (j, entry) in col_list.iter().enumerate() {
            let column = label_columns + j;
            match entry.kind {
                Kind::Leaf => {
                    for level in 0..plan.cols.len() {
                        let prefix = entry.path[..=level].to_vec();
                        if !labelled.contains(&prefix) {
                            body[1 + level][column] = Cell::label(&entry.path[level]);
                            labelled.push(prefix);
                        }
                    }
                    if multi {
                        body[last_header][column] = Cell::text(plan.values[entry.value].name.clone());
                    }
                }
                Kind::Subtotal => {
                    // Several values: each subtotal column is captioned with its value field on the item row (Excel: "A 합계 : 매출").
                    let level = entry.path.len() - 1;
                    body[1 + level][column] = Cell::text(if multi {
                        format!("{} {}", entry.path[level].label(), plan.values[entry.value].name)
                    } else {
                        format!("{}{SUBTOTAL_SUFFIX}", entry.path[level].label())
                    });
                }
                Kind::Grand => {
                    body[1][column] = Cell::text(if multi { format!("{GRAND_PREFIX}{}", plan.values[entry.value].name) } else { GRAND_LABEL.to_owned() });
                }
                Kind::Node => {}
            }
        }
    }

    // Record sets: the kept records that reach each row entry and each column entry.
    let row_sets: Vec<Vec<usize>> = row_list
        .iter()
        .map(|e| (0..kept.len()).filter(|&i| e.kind == Kind::Grand || matches(kept[i], &plan.rows, &e.path)).collect())
        .collect();
    let col_masks: Vec<Vec<bool>> = col_list
        .iter()
        .map(|c| (0..kept.len()).map(|i| c.kind == Kind::Grand || matches(kept[i], &plan.cols, &c.path)).collect())
        .collect();

    // Item rows.
    let mut row_items = Vec::new();
    let mut seen_rows: Vec<Vec<Key>> = Vec::new();
    let mut previous_row = None;
    for (r, entry) in row_list.iter().enumerate() {
        let mut cells: Vec<Cell> = vec![Cell::blank(); width];
        let depth = entry.path.len().saturating_sub(1);
        match entry.kind {
            Kind::Grand if !has_rows => cells[0] = Cell::text(plan.values[0].name.clone()),
            Kind::Grand => cells[0] = Cell::text(GRAND_LABEL),
            Kind::Subtotal => cells[depth] = Cell::text(format!("{}{SUBTOTAL_SUFFIX}", entry.path[depth].label())),
            Kind::Node | Kind::Leaf => match plan.layout {
                WorkbookPivotLayout::Compact => {
                    let mut label = Cell::label(&entry.path[depth]);
                    label.indent = depth as u32;
                    cells[0] = label;
                }
                WorkbookPivotLayout::Outline => cells[depth] = Cell::label(&entry.path[depth]),
                WorkbookPivotLayout::Tabular => {
                    for (level, cell) in cells[..=depth].iter_mut().enumerate() {
                        let prefix = entry.path[..=level].to_vec();
                        if !seen_rows.contains(&prefix) {
                            *cell = Cell::label(&entry.path[level]);
                            seen_rows.push(prefix);
                        }
                    }
                }
            },
        }
        for (j, col) in col_list.iter().enumerate() {
            let value_field = &plan.values[col.value];
            if !entry.shows || !col.shows {
                cells[label_columns + j] = Cell { value: Out::Blank, number_format: number_format(value_field), indent: 0 };
                continue;
            }
            let row_set = &row_sets[r];
            let mask = &col_masks[j];
            let cell_values: Vec<&Key> = row_set.iter().filter(|&&i| mask[i]).map(|&i| &kept[i][value_field.field]).collect();
            let shown = match (aggregate(value_field.function, &cell_values), value_field.show_as) {
                (None, _) => None,
                (Some(v), WorkbookPivotShowAs::None) => Some(v),
                (Some(v), show_as) => {
                    let denominator: Vec<&Key> = match show_as {
                        WorkbookPivotShowAs::PercentOfTotal => kept.iter().map(|r| &r[value_field.field]).collect(),
                        WorkbookPivotShowAs::PercentOfRow => row_set.iter().map(|&i| &kept[i][value_field.field]).collect(),
                        _ => (0..kept.len()).filter(|&i| mask[i]).map(|i| &kept[i][value_field.field]).collect(),
                    };
                    match aggregate(value_field.function, &denominator) {
                        Some(total) if total != 0.0 => Some(v / total),
                        _ => None,
                    }
                }
            };
            cells[label_columns + j] = Cell {
                value: shown.map_or(Out::Blank, Out::Number),
                number_format: number_format(value_field),
                indent: 0,
            };
        }
        body.push(cells);
        let kind = match entry.kind {
            Kind::Grand if !has_rows => ItemKind::Item,
            Kind::Grand => ItemKind::Grand,
            Kind::Subtotal => ItemKind::Subtotal,
            Kind::Node | Kind::Leaf => ItemKind::Item,
        };
        let positions: Vec<usize> = entry.path.iter().enumerate().map(|(level, key)| position(&items[plan.rows[level]], key)).collect();
        row_items.push(item_record(&positions, &mut previous_row, kind, 0));
    }

    // Column item records.
    let mut col_items = Vec::new();
    if has_cols {
        let mut previous_col = None;
        for entry in &col_list {
            let kind = match entry.kind {
                Kind::Grand => ItemKind::Grand,
                Kind::Subtotal => ItemKind::Subtotal,
                Kind::Node | Kind::Leaf => ItemKind::Item,
            };
            let mut positions: Vec<usize> = entry.path.iter().enumerate().map(|(level, key)| position(&items[plan.cols[level]], key)).collect();
            // With several value fields, a leaf record names its value field as an item of the values axis (`<x v="n"/>`).
            if multi && matches!(entry.kind, Kind::Leaf) {
                positions.push(entry.value);
            }
            col_items.push(item_record(&positions, &mut previous_col, kind, entry.value));
        }
    } else {
        for value in 0..value_count {
            let path = if multi { vec![value] } else { Vec::new() };
            col_items.push(ItemRecord { repeat: 0, path, kind: ItemKind::Item, data: value });
        }
    }

    let page_fields = plan
        .pages
        .iter()
        .map(|(f, item)| (*f, item.as_ref().and_then(|label| items[*f].iter().position(|k| k.label() == *label))))
        .collect();
    Ok(Layout {
        layout: plan.layout,
        label_columns,
        header_rows,
        body,
        row_items,
        col_items,
        row_fields: plan.rows.clone(),
        col_fields: plan.cols.clone(),
        page_fields,
        items,
        hidden: plan.hidden.clone(),
        value_fields: plan.values.clone(),
        row_grand: plan.row_grand,
        column_grand: plan.column_grand,
        subtotal: plan.subtotal.clone(),
        descending: plan.descending.clone(),
        kept_records: kept.len(),
    })
}

/// The number format of a value cell: the value field's own format, or 0.00% for a percent display.
fn number_format(value: &ValueField) -> Option<String> {
    match value.show_as {
        WorkbookPivotShowAs::None => value.number_format.clone(),
        _ => Some(value.number_format.clone().unwrap_or_else(|| "0.00%".into())),
    }
}
