//! Structured references in formulas: `표1[열]`, `표1[@열]`, `표1[[#Headers],[열]]` and a bare table name `표1`.
//!
//! One scanner serves three rewrites. ConvertTableToRange turns each reference to a table into an absolute A1
//! reference on the table's sheet (Excel writes the sheet name even on the table's own sheet). A header rename
//! replaces the column name inside the references to that column, and a table rename replaces the table name.
//! A reference that cannot be resolved is left as written.

use crate::{sheet, sqref, structural};
use designllm_contracts::DltResult;
use designllm_package::{xml, Package};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// A table as the formulas see it: its sheet, one-based bounds, flags and column names.
#[derive(Clone, Debug)]
pub(crate) struct TableInfo {
    pub(crate) name: String,
    pub(crate) sheet: String,
    pub(crate) bounds: ((i32, i32), (i32, i32)),
    pub(crate) header: bool,
    pub(crate) totals: bool,
    pub(crate) columns: Vec<String>,
}

impl TableInfo {
    /// The one-based first and last data rows; the first is greater than the last when there are none.
    pub(crate) fn data_rows(&self) -> (i32, i32) {
        (self.bounds.0 .0 + i32::from(self.header), self.bounds.1 .0 - i32::from(self.totals))
    }

    fn contains(&self, row: i32, column: i32) -> bool {
        (self.bounds.0 .0..=self.bounds.1 .0).contains(&row) && (self.bounds.0 .1..=self.bounds.1 .1).contains(&column)
    }
}

/// What a rewrite changes.
pub(crate) enum Mode<'a> {
    Calculate,
    /// Every reference to `table` becomes an absolute A1 reference on its sheet.
    ToA1 { table: &'a str },
    /// The column `old` of `table` becomes `new` inside its references.
    RenameColumn { table: &'a str, old: &'a str, new: &'a str },
    /// The table `old` becomes `new`.
    RenameTable { old: &'a str, new: &'a str },
}

/// Where a formula is: the table that contains it (for `[@열]` without a table name) and its one-based row.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Site<'a> {
    pub(crate) table: Option<&'a str>,
    pub(crate) row: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keyword {
    All,
    Data,
    Headers,
    Totals,
}

enum Item {
    Keyword(Keyword),
    ThisRow,
}

/// A column name as written in a reference: its unescaped value and the character span of its text.
#[derive(Clone, Debug)]
struct Name {
    value: String,
    span: (usize, usize),
    bracketed: bool,
}

/// The parsed body of a reference: a keyword or `#This Row`, whether it is this-row, and its first and last column.
#[derive(Debug, Default)]
struct Spec {
    keyword: Option<Keyword>,
    this_row: bool,
    first: Option<Name>,
    last: Option<Name>,
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '.'
}

fn find<'a>(tables: &'a [TableInfo], name: &str) -> Option<&'a TableInfo> {
    tables.iter().find(|t| same(&t.name, name))
}

fn trim(chars: &[char], mut a: usize, mut b: usize) -> (usize, usize) {
    while a < b && chars[a].is_whitespace() {
        a += 1;
    }
    while b > a && chars[b - 1].is_whitespace() {
        b -= 1;
    }
    (a, b)
}

/// The index of the `]` that closes the `[` at `open`. `'` escapes the next character inside brackets.
fn matching_close(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = open;
    while j < chars.len() {
        match chars[j] {
            '\'' => j += 1,
            '[' => depth += 1,
            ']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// Splits `a..b` at `,` outside brackets.
fn split_top(chars: &[char], a: usize, b: usize) -> Vec<(usize, usize)> {
    let (mut depth, mut start, mut j) = (0usize, a, a);
    let mut parts = Vec::new();
    while j < b {
        match chars[j] {
            '\'' => j += 1,
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push((start, j));
                start = j + 1;
            }
            _ => {}
        }
        j += 1;
    }
    parts.push((start, b));
    parts
}

fn unescape(chars: &[char]) -> String {
    let mut out = String::new();
    let mut escaped = false;
    for &c in chars {
        if c == '\'' && !escaped {
            escaped = true;
            continue;
        }
        out.push(c);
        escaped = false;
    }
    out
}

/// Writes a column name inside brackets: `'` escapes the characters that have a meaning there. This is the
/// structured-reference escape, not an XML one.
pub(crate) fn escape_column(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if matches!(c, '[' | ']' | '#' | '\'') {
            out.push('\'');
        }
        out.push(c);
    }
    out
}

/// A bare column name cannot hold these characters; it is then written in its own brackets.
fn needs_brackets(name: &str) -> bool {
    name.chars().any(|c| matches!(c, '#' | '@' | ',' | ':')) || name.starts_with(char::is_whitespace) || name.ends_with(char::is_whitespace)
}

fn item(text: &str) -> Option<Item> {
    match text.trim().to_lowercase().as_str() {
        "#all" => Some(Item::Keyword(Keyword::All)),
        "#data" => Some(Item::Keyword(Keyword::Data)),
        "#headers" => Some(Item::Keyword(Keyword::Headers)),
        "#totals" => Some(Item::Keyword(Keyword::Totals)),
        "#this row" => Some(Item::ThisRow),
        _ => None,
    }
}

fn apply_item(spec: &mut Spec, text: &str) -> Option<()> {
    match item(text)? {
        Item::Keyword(k) if spec.keyword.is_none() => spec.keyword = Some(k),
        Item::ThisRow => spec.this_row = true,
        _ => return None,
    }
    Some(())
}

fn name_at(chars: &[char], a: usize, b: usize, bracketed: bool) -> Option<Name> {
    let (a, b) = trim(chars, a, b);
    if a >= b {
        return None;
    }
    Some(Name { value: unescape(&chars[a..b]), span: (a, b), bracketed })
}

/// The bracket bodies of one list element: `[X]` gives one, `[X]:[Y]` two.
fn bracket_bodies(chars: &[char], a: usize, b: usize) -> Option<Vec<(usize, usize)>> {
    let (a, b) = trim(chars, a, b);
    if chars.get(a) != Some(&'[') {
        return None;
    }
    let close = matching_close(chars, a)?;
    if close >= b {
        return None;
    }
    let mut bodies = vec![(a + 1, close)];
    let (r, rb) = trim(chars, close + 1, b);
    if r < rb {
        if chars[r] != ':' {
            return None;
        }
        let (s, e) = trim(chars, r + 1, rb);
        if chars.get(s) != Some(&'[') {
            return None;
        }
        let close2 = matching_close(chars, s)?;
        if close2 + 1 != e {
            return None;
        }
        bodies.push((s + 1, close2));
    }
    Some(bodies)
}

/// One list element of a reference body: `[#Headers]`, `[@열]`, `[열]` or `[열]:[열]`.
fn parse_list_part(chars: &[char], a: usize, b: usize, spec: &mut Spec) -> Option<()> {
    let bodies = bracket_bodies(chars, a, b)?;
    if bodies.len() == 1 {
        let (s, e) = trim(chars, bodies[0].0, bodies[0].1);
        if chars.get(s) == Some(&'#') {
            return apply_item(spec, &chars[s..e].iter().collect::<String>());
        }
        let this = chars.get(s) == Some(&'@');
        if this {
            spec.this_row = true;
        }
        let name = name_at(chars, if this { s + 1 } else { s }, e, true)?;
        spec.first = Some(name.clone());
        spec.last = Some(name);
        return Some(());
    }
    spec.first = Some(name_at(chars, bodies[0].0, bodies[0].1, true)?);
    spec.last = Some(name_at(chars, bodies[1].0, bodies[1].1, true)?);
    Some(())
}

/// A body without outer list brackets: `#Headers`, `@열`, `@[열]` or a column name.
fn parse_bare(chars: &[char], a: usize, b: usize, spec: &mut Spec) -> Option<()> {
    let (a, b) = trim(chars, a, b);
    match *chars.get(a)? {
        '#' => apply_item(spec, &chars[a..b].iter().collect::<String>()),
        '@' => {
            spec.this_row = true;
            let (s, e) = trim(chars, a + 1, b);
            let name = if chars.get(s) == Some(&'[') {
                let close = matching_close(chars, s)?;
                name_at(chars, s + 1, close, true)?
            } else {
                name_at(chars, s, e, false)?
            };
            spec.first = Some(name.clone());
            spec.last = Some(name);
            Some(())
        }
        _ => {
            let name = name_at(chars, a, b, false)?;
            spec.first = Some(name.clone());
            spec.last = Some(name);
            Some(())
        }
    }
}

/// The body of a reference (the text between its outer brackets, `a..b`), or None when it is not understood.
fn parse_body(chars: &[char], a: usize, b: usize) -> Option<Spec> {
    let (a, b) = trim(chars, a, b);
    let mut spec = Spec::default();
    if a == b {
        return Some(spec);
    }
    if chars[a] == '[' {
        for (s, e) in split_top(chars, a, b) {
            parse_list_part(chars, s, e, &mut spec)?;
        }
    } else {
        parse_bare(chars, a, b, &mut spec)?;
    }
    Some(spec)
}

/// The zero-based inclusive column range that the spec selects in `table`.
fn column_range(table: &TableInfo, spec: &Spec) -> Option<(usize, usize)> {
    let index = |n: &Name| table.columns.iter().position(|c| same(c, &n.value));
    let range = match (&spec.first, &spec.last) {
        (None, _) => (0, table.columns.len().checked_sub(1)?),
        (Some(first), Some(last)) => (index(first)?, index(last)?),
        (Some(_), None) => return None,
    };
    (range.0 <= range.1).then_some(range)
}

/// The absolute A1 reference of a structured reference to `table`. Column references and header or totals cells
/// are absolute; a this-row reference is column-absolute and row-relative (Excel writes `Data!$A2`). A this-row
/// reference from outside the data rows covers the data rows with relative rows, as Excel does.
fn to_a1(table: &TableInfo, spec: &Spec, site: Site) -> Option<String> {
    let (lo, hi) = column_range(table, spec)?;
    let (c1, c2) = (table.bounds.0 .1 + lo as i32, table.bounds.0 .1 + hi as i32);
    let sheet = crate::tabs::quoted(&table.sheet);
    let letter = sqref::column_letters;
    let (first_row, last_row) = table.data_rows();
    if spec.this_row {
        if first_row > last_row {
            return None;
        }
        return Some(match site.row {
            Some(row) if (first_row..=last_row).contains(&row) && c1 == c2 => format!("{sheet}!${}{row}", letter(c1)),
            Some(row) if (first_row..=last_row).contains(&row) => format!("{sheet}!${}{row}:${}{row}", letter(c1), letter(c2)),
            _ => format!("{sheet}!${}{first_row}:${}{last_row}", letter(c1), letter(c2)),
        });
    }
    let area = spec.keyword.unwrap_or(Keyword::Data);
    let (r1, r2) = match area {
        Keyword::Data => (first_row, last_row),
        Keyword::Headers if table.header => (table.bounds.0 .0, table.bounds.0 .0),
        Keyword::Totals if table.totals => (table.bounds.1 .0, table.bounds.1 .0),
        Keyword::All => (table.bounds.0 .0, table.bounds.1 .0),
        _ => return None,
    };
    if r1 > r2 {
        return None;
    }
    if matches!(area, Keyword::Headers | Keyword::Totals) && c1 == c2 {
        return Some(format!("{sheet}!${}${r1}", letter(c1)));
    }
    Some(format!("{sheet}!${}${r1}:${}${r2}", letter(c1), letter(c2)))
}

/// `[...]` (chars[open..=close]) with each named column `old` written as `new`, or None when no name matches.
fn rename_column(chars: &[char], open: usize, close: usize, spec: &Spec, old: &str, new: &str) -> Option<String> {
    let mut spans: Vec<(usize, usize, String)> = Vec::new();
    for name in [spec.first.as_ref(), spec.last.as_ref()].into_iter().flatten() {
        if !same(&name.value, old) || spans.iter().any(|s| s.0 == name.span.0) {
            continue;
        }
        let text = if !name.bracketed && needs_brackets(new) { format!("[{}]", escape_column(new)) } else { escape_column(new) };
        spans.push((name.span.0, name.span.1, text));
    }
    if spans.is_empty() {
        return None;
    }
    spans.sort_by_key(|s| s.0);
    let mut out = String::new();
    let mut k = open;
    for (s, e, text) in spans {
        out.extend(&chars[k..s]);
        out.push_str(&text);
        k = e;
    }
    out.extend(&chars[k..=close]);
    Some(out)
}

/// `[...]` (chars[open..=close]) inside `table`: its replacement, or None when the mode leaves it as written.
fn group(table: &TableInfo, chars: &[char], open: usize, close: usize, site: Site, mode: &Mode) -> Option<String> {
    match mode {
        Mode::Calculate => {
            let spec = parse_body(chars, open + 1, close)?;
            let (first, last) = table.data_rows();
            if spec.this_row && !site.row.is_some_and(|row| (first..=last).contains(&row)) { return None; }
            to_a1(table, &spec, site)
        }
        Mode::ToA1 { table: target } if same(&table.name, target) => to_a1(table, &parse_body(chars, open + 1, close)?, site),
        Mode::RenameColumn { table: target, old, new } if same(&table.name, target) => {
            rename_column(chars, open, close, &parse_body(chars, open + 1, close)?, old, new)
        }
        _ => None,
    }
}

/// `표1[...]` (name run, then brackets): the whole replacement. For a column rename the name run is kept.
fn qualified(table: &TableInfo, run: &str, chars: &[char], open: usize, close: usize, site: Site, mode: &Mode) -> Option<String> {
    match mode {
        Mode::Calculate | Mode::ToA1 { .. } => group(table, chars, open, close, site, mode),
        Mode::RenameColumn { .. } => Some(format!("{run}{}", group(table, chars, open, close, site, mode)?)),
        Mode::RenameTable { old, new } => same(run, old).then(|| format!("{new}{}", chars[open..=close].iter().collect::<String>())),
    }
}

/// A bare table name (no brackets): the whole table, or its new name.
fn bare(table: &TableInfo, run: &str, site: Site, mode: &Mode) -> Option<String> {
    match mode {
        Mode::ToA1 { table: target } if same(&table.name, target) => to_a1(table, &Spec::default(), site),
        Mode::RenameTable { old, new } if same(run, old) => Some(new.to_string()),
        _ => None,
    }
}

/// A malformed range blocks table edits, but must not prevent opening an embedded chart workbook.
pub(crate) fn calculation_tables(pkg: &Package) -> Vec<TableInfo> {
    load(pkg).unwrap_or_default()
}

/// Keep unresolved and external references on the existing cache-preserving path.
pub(crate) fn for_calculation(formula: &str, tables: &[TableInfo], sheet: &str, row: i32, column: i32) -> Option<String> {
    if tables.is_empty() || !formula.contains('[') { return None; }
    let table = tables.iter().find(|t| same(&t.sheet, sheet) && t.contains(row, column));
    let site = Site { table: table.map(|t| t.name.as_str()), row: Some(row) };
    let expanded = rewrite(formula, site, tables, &Mode::Calculate);
    (expanded != formula && !expanded.contains('[')).then_some(expanded)
}

/// Rewrites the structured references of one formula. Text that no rule applies to is returned unchanged.
pub(crate) fn rewrite(formula: &str, site: Site, tables: &[TableInfo], mode: &Mode) -> String {
    let chars: Vec<char> = formula.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(formula.len());
    let mut i = 0;
    while i < n {
        let c = chars[i];
        if c == '"' || c == '\'' {
            // A string literal, or a quoted sheet name: copied as written.
            let mut j = i + 1;
            while j < n {
                if chars[j] == c {
                    if chars.get(j + 1) == Some(&c) {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            let end = (j + 1).min(n);
            out.extend(&chars[i..end]);
            i = end;
        } else if is_name_char(c) {
            let start = i;
            while i < n && is_name_char(chars[i]) {
                i += 1;
            }
            let run: String = chars[start..i].iter().collect();
            let after_bang = start > 0 && chars[start - 1] == '!';
            if !after_bang && chars.get(i) == Some(&'[') {
                match matching_close(&chars, i) {
                    Some(close) => {
                        let text = find(tables, &run).and_then(|t| qualified(t, &run, &chars, i, close, site, mode));
                        match text {
                            Some(text) => out.push_str(&text),
                            None => out.extend(&chars[start..=close]),
                        }
                        i = close + 1;
                    }
                    None => {
                        out.extend(&chars[start..]);
                        i = n;
                    }
                }
            } else {
                let text = if !after_bang && chars.get(i) != Some(&'(') && chars.get(i) != Some(&'!') {
                    find(tables, &run).and_then(|t| bare(t, &run, site, mode))
                } else {
                    None
                };
                out.push_str(&text.unwrap_or(run));
            }
        } else if c == '[' {
            // An unqualified reference: it belongs to the table that contains the formula.
            match matching_close(&chars, i) {
                Some(close) => {
                    let text = site.table.and_then(|name| find(tables, name)).and_then(|t| group(t, &chars, i, close, site, mode));
                    match text {
                        Some(text) => out.push_str(&text),
                        None => out.extend(&chars[i..=close]),
                    }
                    i = close + 1;
                }
                None => {
                    out.push(c);
                    i += 1;
                }
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// Reads one table part: its name, bounds, flags and column names.
pub(crate) fn read_table(pkg: &Package, part: &str, sheet_name: &str) -> DltResult<TableInfo> {
    let doc = sheet::document(pkg.part(part)?)?;
    let root = doc.root_element();
    let name = root.attribute("displayName").or_else(|| root.attribute("name")).unwrap_or("").to_string();
    let reference = root.attribute("ref").ok_or_else(|| crate::invalid(format!("{part}: missing table ref")))?;
    let bounds = sheet::bounds(reference).map_err(|mut error| {
        error.message = format!("{} ({part}, table ref {reference:?})", error.message);
        error
    })?;
    let header = root.attribute("headerRowCount").is_none_or(|v| v != "0");
    let totals = root.attribute("totalsRowCount").is_some_and(|v| v != "0");
    let columns = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "tableColumns")
        .map(|c| c.children().filter(|n| n.is_element()).map(|n| n.attribute("name").unwrap_or("").to_string()).collect())
        .unwrap_or_default();
    Ok(TableInfo { name, sheet: sheet_name.to_string(), bounds, header, totals, columns })
}

/// Every table of the workbook, each with the name of its sheet.
pub(crate) fn load(pkg: &Package) -> DltResult<Vec<TableInfo>> {
    let sheets = structural::names(pkg)?;
    let mut out = Vec::new();
    for (index, part) in sheet::parts(pkg)?.iter().enumerate() {
        let Some(sheet_name) = sheets.get(index) else { continue };
        for table in crate::table_create::sheet_tables(pkg, part)? {
            out.push(read_table(pkg, &table, sheet_name)?);
        }
    }
    Ok(out)
}

/// Applies `mode` to every formula of the workbook: cell formulas, defined names, and the calculated-column and
/// totals formulas of the table parts. `tables` describes the workbook before the change.
pub(crate) fn rewrite_package(pkg: &mut Package, tables: &[TableInfo], mode: &Mode) -> DltResult<()> {
    let sheets = structural::names(pkg)?;
    for (index, part) in sheet::parts(pkg)?.iter().enumerate() {
        let Some(sheet_name) = sheets.get(index) else { continue };
        let bytes = pkg.part(part)?.to_vec();
        let edits = {
            let doc = sheet::document(&bytes)?;
            let mut edits = Vec::new();
            for f in doc.descendants().filter(|n| n.has_tag_name((NS, "f"))) {
                let Some(text) = f.text() else { continue };
                let Some(address) = f.parent().filter(|p| p.has_tag_name((NS, "c"))).and_then(|c| c.attribute("r")) else { continue };
                let (row, column) = sheet::coordinate(address)?;
                let table = tables.iter().find(|t| t.sheet == *sheet_name && t.contains(row, column)).map(|t| t.name.as_str());
                let updated = rewrite(text, Site { table, row: Some(row) }, tables, mode);
                if updated != text {
                    edits.push(xml::set_text(&bytes, &f.range(), &updated)?);
                }
            }
            edits
        };
        if !edits.is_empty() {
            pkg.set_part(part, xml::apply_checked(&bytes, edits)?)?;
        }
    }
    let book = "xl/workbook.xml";
    if pkg.has_part(book) {
        let bytes = pkg.part(book)?.to_vec();
        let edits = {
            let doc = sheet::document(&bytes)?;
            let mut edits = Vec::new();
            for n in doc.descendants().filter(|n| n.has_tag_name((NS, "definedName"))) {
                let Some(text) = n.text() else { continue };
                let updated = rewrite(text, Site::default(), tables, mode);
                if updated != text {
                    edits.push(xml::set_text(&bytes, &n.range(), &updated)?);
                }
            }
            edits
        };
        if !edits.is_empty() {
            pkg.set_part(book, xml::apply_checked(&bytes, edits)?)?;
        }
    }
    for name in pkg.names() {
        if !(name.starts_with("xl/tables/") && name.ends_with(".xml")) {
            continue;
        }
        let bytes = pkg.part(&name)?.to_vec();
        let edits = {
            let doc = sheet::document(&bytes)?;
            let root = doc.root_element();
            let owner = root.attribute("displayName").or_else(|| root.attribute("name")).unwrap_or("").to_string();
            let mut edits = Vec::new();
            for n in doc.descendants().filter(|n| n.has_tag_name((NS, "calculatedColumnFormula")) || n.has_tag_name((NS, "totalsRowFormula"))) {
                let Some(text) = n.text() else { continue };
                let updated = rewrite(text, Site { table: Some(owner.as_str()), row: None }, tables, mode);
                if updated != text {
                    edits.push(xml::set_text(&bytes, &n.range(), &updated)?);
                }
            }
            edits
        };
        if !edits.is_empty() {
            pkg.set_part(&name, xml::apply_checked(&bytes, edits)?)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str, sheet: &str, bounds: ((i32, i32), (i32, i32)), header: bool, totals: bool, columns: &[&str]) -> TableInfo {
        TableInfo { name: name.into(), sheet: sheet.into(), bounds, header, totals, columns: columns.iter().map(|c| c.to_string()).collect() }
    }

    fn sales() -> Vec<TableInfo> {
        vec![table("Table1", "Data", ((1, 1), (6, 4)), true, false, &["Sales", "Price", "Total", "Calc"])]
    }

    fn a1(formula: &str, row: Option<i32>) -> String {
        let tables = sales();
        rewrite(formula, Site { table: Some("Table1"), row }, &tables, &Mode::ToA1 { table: "Table1" })
    }

    #[test]
    fn column_and_area_references_become_absolute_a1() {
        assert_eq!(a1("SUM(Table1[Sales])", None), "SUM(Data!$A$2:$A$6)");
        assert_eq!(a1("SUM(Table1[[Sales]:[Price]])", None), "SUM(Data!$A$2:$B$6)");
        assert_eq!(a1("Table1[[#Headers],[Sales]]", None), "Data!$A$1");
        assert_eq!(a1("COUNTA(Table1[#Headers])", None), "COUNTA(Data!$A$1:$D$1)");
        assert_eq!(a1("SUM(Table1[#All])", None), "SUM(Data!$A$1:$D$6)");
        assert_eq!(a1("ROWS(Table1)", None), "ROWS(Data!$A$2:$D$6)");
        assert_eq!(a1("ROWS(Table1[#Data])", None), "ROWS(Data!$A$2:$D$6)");
    }

    #[test]
    fn this_row_references_are_row_relative() {
        assert_eq!(a1("[@Sales]*[@Price]", Some(2)), "Data!$A2*Data!$B2");
        assert_eq!(a1("Table1[@Sales]", Some(3)), "Data!$A3");
        assert_eq!(a1("SUM(Table1[[#This Row],[Sales]:[Price]])", Some(4)), "SUM(Data!$A4:$B4)");
    }

    #[test]
    fn sheet_names_with_spaces_are_quoted() {
        let tables = vec![table("Table1", "My Sheet", ((1, 1), (6, 3)), true, false, &["Sales", "Price", "Total"])];
        let out = rewrite("SUM(Table1[Sales])", Site::default(), &tables, &Mode::ToA1 { table: "Table1" });
        assert_eq!(out, "SUM('My Sheet'!$A$2:$A$6)");
    }

    #[test]
    fn totals_row_references_use_the_totals_row() {
        let tables = vec![table("Table1", "Data", ((1, 1), (7, 4)), true, true, &["Sales", "Price", "Total", "Calc"])];
        let out = rewrite("SUM(Table1[#All])", Site::default(), &tables, &Mode::ToA1 { table: "Table1" });
        assert_eq!(out, "SUM(Data!$A$1:$D$7)");
        let out = rewrite("SUBTOTAL(109,Table1[Sales])", Site::default(), &tables, &Mode::ToA1 { table: "Table1" });
        assert_eq!(out, "SUBTOTAL(109,Data!$A$2:$A$6)");
    }

    #[test]
    fn unresolved_references_are_left_alone() {
        assert_eq!(a1("SUM(Table1[Missing])", None), "SUM(Table1[Missing])");
        assert_eq!(a1("SUM(Other[Sales])", None), "SUM(Other[Sales])");
        assert_eq!(a1("\"Table1[Sales]\"&A1", None), "\"Table1[Sales]\"&A1");
    }

    #[test]
    fn header_rename_rewrites_every_form() {
        let tables = sales();
        let mode = Mode::RenameColumn { table: "Table1", old: "Sales", new: "Revenue" };
        let site = Site { table: Some("Table1"), row: Some(2) };
        assert_eq!(rewrite("[@Sales]*[@Price]", site, &tables, &mode), "[@Revenue]*[@Price]");
        assert_eq!(rewrite("SUM(Table1[Sales])", Site::default(), &tables, &mode), "SUM(Table1[Revenue])");
        assert_eq!(rewrite("SUM(Table1[[Sales]:[Price]])", Site::default(), &tables, &mode), "SUM(Table1[[Revenue]:[Price]])");
        assert_eq!(rewrite("Table1[[#Headers],[Sales]]", Site::default(), &tables, &mode), "Table1[[#Headers],[Revenue]]");
        assert_eq!(rewrite("ROWS(Table1)", Site::default(), &tables, &mode), "ROWS(Table1)");
    }

    #[test]
    fn table_rename_rewrites_qualifiers_only() {
        let tables = sales();
        let mode = Mode::RenameTable { old: "Table1", new: "Orders" };
        assert_eq!(rewrite("SUM(Table1[Sales])", Site::default(), &tables, &mode), "SUM(Orders[Sales])");
        assert_eq!(rewrite("ROWS(Table1)", Site::default(), &tables, &mode), "ROWS(Orders)");
        assert_eq!(rewrite("[@Sales]", Site { table: Some("Table1"), row: Some(2) }, &tables, &mode), "[@Sales]");
    }
}
