//! Defined names of a workbook (X5-D): the `<definedNames>` of the workbook part, the name rules, the changes Excel makes
//! when a name is renamed, and 선택 영역에서 만들기 (names from the labels of a range).
//!
//! The model reads the names when it loads the file, so a formula that uses a name evaluates against the name's
//! reference. Names are kept in the file as the workbook part writes them; `_xlnm.` names (print areas, filters) are
//! built in and are neither listed nor renamed.
use crate::{invalid, sheet};
use designllm_contracts::DltResult;
use designllm_package::{xml, Package};
use ironcalc::base::{cell::CellValue, expressions::utils::{number_to_column, parse_reference_a1, parse_reference_r1c1}, types::CellType, Model};
use serde_json::{json, Value};

const BOOK: &str = "xl/workbook.xml";
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
/// The workbook elements that follow `definedNames` (CT_Workbook order).
const AFTER_DEFINED: [&str; 10] = ["calcPr", "oleSize", "customWorkbookViews", "pivotCaches", "smartTagPr", "smartTagTypes", "webPublishing", "fileRecoveryPr", "webPublishObjects", "extLst"];

/// A user-visible defined name. `scope` is the zero-based sheet index, `None` for the workbook. `value` is the 값 the engine
/// computed for a formula name that the desktop cannot read from its text (`engine_values`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DefinedName {
    pub(crate) name: String,
    pub(crate) scope: Option<u32>,
    pub(crate) refers_to: String,
    pub(crate) hidden: bool,
    pub(crate) comment: Option<String>,
    pub(crate) value: Option<String>,
}

/// The user-visible names of the workbook, in file order.
pub(crate) fn list(package: &Package) -> DltResult<Vec<DefinedName>> {
    let book = sheet::document(package.part(BOOK)?)?;
    Ok(book
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "definedName")
        .filter_map(|node| {
            let name = node.attribute("name")?;
            if name.starts_with("_xlnm.") {
                return None;
            }
            Some(DefinedName {
                name: name.to_owned(),
                scope: node.attribute("localSheetId").and_then(|v| v.parse().ok()),
                refers_to: node.text().unwrap_or("").to_owned(),
                hidden: matches!(node.attribute("hidden"), Some("1" | "true")),
                comment: node.attribute("comment").map(str::to_owned),
                value: None,
            })
        })
        .collect())
}

/// The names as the desktop shows them: `{name, scope, refers_to, hidden, comment}`, `scope` a sheet index or null, and
/// `value` when the engine computed one.
pub(crate) fn to_json(names: &[DefinedName]) -> Value {
    Value::Array(
        names
            .iter()
            .map(|n| {
                let mut item = json!({ "name": n.name, "scope": n.scope, "refers_to": n.refers_to, "hidden": n.hidden, "comment": n.comment });
                if let Some(value) = &n.value {
                    item["value"] = json!(value);
                }
                item
            })
            .collect(),
    )
}

/// Whether `name` may be a defined name, by Excel's rules: a letter, `_` or `\` first, then letters, digits, `_`, `.` or `\`;
/// not `TRUE`, `FALSE`, `R` or `C`; and not a cell reference in A1 or R1C1 style. Non-ASCII letters are allowed.
pub(crate) fn valid(name: &str) -> DltResult<()> {
    let first = name.chars().next().ok_or_else(|| invalid("the name is empty"))?;
    if name.chars().count() > 255 {
        return Err(invalid("the name is longer than 255 characters"));
    }
    if !(first.is_alphabetic() || first == '_' || first == '\\') || !name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '\\')) {
        return Err(invalid(format!("the name {name} contains characters that a name cannot use")));
    }
    let upper = name.to_uppercase();
    if matches!(upper.as_str(), "TRUE" | "FALSE" | "R" | "C") || r1c1_like(name) || parse_reference_a1(&upper).is_some() || parse_reference_r1c1(&upper).is_some() {
        return Err(invalid(format!("the name {name} looks like a cell reference")));
    }
    Ok(())
}

/// `R`, `C`, `R1`, `C1`, `R1C1`, `RC`, `R[1]`-style row and column letters that a reference would read as R1C1.
fn r1c1_like(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix('R') {
        let (row, column) = match rest.find('C') {
            Some(at) => (&rest[..at], Some(&rest[at + 1..])),
            None => (rest, None),
        };
        return row.chars().all(|c| c.is_ascii_digit()) && column.is_none_or(|c| c.chars().all(|d| d.is_ascii_digit()));
    }
    upper.strip_prefix('C').is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
}

fn same_name(node: &roxmltree::Node, name: &str, scope: Option<u32>) -> bool {
    node.is_element()
        && node.tag_name().name() == "definedName"
        && node.attribute("name").is_some_and(|n| n.eq_ignore_ascii_case(name))
        && node.attribute("localSheetId").and_then(|v| v.parse::<u32>().ok()) == scope
}

fn fragment(name: &str, scope: Option<u32>, refers_to: &str, hidden: bool, comment: Option<&str>) -> DltResult<String> {
    let mut attributes = format!(r#"name="{}""#, xml::escape_attr(name)?);
    if let Some(scope) = scope {
        attributes.push_str(&format!(r#" localSheetId="{scope}""#));
    }
    if hidden {
        attributes.push_str(r#" hidden="1""#);
    }
    if let Some(comment) = comment.filter(|c| !c.is_empty()) {
        attributes.push_str(&format!(r#" comment="{}""#, xml::escape_attr(comment)?));
    }
    Ok(format!(r#"<definedName xmlns="{NS}" {attributes}>{}</definedName>"#, xml::escape_text(refers_to)?))
}

/// Adds a name. A name that already exists in the same scope is an error.
pub(crate) fn add(package: &mut Package, name: &str, scope: Option<u32>, refers_to: &str, hidden: bool, comment: Option<&str>) -> DltResult<()> {
    valid(name)?;
    if list(package)?.iter().any(|n| n.name.eq_ignore_ascii_case(name) && n.scope == scope) {
        return Err(invalid(format!("the name {name} already exists")));
    }
    let text = fragment(name, scope, refers_to, hidden, comment)?;
    let updated = {
        let bytes = package.part(BOOK)?;
        let book = sheet::document(bytes)?;
        xml::apply_checked(bytes, vec![insert_defined_name(bytes, book.root_element(), &text)?])?
    };
    package.set_part(BOOK, updated)?;
    Ok(())
}

/// The edit that adds the `definedName` element `fragment` to the workbook part `bytes` (whose root is `root`): at the end
/// of its `definedNames`, or in a new `definedNames` at its place in the CT_Workbook order.
pub(crate) fn insert_defined_name(bytes: &[u8], root: roxmltree::Node<'_, '_>, fragment: &str) -> DltResult<xml::Splice> {
    match root.children().find(|n| n.is_element() && n.tag_name().name() == "definedNames") {
        Some(defined) => xml::insert_child(bytes, &defined.range(), None, fragment),
        None => {
            let before = root.children().find(|n| n.is_element() && AFTER_DEFINED.contains(&n.tag_name().name())).map(|n| n.range().start);
            xml::insert_child(bytes, &root.range(), before, &format!(r#"<definedNames xmlns="{NS}">{fragment}</definedNames>"#))
        }
    }
}

/// Changes the name `name` in `scope`. A new name is renamed everywhere: in the formulas of every sheet and in the other
/// names that use it.
pub(crate) fn edit(package: &mut Package, (name, scope): (&str, Option<u32>), (new_name, new_scope): (&str, Option<u32>), refers_to: &str, hidden: bool, comment: Option<&str>) -> DltResult<()> {
    valid(new_name)?;
    let existing = list(package)?;
    if !existing.iter().any(|n| n.name.eq_ignore_ascii_case(name) && n.scope == scope) {
        return Err(invalid(format!("the name {name} does not exist")));
    }
    if (!name.eq_ignore_ascii_case(new_name) || scope != new_scope) && existing.iter().any(|n| n.name.eq_ignore_ascii_case(new_name) && n.scope == new_scope) {
        return Err(invalid(format!("the name {new_name} already exists")));
    }
    if !name.eq_ignore_ascii_case(new_name) {
        rename_everywhere(package, name, new_name)?;
    }
    let text = fragment(new_name, new_scope, refers_to, hidden, comment)?;
    let updated = {
        let bytes = package.part(BOOK)?;
        let book = sheet::document(bytes)?;
        let node = book.descendants().find(|n| same_name(n, name, scope)).ok_or_else(|| invalid("the name does not exist"))?;
        xml::apply_checked(bytes, vec![xml::replace_element(&node.range(), &text)])?
    };
    package.set_part(BOOK, updated)?;
    Ok(())
}

/// Deletes the name `name` in `scope`. Formulas that use it keep the name, which then evaluates to #NAME?, as in Excel.
pub(crate) fn delete(package: &mut Package, name: &str, scope: Option<u32>) -> DltResult<()> {
    let updated = {
        let bytes = package.part(BOOK)?;
        let book = sheet::document(bytes)?;
        let node = book.descendants().find(|n| same_name(n, name, scope)).ok_or_else(|| invalid("the name does not exist"))?;
        xml::apply_checked(bytes, vec![xml::remove_element(&node.range())])?
    };
    package.set_part(BOOK, updated)?;
    Ok(())
}

/// Replaces the identifier `old` (any case) with `new` in a formula. String literals, sheet names, function names and
/// cell references are left as they are.
pub(crate) fn rename_in_formula(formula: &str, old: &str, new: &str) -> String {
    let chars: Vec<char> = formula.chars().collect();
    let mut out = String::with_capacity(formula.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            // A string literal or a quoted sheet name: copy to the closing quote (a doubled quote stays inside).
            let start = i;
            i += 1;
            while i < chars.len() {
                if chars[i] == c {
                    if i + 1 < chars.len() && chars[i + 1] == c {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.extend(&chars[start..i]);
        } else if c.is_alphabetic() || c == '_' || c == '\\' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '.' | '\\')) {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            let next = chars.get(i).copied();
            if token.eq_ignore_ascii_case(old) && !matches!(next, Some('(' | '!')) {
                out.push_str(new);
            } else {
                out.push_str(&token);
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// Rewrites every formula of the workbook and every other name that uses the name `old`.
fn rename_everywhere(package: &mut Package, old: &str, new: &str) -> DltResult<()> {
    for part in sheet::parts(package)? {
        if sheet::part_kind(package, &part)? != "worksheet" {
            continue;
        }
        let updated = {
            let bytes = package.part(&part)?;
            let doc = sheet::document(bytes)?;
            let mut edits = Vec::new();
            for f in doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "f") {
                let Some(text) = f.text() else { continue };
                let rewritten = rename_in_formula(text, old, new);
                if rewritten != text {
                    edits.push(xml::set_text(bytes, &f.range(), &rewritten)?);
                }
            }
            if edits.is_empty() { None } else { Some(xml::apply_checked(bytes, edits)?) }
        };
        if let Some(updated) = updated {
            package.set_part(&part, updated)?;
        }
    }
    let updated = {
        let bytes = package.part(BOOK)?;
        let book = sheet::document(bytes)?;
        let mut edits = Vec::new();
        for node in book.descendants().filter(|n| n.is_element() && n.tag_name().name() == "definedName") {
            let Some(text) = node.text() else { continue };
            let rewritten = rename_in_formula(text, old, new);
            if rewritten != text {
                edits.push(xml::set_text(bytes, &node.range(), &rewritten)?);
            }
        }
        if edits.is_empty() { None } else { Some(xml::apply_checked(bytes, edits)?) }
    };
    if let Some(updated) = updated {
        package.set_part(BOOK, updated)?;
    }
    Ok(())
}

/// The name Excel makes from a text label: each character a name cannot use becomes `_`, then the trailing `_` are dropped
/// ("Tax%" is "Tax", "Price (USD) total" is "Price__USD__total"). A label that starts with a digit or reads as a cell
/// reference gets a `_` in front ("2024 sales" is "_2024_sales", "R1" is "_R1"). `None` when nothing usable is left.
pub(crate) fn name_from_label(label: &str) -> Option<String> {
    let mut name: String = label
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '_' | '.' | '\\') { c } else { '_' })
        .collect();
    while name.ends_with('_') {
        name.pop();
    }
    if name.is_empty() {
        return None;
    }
    let upper = name.to_uppercase();
    if name.starts_with(|c: char| c.is_ascii_digit()) || r1c1_like(&name) || parse_reference_a1(&upper).is_some() || parse_reference_r1c1(&upper).is_some() {
        name.insert(0, '_');
    }
    valid(&name).ok().map(|_| name)
}


/// 선택 영역에서 만들기: one workbook name per label, referring to the cells the label names. `flags` are top row,
/// left column, bottom row and right column. A name that exists is replaced.
pub(crate) fn from_selection(package: &mut Package, model: &Model, sheet_index: usize, sheet_name: &str, range: &str, flags: [bool; 4]) -> DltResult<()> {
    let ((r1, c1), (r2, c2)) = sheet::bounds(range)?;
    let sheet_ref = crate::tabs::quoted(sheet_name);
    // Only text cells are labels: a number, a boolean or an empty cell makes no name.
    let label = |r: i32, c: i32| -> DltResult<Option<String>> {
        Ok(match model.get_cell_value_by_index(sheet_index as u32, r, c).map_err(invalid)? {
            CellValue::String(text) => Some(text),
            _ => None,
        })
    };
    let column = |c: i32| number_to_column(c).ok_or_else(|| invalid("invalid column"));
    let mut made: Vec<(String, String)> = Vec::new();
    let [top, left, bottom, right] = flags;
    if (top || bottom) && r2 > r1 {
        for c in c1..=c2 {
            for (row_label, first, last) in [(top.then_some(r1), r1 + 1, r2), (bottom.then_some(r2), r1, r2 - 1)] {
                let Some(row_label) = row_label else { continue };
                let Some(text) = label(row_label, c)? else { continue };
                let (name, col) = (name_from_label(&text), column(c)?);
                if let (Some(name), true) = (name, first <= last) {
                    made.push((name, format!("{sheet_ref}!${col}${first}:${col}${last}")));
                }
            }
        }
    }
    if (left || right) && c2 > c1 {
        for r in r1..=r2 {
            for (col_label, first, last) in [(left.then_some(c1), c1 + 1, c2), (right.then_some(c2), c1, c2 - 1)] {
                let Some(col_label) = col_label else { continue };
                let Some(text) = label(r, col_label)? else { continue };
                let name = name_from_label(&text);
                if let (Some(name), true) = (name, first <= last) {
                    made.push((name, format!("{sheet_ref}!${}${r}:${}${r}", column(first)?, column(last)?)));
                }
            }
        }
    }
    for (name, refers_to) in made {
        if list(package)?.iter().any(|n| n.name.eq_ignore_ascii_case(&name) && n.scope.is_none()) {
            delete(package, &name, None)?;
        }
        add(package, &name, None, &refers_to, false, None)?;
    }
    Ok(())
}

/// The largest array whose 값 lists every element; a larger one shows `{...}`. Ranges have the same limit on the desktop
/// (measured, `LIST_CELL_LIMIT` in defined_names.rs); arrays the engine computes are assumed to follow it.
const ARRAY_CELL_LIMIT: i64 = 100_000;
const LAST_ROW: i32 = 1_048_576;
const LAST_COLUMN: i32 = 16_384;

/// Whether the desktop leaves a name's 값 to the engine. `name_value` (defined_names.rs) shows the text of a text constant, a
/// number, a formula with a function, a parenthesis or a percent sign (`{...}`), a 3-D reference (`{...}`) and a reference to
/// a cell or a range of a sheet that exists. Any other formula (`TaxRate*100`, `1/0`, `"a"&"b"`) is the engine's.
pub(crate) fn engine_needed(refers_to: &str, sheets: &[String]) -> bool {
    let text = refers_to.trim();
    if text_constant(text).is_some() || is_number_literal(text) || is_array_formula(text) {
        return false;
    }
    let Some((sheet_part, address)) = text.rsplit_once('!') else { return true };
    if sheet_part.contains(':') {
        return false;
    }
    let sheet = sheet_part.trim_matches('\'').replace("''", "'");
    !(is_range(&address.replace('$', "")) && sheets.contains(&sheet))
}

/// One formula name in the scratch sheet: its formula text as the engine evaluates it, at `value`, and ROWS and COLUMNS of it at
/// `rows` and `columns`.
struct Probe {
    index: usize,
    formula: String,
    value: (i32, i32),
    rows: (i32, i32),
    columns: (i32, i32),
}

/// Where `evaluate` writes its scratch cells: the scratch sheet, and every cell it writes.
#[derive(Default)]
struct Scratch {
    sheet: Option<u32>,
    cells: Vec<(u32, i32, i32)>,
}

/// The column of the scratch sheet where the arrays are written, right of the probe columns (1 to 3).
const ARRAY_COLUMN: i32 = 5;
/// How many names one formula name may expand into, in all (a name read by many names is expanded each time).
const EXPANSIONS: usize = 1_000;

/// Sets `value` of each name that `engine_needed` picks, as Excel's 이름 관리자 shows it.
///
/// The formulas are evaluated in `model`, the calculation model the caller has read the sheets from and saves nothing from
/// again. Every such formula is evaluated on one scratch sheet, which has no names of its own, so a name formula sees the
/// workbook's names and the sheets' cells, and a sheet's own names only through the sheet's name (`Sheet2!Local_Total`): what
/// Excel does (measured in `testdata/06_sheet_scoped_names_truth.json`). Names that a formula reads are put into it first
/// (`expand_name`). No cell of a sheet the file has is written, so its far corner holds what the file holds. Beside each formula,
/// ROWS and COLUMNS of it give the size of its result. A single value is read from its cell. An array is written as an array
/// formula over an area of that size and read element by element. The model is evaluated once for the values and once more when an
/// array has to be written, and not at all when no name needs the engine. Afterwards each cell written is removed and the scratch
/// sheet is deleted, so the model holds the cells the file gave it again.
pub(crate) fn engine_values(model: &mut Model<'_>, rows: &mut [DefinedName]) -> DltResult<()> {
    let mut scratch = Scratch::default();
    evaluate(model, rows, &mut scratch);
    model.set_live_sheet(None);
    for (sheet, row, column) in scratch.cells {
        if let Ok(worksheet) = model.workbook.worksheet_mut(sheet) {
            worksheet.sheet_data.remove_cell(row, column);
        }
    }
    if let Some(sheet) = scratch.sheet {
        // The scratch sheet was added last, so the sheets before it keep their indices.
        let _ = model.delete_sheet(sheet);
    }
    Ok(())
}

fn evaluate(model: &mut Model<'_>, rows: &mut [DefinedName], scratch: &mut Scratch) {
    let sheets: Vec<String> = model.get_worksheets_properties().into_iter().map(|p| p.name).collect();
    let pending: Vec<usize> = (0..rows.len()).filter(|&i| engine_needed(&rows[i].refers_to, &sheets)).collect();
    if pending.is_empty() {
        return;
    }
    let names = rows.to_vec();
    let sheet = *scratch.sheet.get_or_insert_with(|| model.new_sheet().1);
    // A name's value is what its formula reads now, also where it reads a loop: the probes are live (`set_live_sheet`).
    model.set_live_sheet(Some(sheet));
    let mut probes: Vec<Probe> = Vec::new();
    for (position, index) in pending.into_iter().enumerate() {
        let row = position as i32 + 1;
        let (value, rows_at, columns_at) = ((row, 1), (row, 2), (row, 3));
        scratch.cells.extend([value, rows_at, columns_at].map(|(r, c)| (sheet, r, c)));
        probes.push(Probe { index, formula: expand_name(&names, index, &sheets), value, rows: rows_at, columns: columns_at });
    }
    let mut live: Vec<Probe> = Vec::new();
    for probe in probes {
        let written = [(probe.value, format!("={}", probe.formula)), (probe.rows, format!("=ROWS({})", probe.formula)), (probe.columns, format!("=COLUMNS({})", probe.formula))]
            .into_iter()
            .all(|((row, column), text)| model.set_user_input(sheet, row, column, text).is_ok());
        if written {
            live.push(probe);
        }
    }
    model.evaluate();
    let special = live.iter().any(|probe| {
        let formula = probe.formula.to_ascii_uppercase();
        formula.contains("AGGREGATE(") || formula.contains("DOLLAR(")
    });
    if special { crate::special::apply_sheet(model, sheet); }
    let mut arrays: Vec<(Probe, i32, i32)> = Vec::new();
    for probe in live {
        let (height, width) = (count_at(model, sheet, probe.rows), count_at(model, sheet, probe.columns));
        match (height, width) {
            (Some(height), Some(width)) if height * width > 1 => {
                if height * width > ARRAY_CELL_LIMIT {
                    rows[probe.index].value = Some("{...}".into());
                } else {
                    arrays.push((probe, height as i32, width as i32));
                }
            }
            _ => rows[probe.index].value = Some(cell_text(model, sheet, probe.value.0, probe.value.1, false)),
        }
    }
    if arrays.is_empty() {
        return;
    }
    // The arrays stack down the scratch sheet from its top, one after the other, in the array column.
    let mut top = 1;
    let mut areas: Vec<(usize, i32, i32, i32)> = Vec::new();
    for (probe, height, width) in arrays {
        let fits = top + height - 1 <= LAST_ROW && ARRAY_COLUMN + width - 1 <= LAST_COLUMN;
        if !fits {
            rows[probe.index].value = Some("{...}".into());
            continue;
        }
        let formula = format!("={}", probe.formula);
        scratch.cells.extend((top..top + height).flat_map(|row| (ARRAY_COLUMN..ARRAY_COLUMN + width).map(move |column| (sheet, row, column))));
        if model.set_user_array_formula(sheet, top, ARRAY_COLUMN, width, height, &formula).is_ok() {
            areas.push((probe.index, top, height, width));
        }
        top += height;
    }
    if areas.is_empty() {
        return;
    }
    model.evaluate();
    if special { crate::special::apply_sheet(model, sheet); }
    for (index, top, height, width) in areas {
        let lines: Vec<String> = (0..height)
            .map(|r| (0..width).map(|c| cell_text(model, sheet, top + r, ARRAY_COLUMN + c, true)).collect::<Vec<_>>().join(","))
            .collect();
        rows[index].value = Some(format!("{{{}}}", lines.join(";")));
    }
}

/// The formula of the name at `index`, as the scratch sheet evaluates it. The scratch sheet has no names of its own, and the engine
/// does not read a name whose formula is an expression inside another formula, so each name the formula reads is put in its place,
/// in parentheses, where `targets` binds it. A name that leads back to itself is #NAME? (measured: `SelfRef = SelfRef+1`). A name
/// that is not bound stays as it is, and the scratch sheet reads it as #NAME?.
fn expand_name(names: &[DefinedName], index: usize, sheets: &[String]) -> String {
    let targets = targets(names, sheets);
    let mut stack = vec![(names[index].scope, names[index].name.to_uppercase())];
    let mut budget = EXPANSIONS;
    expand(index, names, &targets, &mut stack, &mut budget)
}

/// A relative defined name starts at A1. Unlike copying a cell, its coordinates wrap at both sheet edges.
fn wrapped_formula(body: &str, row: i32, column: i32) -> Option<String> {
    use ironcalc::base::expressions::{lexer::util::get_tokens, token::TokenType, types::ParsedReference};
    let mut wrapped = false;
    let mut address = |p: ParsedReference| {
        let r = p.row + if p.absolute_row { 0 } else { row - 1 };
        let c = p.column + if p.absolute_column { 0 } else { column - 1 };
        wrapped |= r > 1_048_576 || c > 16_384;
        let r = (r - 1).rem_euclid(1_048_576) + 1;
        let c = (c - 1).rem_euclid(16_384) + 1;
        format!("{}{r}", crate::sqref::column_letters(c))
    };
    let mut chars: Vec<_> = body.chars().collect();
    for token in get_tokens(body).into_iter().rev() {
        let (sheet, reference) = match token.token {
            TokenType::Reference { sheet, row, column, absolute_row, absolute_column } =>
                (sheet, address(ParsedReference { row, column, absolute_row, absolute_column })),
            TokenType::Range { sheet, left, right } => (sheet, format!("{}:{}", address(left), address(right))),
            _ => continue,
        };
        let prefix = sheet.map(|name| format!("{}!", crate::tabs::quoted(&name))).unwrap_or_default();
        let range = token.start as usize..token.end as usize;
        chars.get(range.clone())?;
        chars.splice(range, prefix.chars().chain(reference.chars()));
    }
    wrapped.then(|| chars.into_iter().collect())
}

pub(super) fn reads_name(formula: &str) -> bool {
    pieces(formula).iter().any(|p| matches!(p, Piece::Name { .. }))
}

/// Adjust only the calculation copy. A qualified name must exist in the named sheet's scope.
pub(super) fn cell_formula(formula: &str, sheet: usize, row: i32, column: i32, sheets: &[String], names: &[DefinedName]) -> Option<String> {
    if names.is_empty() || formula.contains('[') { return None; }
    let mut out = String::new();
    let mut changed = false;
    for piece in pieces(formula) {
        match piece {
            Piece::Text(text) => out.push_str(&text),
            Piece::Name { sheet: qualifier, name, raw } => {
                let scope = match &qualifier {
                    Some(q) => sheets.iter().position(|s| s.eq_ignore_ascii_case(q))?,
                    None => sheet,
                };
                let local = names.iter().find(|n| n.scope == Some(scope as u32) && n.name.eq_ignore_ascii_case(&name));
                let global = names.iter().find(|n| n.scope.is_none() && n.name.eq_ignore_ascii_case(&name));
                if qualifier.is_some() && local.is_none() && global.is_some() {
                    out.push_str("#NAME?");
                    changed = true;
                } else if let Some(body) = local.or(global).and_then(|n| wrapped_formula(&n.refers_to, row, column)) {
                    out.push_str(&format!("({body})"));
                    changed = true;
                } else {
                    out.push_str(&raw);
                }
            }
        }
    }
    changed.then_some(out)
}

/// Defined names that can introduce a special call into a cell's calculation formula.
pub(crate) struct SpecialNames {
    lookup: std::collections::HashMap<(Option<u32>, String), usize>,
    sheets: Vec<String>,
    expanded: Vec<Option<String>>,
}

pub(crate) fn special_names(package: &Package) -> DltResult<Option<SpecialNames>> {
    let book = package.part(BOOK)?;
    if ![b"AGGREGATE(".as_slice(), b"DOLLAR(".as_slice()].iter().any(|needle| book.windows(needle.len()).any(|text| text.eq_ignore_ascii_case(needle))) {
        return Ok(None);
    }
    let names = list(package)?;
    if !names.iter().any(|name| crate::special::has_calls(&name.refers_to)) { return Ok(None); }
    let sheets = sheet_names(package)?;
    let targets = targets(&names, &sheets);
    let expanded = names.iter().enumerate().map(|(index, name)| {
        let mut stack = vec![(name.scope, name.name.to_uppercase())];
        let mut budget = EXPANSIONS;
        let formula = expand(index, &names, &targets, &mut stack, &mut budget);
        crate::special::has_calls(&formula).then_some(formula)
    }).collect();
    let lookup = names.iter().enumerate().map(|(index, name)| ((name.scope, name.name.to_ascii_uppercase()), index)).collect();
    Ok(Some(SpecialNames { lookup, sheets, expanded }))
}

impl SpecialNames {
    pub(crate) fn expand_cell(&self, formula: &str, sheet: u32, row: i32, column: i32) -> DltResult<Option<String>> {
        let mut output = String::new();
        let mut changed = false;
        for piece in pieces(formula) {
            match piece {
                Piece::Text(text) => output.push_str(&text),
                Piece::Name { sheet: qualifier, name, raw } => {
                    let scope = match qualifier {
                        Some(ref qualifier) => self.sheets.iter().position(|s| s.eq_ignore_ascii_case(qualifier)).map(|index| index as u32),
                        None => Some(sheet),
                    };
                    let upper = name.to_ascii_uppercase();
                    let found = scope.and_then(|scope| self.lookup.get(&(Some(scope), upper.clone()))
                        .or_else(|| if qualifier.is_none() { self.lookup.get(&(None, upper)) } else { None }).copied());
                    if let Some(expanded) = found.and_then(|index| self.expanded[index].as_ref()) {
                        output.push('(');
                        output.push_str(&crate::refshift::translate(expanded, i64::from(row - 1), i64::from(column - 1))?);
                        output.push(')');
                        changed = true;
                    } else {
                        output.push_str(&raw);
                    }
                }
            }
        }
        Ok(changed.then_some(output))
    }
}

/// The formula of the name `owner`, with the names it reads in place (see `expand_name`).
fn expand(owner: usize, names: &[DefinedName], targets: &[Vec<Option<usize>>], stack: &mut Vec<(Option<u32>, String)>, budget: &mut usize) -> String {
    let mut out = String::new();
    for (position, piece) in pieces(&names[owner].refers_to).into_iter().enumerate() {
        let raw = match piece {
            Piece::Text(text) => {
                out.push_str(&text);
                continue;
            }
            Piece::Name { raw, .. } => raw,
        };
        let Some(found) = targets[owner][position].filter(|_| *budget > 0) else {
            out.push_str(&raw);
            continue;
        };
        *budget -= 1;
        let key = (names[found].scope, names[found].name.to_uppercase());
        if stack.contains(&key) {
            out.push_str("#NAME?");
            continue;
        }
        stack.push(key);
        let inner = expand(found, names, targets, stack, budget);
        stack.pop();
        out.push('(');
        out.push_str(&inner);
        out.push(')');
    }
    out
}

/// Which name each reference of each formula name reads, by index into `names`: `targets[owner][k]` is the name that the `k`-th
/// piece of the formula of `owner` reads, None for text and for a reference that is not bound. Excel binds the references in the
/// order the names are listed, as it reads the file (measured: `testdata/07_local_name_binding_truth.json`). A reference with no
/// sheet reads the workbook name of that name when there is one. Otherwise its first reference in the list stays unbound (#NAME?),
/// and each later one reads the local name of the lowest-numbered sheet among the local names of that name listed before the
/// formula, or stays unbound when there is none. A reference with a sheet reads the local name of that sheet.
fn targets(names: &[DefinedName], sheets: &[String]) -> Vec<Vec<Option<usize>>> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    names
        .iter()
        .enumerate()
        .map(|(owner, name)| {
            pieces(&name.refers_to)
                .into_iter()
                .map(|piece| {
                    let Piece::Name { sheet, name: read, .. } = piece else { return None };
                    match sheet {
                        Some(sheet) => {
                            let index = sheets.iter().position(|s| s.eq_ignore_ascii_case(&sheet))? as u32;
                            names.iter().position(|c| c.scope == Some(index) && c.name.eq_ignore_ascii_case(&read))
                        }
                        None => {
                            let first = seen.insert(read.to_uppercase());
                            if let Some(workbook) = names.iter().position(|c| c.scope.is_none() && c.name.eq_ignore_ascii_case(&read)) {
                                return Some(workbook);
                            }
                            if first {
                                return None;
                            }
                            names[..owner]
                                .iter()
                                .enumerate()
                                .filter(|(_, c)| c.scope.is_some() && c.name.eq_ignore_ascii_case(&read))
                                .min_by_key(|(_, c)| c.scope)
                                .map(|(i, _)| i)
                        }
                    }
                })
                .collect()
        })
        .collect()
}

/// The calculation copy of a workbook with the name formulas bound as Excel binds them when it opens the file (`targets`). An
/// unqualified reference that reads a local name is written with that name's sheet, so `Local_Total*2` on the workbook reads
/// `Sheet2!Local_Total*2` (measured: `testdata/07_local_name_binding_truth.json`). Excel saves that form as well (measured with a
/// copy of `testdata/06_sheet_scoped_names.xlsx`); the saved package keeps the stored text, since both forms bind to the same value.
/// Returns whether the calculation copy changed.
pub(crate) fn bind_for_calculation(package: &mut Package, tables: &[crate::table_refs::TableInfo]) -> DltResult<bool> {
    let rows = list(package)?;
    let sheets = sheet_names(package)?;
    let mut bound = bound_formulas(&rows, &sheets);
    for (name, formula) in rows.iter().zip(&mut bound) {
        let text = formula.as_deref().unwrap_or(&name.refers_to);
        if let Some(expanded) = crate::table_refs::for_calculation(text, tables, "", 0, 0) {
            *formula = Some(expanded);
        }
    }
    if bound.iter().all(Option::is_none) {
        return Ok(false);
    }
    let edited = {
        let bytes = package.part(BOOK)?;
        let book = sheet::document(bytes)?;
        // The same names `list` reads, in the same order.
        let elements: Vec<_> = book
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "definedName")
            .filter(|n| n.attribute("name").is_some_and(|name| !name.starts_with("_xlnm.")))
            .collect();
        let mut edits = Vec::new();
        for (node, formula) in elements.iter().zip(&bound) {
            if let Some(formula) = formula {
                edits.push(xml::set_text(bytes, &node.range(), formula)?);
            }
        }
        xml::apply_checked(bytes, edits)?
    };
    package.set_part(BOOK, edited)?;
    Ok(true)
}

/// The sheet names in workbook order: the index of a sheet is the `localSheetId` of its local names.
fn sheet_names(package: &Package) -> DltResult<Vec<String>> {
    let book = sheet::document(package.part(BOOK)?)?;
    Ok(book
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "sheet")
        .filter_map(|n| n.attribute("name").map(str::to_owned))
        .collect())
}

/// The formula of each name with a reference that `targets` binds to a local name, written with that name's sheet; `None` when the
/// formula stays as written. A workbook name stays as written, and so does a reference that stays unbound.
fn bound_formulas(names: &[DefinedName], sheets: &[String]) -> Vec<Option<String>> {
    let targets = targets(names, sheets);
    names
        .iter()
        .enumerate()
        .map(|(owner, name)| {
            if name.refers_to.strip_suffix("!#REF!").is_some_and(|prefix| sheets.iter().any(|sheet| {
                prefix.eq_ignore_ascii_case(sheet) || prefix.eq_ignore_ascii_case(&crate::tabs::quoted(sheet))
            })) {
                return Some("#REF!".into());
            }
            let mut changed = false;
            let mut text = String::new();
            for (position, piece) in pieces(&name.refers_to).into_iter().enumerate() {
                match piece {
                    Piece::Text(plain) => text.push_str(&plain),
                    Piece::Name { sheet: None, raw, .. } => {
                        let local = targets[owner][position].and_then(|found| names[found].scope).and_then(|scope| sheets.get(scope as usize));
                        match local {
                            Some(sheet) => {
                                changed = true;
                                text.push_str(&format!("{}!{raw}", crate::tabs::quoted(sheet)));
                            }
                            None => text.push_str(&raw),
                        }
                    }
                    Piece::Name { raw, .. } => text.push_str(&raw),
                }
            }
            changed.then_some(text)
        })
        .collect()
}

/// The formula as Excel stores a typed one (measured in the Name Manager dialog: `testdata/08_typed_name_truth.json`). A cell
/// reference with no sheet is qualified with the active sheet: `B2*2` is `Sheet1!B2*2`, `$B$2` is `Sheet1!$B$2` and `B2:B4` is
/// `Sheet1!B2:B4`. A name with no sheet is qualified with it only when that sheet has a local name of that name: `TaxRate*100` on
/// Sheet1, which has a local TaxRate, is `Sheet1!TaxRate*100`, and on Sheet2, which has none, it stays as typed. The scope of the new
/// name does not change the qualifier. `active` is the zero-based index of the sheet the Name Manager was opened on.
pub(crate) fn stored_formula(package: &Package, model: &Model<'_>, active: usize, refers_to: &str) -> DltResult<String> {
    let sheet = model.get_worksheets_properties().get(active).map(|p| p.name.clone()).ok_or_else(|| invalid("unknown worksheet"))?;
    let locals: Vec<String> = list(package)?.into_iter().filter(|n| n.scope == Some(active as u32)).map(|n| n.name).collect();
    let qualified = qualify(refers_to, &sheet, &|name| locals.iter().any(|local| local.eq_ignore_ascii_case(name)));
    Ok(crate::xlfn::with_prefixes(&qualified))
}

/// `text` with the sheet qualifier on each reference that has none (see `stored_formula`). `has_local` tells whether the sheet has a
/// local name of the given name. A reference that is already qualified is copied as written.
fn qualify(text: &str, sheet: &str, has_local: &dyn Fn(&str) -> bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let prefix = format!("{}!", crate::tabs::quoted(sheet));
    let mut out = String::new();
    // True right after a cell reference, while only `:` has come since: the cell after the `:` is the end of the same range.
    let mut after_cell = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let qualifier_end = match c {
            '\'' => Some(quoted_end(&chars, i, '\'')),
            c if is_name_start(c) || c == '$' => Some(token_end(&chars, i)),
            _ => None,
        };
        if let Some(end) = qualifier_end.filter(|&end| chars.get(end) == Some(&'!')) {
            let target_end = token_end(&chars, end + 1);
            let target: String = chars[end + 1..target_end].iter().collect();
            out.extend(&chars[i..target_end]);
            after_cell = is_cell(&target.replace('$', ""));
            i = target_end;
            continue;
        }
        let skip = match c {
            '"' => quoted_end(&chars, i, '"'),
            '\'' => quoted_end(&chars, i, '\''),
            '[' => bracket_end(&chars, i),
            '#' => error_end(&chars, i),
            c if c.is_ascii_digit() => number_end(&chars, i),
            _ => i,
        };
        if skip > i {
            out.extend(&chars[i..skip]);
            after_cell = false;
            i = skip;
            continue;
        }
        if !(is_name_start(c) || c == '$') {
            after_cell = after_cell && c == ':';
            out.push(c);
            i += 1;
            continue;
        }
        let end = token_end(&chars, i);
        let token: String = chars[i..end].iter().collect();
        let bare = token.replace('$', "");
        let word = chars.get(end) != Some(&'(') && !bare.eq_ignore_ascii_case("TRUE") && !bare.eq_ignore_ascii_case("FALSE");
        if word && is_cell(&bare) {
            if !after_cell {
                out.push_str(&prefix);
            }
            after_cell = true;
        } else {
            if word && bare.chars().next().is_some_and(is_name_start) && has_local(&bare) {
                out.push_str(&prefix);
            }
            after_cell = false;
        }
        out.push_str(&token);
        i = end;
    }
    out
}

/// The index after the name, cell reference or `$`-marked reference that starts at `start`.
fn token_end(chars: &[char], start: usize) -> usize {
    let mut i = start;
    while i < chars.len() && (is_name_char(chars[i]) || chars[i] == '$') {
        i += 1;
    }
    i
}

/// A piece of a formula's text: a name it reads, with the sheet its `Sheet!` qualifier names (if any) and the text as written, or
/// any other text.
enum Piece {
    Text(String),
    Name { sheet: Option<String>, name: String, raw: String },
}

/// Splits a formula into the names it reads and the other text. Quoted texts, structured references, error values and numbers are
/// text, and so are function names, TRUE and FALSE, cell and column or row references (A1 or R1C1), and identifiers next to `$` or `:`.
fn pieces(text: &str) -> Vec<Piece> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<Piece> = Vec::new();
    let mut plain = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let skip = match c {
            '"' => quoted_end(&chars, i, '"'),
            '[' => bracket_end(&chars, i),
            '#' => error_end(&chars, i),
            c if c.is_ascii_digit() => number_end(&chars, i),
            _ => i,
        };
        if skip > i {
            plain.extend(&chars[i..skip]);
            i = skip;
            continue;
        }
        // The sheet qualifier, when there is one: a quoted sheet name or a name, followed by `!`.
        let (sheet, start) = if c == '\'' {
            let end = quoted_end(&chars, i, '\'');
            if chars.get(end) != Some(&'!') {
                plain.extend(&chars[i..end]);
                i = end;
                continue;
            }
            (Some(chars[i + 1..end - 1].iter().collect::<String>().replace("''", "'")), end + 1)
        } else if is_name_start(c) {
            let end = name_end(&chars, i);
            if chars.get(end) == Some(&'!') {
                (Some(chars[i..end].iter().collect::<String>()), end + 1)
            } else {
                (None, i)
            }
        } else {
            plain.push(c);
            i += 1;
            continue;
        };
        if start >= chars.len() || !is_name_start(chars[start]) {
            let stop = start.min(chars.len());
            plain.extend(&chars[i..stop]);
            i = stop;
            continue;
        }
        let end = name_end(&chars, start);
        let ident: String = chars[start..end].iter().collect();
        let after = chars.get(end).copied();
        let before = if sheet.is_none() && i > 0 { chars.get(i - 1).copied() } else { None };
        let reference = matches!(after, Some('(' | '[' | '$' | ':' | '!'))
            || matches!(before, Some('$' | ':'))
            || (sheet.is_none() && (ident.eq_ignore_ascii_case("TRUE") || ident.eq_ignore_ascii_case("FALSE")))
            || is_cell(&ident)
            || r1c1_like(&ident);
        if reference {
            plain.extend(&chars[i..end]);
        } else {
            if !plain.is_empty() {
                out.push(Piece::Text(std::mem::take(&mut plain)));
            }
            out.push(Piece::Name { sheet, name: ident, raw: chars[i..end].iter().collect() });
        }
        i = end;
    }
    if !plain.is_empty() {
        out.push(Piece::Text(plain));
    }
    out
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '\\'
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '\\')
}

fn name_end(chars: &[char], start: usize) -> usize {
    let mut i = start;
    while i < chars.len() && is_name_char(chars[i]) {
        i += 1;
    }
    i
}

/// The index after the quoted text that starts at `start` (a doubled quote inside it is one quote); the end of the text if unclosed.
fn quoted_end(chars: &[char], start: usize, quote: char) -> usize {
    let mut i = start + 1;
    while i < chars.len() {
        if chars[i] == quote {
            if chars.get(i + 1) == Some(&quote) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    chars.len()
}

/// The index after the structured reference (`[...]`, nested brackets counted) that starts at `start`.
fn bracket_end(chars: &[char], start: usize) -> usize {
    let mut depth = 0i32;
    for (offset, c) in chars[start..].iter().enumerate() {
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return start + offset + 1;
                }
            }
            _ => {}
        }
    }
    chars.len()
}

/// The index after the error value (`#NAME?`, `#DIV/0!`, ...) that starts at `start`; `start` itself when none starts there.
fn error_end(chars: &[char], start: usize) -> usize {
    const ERRORS: [&str; 12] = ["#NULL!", "#DIV/0!", "#VALUE!", "#REF!", "#NAME?", "#NUM!", "#N/A", "#GETTING_DATA", "#SPILL!", "#CALC!", "#CIRC!", "#ERROR!"];
    for error in ERRORS {
        let len = error.chars().count();
        if chars.len() >= start + len && chars[start..start + len].iter().copied().eq(error.chars()) {
            return start + len;
        }
    }
    start
}

/// The index after the number that starts at `start` (digits, a point, and an exponent).
fn number_end(chars: &[char], start: usize) -> usize {
    let mut i = start;
    while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
        i += 1;
    }
    if i < chars.len() && matches!(chars[i], 'E' | 'e') {
        let mut j = i + 1;
        if j < chars.len() && matches!(chars[j], '+' | '-') {
            j += 1;
        }
        if j < chars.len() && chars[j].is_ascii_digit() {
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            i = j;
        }
    }
    i
}

/// The count a probe cell holds (ROWS or COLUMNS of a formula), when it is a whole number of at least 1.
fn count_at(model: &Model<'_>, sheet: u32, (row, column): (i32, i32)) -> Option<i64> {
    match model.get_cell_value_by_index(sheet, row, column) {
        Ok(CellValue::Number(n)) if n >= 1.0 && n.fract() == 0.0 => Some(n as i64),
        _ => None,
    }
}

/// The 값 text of a cell as Excel's 이름 관리자 writes it: a number in General form, TRUE or FALSE, an error or a text as it
/// is. Inside an array (`quoted`) a text is in quotes with a quote inside doubled, and an empty cell is `""`.
fn cell_text(model: &Model<'_>, sheet: u32, row: i32, column: i32, quoted: bool) -> String {
    let is_error = model.get_cell_type(sheet, row, column).is_ok_and(|kind| kind == CellType::ErrorValue);
    match model.get_cell_value_by_index(sheet, row, column) {
        Ok(CellValue::Number(n)) => general_15(n),
        Ok(CellValue::Boolean(b)) => (if b { "TRUE" } else { "FALSE" }).to_owned(),
        Ok(CellValue::String(text)) if is_error => text,
        Ok(CellValue::String(text)) if quoted => format!("\"{}\"", text.replace('"', "\"\"")),
        Ok(CellValue::String(text)) => text,
        _ if quoted => "\"\"".to_owned(),
        _ => String::new(),
    }
}

/// A number in Excel's General format as the 값 column writes it: 15 significant digits, rounded, without trailing zeros.
/// From 1E+15 up and below 0.0001 it is scientific, with E+ or E- and at least two exponent digits (measured: 2^70 is
/// `1.18059162071741E+21`). The rule between 1E+15 and 0.0001 is Excel's General format, not measured here.
fn general_15(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let scientific = format!("{value:.14e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((scientific.as_str(), "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if !(-4..15).contains(&exponent) {
        let sign = if exponent < 0 { '-' } else { '+' };
        return format!("{}E{sign}{:02}", trim_zeros(mantissa), exponent.unsigned_abs());
    }
    let decimals = (14 - exponent).max(0) as usize;
    trim_zeros(&format!("{value:.decimals$}"))
}

/// The text without the zeros after its decimal point, and without the point when nothing follows it.
fn trim_zeros(text: &str) -> String {
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text.to_owned()
    }
}

/// The text of a text constant (`"hello"`), without its quotes; two quotes inside it are one quote. None for other text.
/// The same reading as the desktop's (defined_names.rs `text_constant`).
fn text_constant(text: &str) -> Option<String> {
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '"' && chars.next() != Some('"') {
            return None;
        }
        out.push(c);
    }
    Some(out)
}

/// Whether the text is a plain number (`6.28318`, `-2`, `1E+3`). The same reading as the desktop's (`is_number_literal`).
fn is_number_literal(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')) && text.parse::<f64>().is_ok()
}

/// Whether a formula has a function call, a parenthesis or a percent sign outside its quoted texts and sheet names. The same
/// reading as the desktop's (`is_array_formula`).
fn is_array_formula(text: &str) -> bool {
    let mut quote: Option<char> = None;
    for c in text.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' => quote = Some(c),
                '(' | '%' => return true,
                _ => {}
            },
        }
    }
    false
}

/// Whether the text is one cell (`B2`) or a range (`B2:D9`) in A1 style, read as the desktop reads it (`range_bounds`): each
/// part is a column of one to three letters and a row from 1 to 1048576, and a third part is not looked at.
fn is_range(text: &str) -> bool {
    let mut parts = text.split(':');
    let Some(first) = parts.next() else { return false };
    is_cell(first) && parts.next().is_none_or(is_cell)
}

fn is_cell(text: &str) -> bool {
    let upper = text.trim().to_ascii_uppercase();
    let letters = upper.bytes().take_while(u8::is_ascii_uppercase).count();
    if !(1..=3).contains(&letters) {
        return false;
    }
    let (column, row) = upper.split_at(letters);
    let column = column.bytes().fold(0u32, |n, b| n * 26 + u32::from(b - b'A' + 1));
    row.parse::<u32>().is_ok_and(|row| (1..=1_048_576).contains(&row)) && column <= 16_384
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{blank, read_model};

    fn workbook() -> Package {
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        pkg.set_part(
            "xl/worksheets/sheet1.xml",
            br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>5</v></c><c r="B1"><f>Sales*2</f><v>0</v></c></row></sheetData></worksheet>"#.to_vec(),
        )
        .unwrap();
        pkg
    }

    #[test]
    fn a_named_array_in_a_scalar_cell_uses_its_top_left_value() {
        let mut pkg = workbook();
        add(&mut pkg, "Global4", None, "{1,2,3;4,5,6}", false, None).unwrap();
        let part = "xl/worksheets/sheet1.xml";
        let xml = std::str::from_utf8(pkg.part(part).unwrap()).unwrap().replace("Sales*2", "Global4");
        pkg.set_part(part, xml.into_bytes()).unwrap();
        let model = read_model(&pkg.encode().unwrap()).unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 1, 2).unwrap(), "1");
        assert_eq!(model.get_formatted_cell_value(0, 1, 3).unwrap(), "");
        assert_eq!(ironcalc::base::number_format::format_number(1.0, "GENERAL", "en").text, "1");
    }

    #[test]
    fn a_name_evaluates_against_its_reference() {
        let mut pkg = workbook();
        add(&mut pkg, "Sales", None, "Sheet1!$A$1", false, None).unwrap();
        let model = read_model(&pkg.encode().unwrap()).unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 1, 2).unwrap(), "10");
    }

    #[test]
    fn add_edit_delete_round_trip_and_reject_duplicates() {
        let mut pkg = workbook();
        add(&mut pkg, "Sales", None, "Sheet1!$A$1", false, Some("note")).unwrap();
        assert!(add(&mut pkg, "sales", None, "Sheet1!$A$2", false, None).is_err());
        add(&mut pkg, "Sales", Some(0), "Sheet1!$A$2", true, None).unwrap();
        let names = list(&pkg).unwrap();
        assert_eq!(names.len(), 2);
        assert_eq!(names[0].comment.as_deref(), Some("note"));
        assert!(names[1].hidden);
        edit(&mut pkg, ("Sales", None), ("Sales", None), "Sheet1!$A$3", false, None).unwrap();
        assert_eq!(list(&pkg).unwrap()[0].refers_to, "Sheet1!$A$3");
        delete(&mut pkg, "Sales", Some(0)).unwrap();
        assert_eq!(list(&pkg).unwrap().len(), 1);
    }

    #[test]
    fn rename_updates_formulas_and_other_names() {
        let mut pkg = workbook();
        add(&mut pkg, "Sales", None, "Sheet1!$A$1", false, None).unwrap();
        add(&mut pkg, "Double", None, "Sales*2", false, None).unwrap();
        edit(&mut pkg, ("Sales", None), ("Revenue", None), "Sheet1!$A$1", false, None).unwrap();
        let model = read_model(&pkg.encode().unwrap()).unwrap();
        assert_eq!(model.get_formatted_cell_value(0, 1, 2).unwrap(), "10");
        let names = list(&pkg).unwrap();
        assert_eq!(names.iter().find(|n| n.name == "Double").unwrap().refers_to, "Revenue*2");
    }

    #[test]
    fn rename_leaves_strings_sheet_names_and_functions_alone() {
        assert_eq!(rename_in_formula(r#"=Sales&"Sales"&Sales!A1&SUM(Sales)"#, "Sales", "Rev"), r#"=Rev&"Sales"&Sales!A1&SUM(Rev)"#);
        assert_eq!(rename_in_formula("=sales+'My Sales'!A1", "SALES", "Rev"), "=Rev+'My Sales'!A1");
    }

    #[test]
    fn names_from_labels_follow_excel_rules() {
        // Each expectation is what Excel's Range.CreateNames made from the same label.
        for (label, name) in [
            ("Unit price (USD)", "Unit_price__USD"),
            ("Price (USD) total", "Price__USD__total"),
            ("2024 sales", "_2024_sales"),
            ("Net-profit", "Net_profit"),
            ("Tax%", "Tax"),
            ("a.b", "a.b"),
            ("R1", "_R1"),
            ("C2", "_C2"),
            ("Sales Q1", "Sales_Q1"),
            ("Ünit", "Ünit"),
            ("x)", "x"),
        ] {
            assert_eq!(name_from_label(label).as_deref(), Some(name), "label {label:?}");
        }
        assert_eq!(name_from_label("   "), None);
        assert_eq!(name_from_label("%%"), None);
    }

    #[test]
    fn names_must_not_read_as_references() {
        for bad in ["A1", "TAX1", "tax1", "R1C1", "RC", "R", "C", "TRUE", "false", "R1", "C2"] {
            assert!(valid(bad).is_err(), "{bad} should be refused");
        }
        for good in ["Tax_rate", "Rate", "Cost", "R2D2", "x", "Ünit", "a.b"] {
            assert!(valid(good).is_ok(), "{good} should be allowed");
        }
    }

    fn sheet_with(rows: &str) -> Package {
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        pkg.set_part(
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>"#).into_bytes(),
        )
        .unwrap();
        pkg
    }

    fn made(pkg: &Package) -> Vec<(String, String)> {
        let mut names: Vec<(String, String)> = list(pkg).unwrap().into_iter().map(|n| (n.name, n.refers_to)).collect();
        names.sort();
        names
    }

    #[test]
    fn create_from_the_top_row_matches_excel() {
        let mut pkg = sheet_with(concat!(
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>Unit price (USD)</t></is></c><c r="B1" t="inlineStr"><is><t>Qty</t></is></c></row>"#,
            r#"<row r="2"><c r="A2"><v>3</v></c><c r="B2"><v>4</v></c></row>"#,
            r#"<row r="3"><c r="A3"><v>5</v></c><c r="B3"><v>6</v></c></row>"#,
        ));
        let model = read_model(&pkg.encode().unwrap()).unwrap();
        from_selection(&mut pkg, &model, 0, "Sheet1", "A1:B3", [true, false, false, false]).unwrap();
        assert_eq!(made(&pkg), vec![("Qty".into(), "Sheet1!$B$2:$B$3".into()), ("Unit_price__USD".into(), "Sheet1!$A$2:$A$3".into())]);
    }

    #[test]
    fn create_from_the_left_column_skips_numeric_labels() {
        let mut pkg = sheet_with(concat!(
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>Rate</t></is></c><c r="B1"><v>0.5</v></c><c r="C1"><v>0.6</v></c></row>"#,
            r#"<row r="2"><c r="A2"><v>0.1</v></c><c r="B2"><v>7</v></c><c r="C2"><v>8</v></c></row>"#,
            r#"<row r="3"><c r="A3"><v>0.2</v></c><c r="B3"><v>9</v></c><c r="C3"><v>10</v></c></row>"#,
        ));
        let model = read_model(&pkg.encode().unwrap()).unwrap();
        from_selection(&mut pkg, &model, 0, "Sheet1", "A1:C3", [false, true, false, false]).unwrap();
        assert_eq!(made(&pkg), vec![("Rate".into(), "Sheet1!$B$1:$C$1".into())]);
    }

    #[test]
    fn create_from_the_bottom_row_matches_excel() {
        let mut pkg = sheet_with(concat!(
            r#"<row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>2</v></c></row>"#,
            r#"<row r="2"><c r="A2"><v>3</v></c><c r="B2"><v>4</v></c></row>"#,
            r#"<row r="3"><c r="A3" t="inlineStr"><is><t>Total</t></is></c><c r="B3" t="inlineStr"><is><t>Sum</t></is></c></row>"#,
        ));
        let model = read_model(&pkg.encode().unwrap()).unwrap();
        from_selection(&mut pkg, &model, 0, "Sheet1", "A1:B3", [false, false, true, false]).unwrap();
        assert_eq!(made(&pkg), vec![("Sum".into(), "Sheet1!$B$1:$B$2".into()), ("Total".into(), "Sheet1!$A$1:$A$2".into())]);
    }

    #[test]
    fn create_from_a_right_column_of_numbers_makes_no_names() {
        let mut pkg = sheet_with(concat!(
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>Rate</t></is></c><c r="B1"><v>0.1</v></c><c r="C1"><v>0.2</v></c></row>"#,
            r#"<row r="2"><c r="A2" t="inlineStr"><is><t>Tax</t></is></c><c r="B2"><v>0.3</v></c><c r="C2"><v>0.4</v></c></row>"#,
        ));
        let model = read_model(&pkg.encode().unwrap()).unwrap();
        from_selection(&mut pkg, &model, 0, "Sheet1", "A1:C2", [false, false, false, true]).unwrap();
        assert!(made(&pkg).is_empty());
    }

    #[test]
    fn a_name_follows_a_row_insert() {
        // Row bands are zero-based: `at` 0 inserts above row 1, `at` 1 inserts above row 2.
        let mut pkg = workbook();
        add(&mut pkg, "Sales", None, "Sheet1!$A$1", false, None).unwrap();
        crate::structural::apply(&mut pkg, 0, crate::refshift::Axis::Row, 1, 1, true).unwrap();
        assert_eq!(list(&pkg).unwrap()[0].refers_to, "Sheet1!$A$1", "a row inserted below the name leaves it in place");
        crate::structural::apply(&mut pkg, 0, crate::refshift::Axis::Row, 0, 1, true).unwrap();
        assert_eq!(list(&pkg).unwrap()[0].refers_to, "Sheet1!$A$2", "a row inserted above the name moves it down");
    }
}

#[cfg(test)]
mod typed_reference_tests {
    use super::*;

    // Measured in the Name Manager (testdata/08_typed_name_truth.json): a cell reference gets the active sheet and keeps its `$`; a
    // name gets it only when the active sheet has a local name of that name.
    #[test]
    fn a_typed_cell_reference_is_stored_with_the_active_sheet() {
        let no_locals = |_: &str| false;
        assert_eq!(qualify("B2*2", "Sheet1", &no_locals), "Sheet1!B2*2");
        assert_eq!(qualify("$B$2", "Sheet1", &no_locals), "Sheet1!$B$2");
        assert_eq!(qualify("B2:B4", "Sheet1", &no_locals), "Sheet1!B2:B4");
        assert_eq!(qualify("SUM(B2:B4)", "Sheet1", &no_locals), "SUM(Sheet1!B2:B4)");
        assert_eq!(qualify("\"B2\"&C3", "Sheet1", &no_locals), "\"B2\"&Sheet1!C3");
        assert_eq!(qualify("B2", "My Sheet", &no_locals), "'My Sheet'!B2");
    }

    #[test]
    fn a_typed_name_is_stored_with_the_active_sheet_only_when_that_sheet_has_a_local_name_of_it() {
        let no_locals = |_: &str| false;
        assert_eq!(qualify("Local_Total*2", "Sheet1", &no_locals), "Local_Total*2");
        let has_total = |name: &str| name.eq_ignore_ascii_case("Local_Total");
        assert_eq!(qualify("Local_Total*2", "Sheet2", &has_total), "Sheet2!Local_Total*2");
        let has_tax = |name: &str| name.eq_ignore_ascii_case("TaxRate");
        assert_eq!(qualify("TaxRate*100", "Sheet1", &has_tax), "Sheet1!TaxRate*100");
        assert_eq!(qualify("TRUE", "Sheet1", &has_tax), "TRUE");
    }

    #[test]
    fn a_reference_that_has_its_sheet_is_stored_as_typed() {
        let no_locals = |_: &str| false;
        assert_eq!(qualify("Sheet2!B2*2", "Sheet1", &no_locals), "Sheet2!B2*2");
        assert_eq!(qualify("'My Sheet'!B2", "Sheet1", &no_locals), "'My Sheet'!B2");
        assert_eq!(qualify("Sheet2!B2:B4", "Sheet1", &no_locals), "Sheet2!B2:B4");
    }
}
