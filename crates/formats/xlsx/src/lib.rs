//! Native workbook editing. The original package supplies every part except the edited XML spans.
use designllm_contracts::*;
use designllm_package::{opc, Package};
use ironcalc::{
    base::{expressions::utils::number_to_column, Model},
    export::save_xlsx_to_writer,
    import::load_from_xlsx_bytes,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
};

#[cfg(test)]
mod corpus_roundtrip;
mod autofit;
mod calc;
mod evaluate_steps;
mod names;
mod autofit_table;
mod cellband;
mod macros;
mod refshift;
mod sheet;
mod structural;
mod tabs;
mod style;
mod xf;
mod zip_headers;
mod tables;
mod sort;
mod subtotal;
mod outline;
mod protect;
mod text_split;
mod text_values;
mod copy_range;
mod autofill;
mod color;
mod filter;
mod visibility;
mod builtin_formats;
mod page_setup;
mod cond_format;
mod drawings;
mod chart_edit;
mod cond_x14;
mod data_validation;
mod sqref;
mod special;
mod validation_check;
mod xlfn;
mod cell_styles;
mod cell_styles_builtin;
mod table_create;
mod table_refs;
mod table_convert;
mod format_paint;
mod ignored_errors;
mod notes;
mod metadata_guard;
#[cfg(test)]
mod audit_regression_tests;
mod threaded_comments;
mod replace;
mod view_options;
mod pivot;
mod pivot_cache;
mod pivot_layout;
mod pivot_xml;
#[cfg(test)]
mod pivot_tests;
#[cfg(test)]
mod validation_tests;
#[cfg(test)]
mod data_tools_tests;
#[cfg(test)]
mod name_values_tests;
#[cfg(test)]
mod engine_names_tests;
#[cfg(test)]
mod chart_x10_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod date_system_tests;
#[cfg(test)]
mod text_section_tests;
pub struct WorkbookEngine;
const MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// Adjust relative cell references when a formula is copied to another position.
pub fn translate_formula(formula: &str, row_offset: i64, column_offset: i64) -> DltResult<String> {
    if formula.contains(':') {
        if let Some(valid) = ironcalc::base::UserModel::autofill_invalid_refs(formula, row_offset, column_offset) {
            return refshift::translate(&valid, row_offset, column_offset);
        }
    }
    refshift::translate(formula, row_offset, column_offset)
}

fn mime(kind: ArtifactKind) -> &'static str {
    if kind == ArtifactKind::Xlsm {
        "application/vnd.ms-excel.sheet.macroEnabled.12"
    } else {
        MIME
    }
}

/// The data-validation alert that typing `text` into the cell at (`row`, `column`, one-based) of worksheet `sheet` (zero-based) breaks,
/// as (style, message). None when the entry passes or the cell has no alert. The desktop calls this before it sends an entry, so a
/// warning can be confirmed first; the engine checks the entry again when the change is applied.
pub fn entry_alert(bytes: &[u8], sheet: usize, row: i32, column: i32, text: &str) -> DltResult<Option<(WorkbookAlertStyle, String)>> {
    let (mut package, _) = zip_headers::open(bytes)?;
    sheet::prepare_view(&mut package)?;
    let parts = sheet::parts(&package)?;
    let part = parts.get(sheet).ok_or_else(|| invalid("unknown worksheet"))?;
    if !package.part(part)?.windows(15).any(|w| w == b"dataValidations") { return Ok(None); }
    let (input, _) = entry_input(&package, sheet, row, column, text)?;
    let refusal = validation_check::check_entry(package.part(part)?, sheet as u32, row, column, &input.text, &|| read_model(&package.encode()?))?;
    Ok(refusal.map(|r| (r.style, r.message)))
}

fn invalid(reason: impl std::fmt::Display) -> DltError {
    DltError::invalid(format!("XLSX: {reason}"))
}

/// The refusal of an entry that breaks its cell's data validation. The error carries a `DATA_VALIDATION` diagnostic with the alert's
/// `style` (`stop`, `warning` or `information`), its `title` and whether the user must answer it first (`needs_confirmation`).
fn refused(refusal: &validation_check::Refusal, node_id: &Id, needs_confirmation: bool) -> DltError {
    let style = match refusal.style {
        WorkbookAlertStyle::Stop => "stop",
        WorkbookAlertStyle::Warning => "warning",
        WorkbookAlertStyle::Information => "information",
    };
    let lead = if needs_confirmation { "entry needs confirmation by data validation" } else { "entry refused by data validation" };
    let mut error = DltError::invalid(format!("XLSX: {lead}: {}", refusal.message));
    error.diagnostics.push(Diagnostic {
        code: "DATA_VALIDATION".into(),
        message: refusal.message.clone(),
        node_id: Some(node_id.clone()),
        blocking: true,
        params: BTreeMap::from([
            ("style".to_owned(), json!(style)),
            ("title".to_owned(), json!(refusal.title)),
            ("needs_confirmation".to_owned(), json!(needs_confirmation)),
        ]),
    });
    error
}

/// Resolve a chart cache point to the corresponding cell in its embedded workbook.
pub fn chart_address(formula: &str, index: u32) -> DltResult<(String, String)> {
    let (sheet, range) = formula.rsplit_once('!').ok_or_else(|| invalid("chart needs a worksheet A1 reference"))?;
    let sheet = sheet.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(sheet).replace("''", "'");
    if sheet.is_empty() || sheet.contains(['[', ']']) {
        return Err(invalid("external workbook chart reference"));
    }
    let range = range.replace('$', "").to_ascii_uppercase();
    let (a, b) = range.split_once(':').unwrap_or((&range, &range));
    let (r, c) = sheet::coordinate(a)?;
    let (er, ec) = sheet::coordinate(b)?;
    if er < r || ec < c || (er != r && ec != c) || index > (er - r + ec - c) as u32 {
        return Err(invalid("unsupported chart range or point index"));
    }
    let col = if er == r { c + index as i32 } else { c };
    let row = if er == r { r } else { r + index as i32 };
    Ok((sheet, format!("{}{row}", number_to_column(col).ok_or_else(|| invalid("invalid column"))?)))
}

pub struct ChartWorkbookEdit {
    pub bytes: Vec<u8>,
    pub changed: BTreeMap<(String, String), String>,
}
pub fn edit_chart_cell(bytes: &[u8], sheet_name: &str, addr: &str, value: &str) -> DltResult<ChartWorkbookEdit> {
    let mut pkg = Package::open(bytes)?;
    if opc::has_digital_signature(&pkg)? {
        return Err(DltError::unsupported("embedded workbook is signed"));
    }
    let parts = sheet::parts(&pkg)?;
    let model = read_model(bytes)?;
    let s = model
        .get_worksheets_properties()
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case(sheet_name))
        .ok_or_else(|| invalid("missing chart worksheet"))?;
    let (r, c) = sheet::coordinate(addr)?;
    let part = parts.get(s).ok_or_else(|| invalid("missing chart worksheet part"))?;
    if sheet::part_kind(&pkg, part)? != "worksheet" { return Err(DltError::unsupported("sheet is read-only")); }
    let edited = sheet::set_cell(&pkg, part, addr, r, c, value)?;
    pkg.set_part(part, edited)?;
    sheet::rename_chart_header(&mut pkg, part, r, c, value.trim_start_matches('\''))?;
    let (after, state) = read_calc(&pkg.encode()?, Some(&BTreeSet::new()))?;
    if !state.special_complete || !state.array_complete || !state.source_complete { return Err(invalid("formula calculation could not be completed")); }
    sheet::refresh_calculation(&mut pkg, &parts, &after, &state.surrogates)?;
    let names = after.get_worksheets_properties();
    let mut changed = BTreeMap::new();
    for pos in after.get_all_cells() {
        let (s, r, c) = (pos.index, pos.row, pos.column);
        let previous = model.get_cell_value_by_index(s, r, c).map_err(invalid)?;
        let current = after.get_cell_value_by_index(s, r, c).map_err(invalid)?;
        if previous != current {
            use ironcalc::base::cell::CellValue::*;
            let text = match current {
                Number(n) => n.to_string(),
                String(text) => text,
                Boolean(b) => b.to_string().to_uppercase(),
                None => std::string::String::new(),
            };
            let address = format!("{}{r}", number_to_column(c).ok_or_else(|| invalid("invalid column"))?);
            changed.insert((names[s as usize].name.to_lowercase(), address), text);
        }
    }
    Ok(ChartWorkbookEdit { bytes: pkg.encode()?, changed })
}

/// The calculation copy with each formula cell that has no cached value holding empty text. Excel shows such a formula on a loop as
/// empty text (measured: `testdata/06_sheet_scoped_names.xlsx`), and the engine keeps the value it is given there. Formulas that are not
/// on a loop are calculated as before. Expand supported 3-D aggregates without changing the saved formula.
fn prepare_formulas(package: &mut Package, structured: &[table_refs::TableInfo], manual: Option<&BTreeSet<calc::Key>>) -> DltResult<(bool, bool, calc::Surrogates)> {
    let mut pivots_complete = true;
    let mut edited_any = false;
    let names = structural::names(package)?;
    let defined = names::list(package)?;
    let mut tables = BTreeMap::new();
    let strings = sheet::SharedStrings::default();
    let mut surrogates = calc::Surrogates::new();
    let mut expansion_budget = designllm_package::Limits::default().max_entry_bytes;
    for (index, part) in sheet::parts(package)?.into_iter().enumerate() {
        if sheet::part_kind(package, &part)? != "worksheet" {
            continue;
        }
        let edits = {
            let bytes = package.part(&part)?;
            if !sheet::may_have_formulas(bytes) { continue; }
            let doc = sheet::document(bytes)?;
            let mut edits = Vec::new();
            let mut plain = None;
            for cell in doc.descendants().filter(|c| c.has_tag_name(("http://schemas.openxmlformats.org/spreadsheetml/2006/main", "c"))) {
                let Some(formula) = sheet::child(cell, "f") else {
                    continue;
                };
                let expanded = formula.text().and_then(|text| refshift::span_aggregate(text, &names, &defined)
                    .or_else(|| {
                        if !pivot::is_data_call(text) { return None; }
                        let reference = pivot::data_reference(package, &names, index, text);
                        pivots_complete &= reference.is_some();
                        reference
                    })
                    .or_else(|| {
                        if formula.attribute("t").is_some() { return None; }
                        let mut positions = Vec::new();
                        let decoded = sheet::formula_literals(text, false);
                        let result = calc::text_result(decoded.as_deref().unwrap_or(text), &mut positions, |arg| {
                            let addr = arg.replace('$', "").to_ascii_uppercase();
                            sheet::coordinate(&addr).ok()?;
                            let cells = plain.get_or_insert_with(|| doc.descendants().filter(|n| n.tag_name().name() == "c" && sheet::child(*n, "f").is_none())
                                .filter_map(|n| Some((n.attribute("r")?, n))).collect::<BTreeMap<_, _>>());
                            let cell = *cells.get(addr.as_str())?;
                            match cell.attribute("t")? {
                                "inlineStr" => Some(sheet::string_item_text(sheet::child(cell, "is")?)),
                                "s" => strings.get(package, sheet::child(cell, "v")?.text()?.parse().ok()?).ok(),
                                "str" => Some(sheet::decode_xstring(sheet::child(cell, "v")?.text()?)),
                                _ => None,
                            }
                        }).filter(|result| result.chars().all(designllm_package::xml::is_xml_char)).or(decoded)?;
                        if !positions.is_empty() {
                            let (row, col) = sheet::coordinate(cell.attribute("r")?).ok()?;
                            surrogates.insert((index, row, col), positions);
                        }
                        Some(result)
                    }).or_else(|| {
                        if structured.is_empty() || !text.contains('[') { return None; }
                        let (row, col) = sheet::coordinate(cell.attribute("r")?).ok()?;
                        table_refs::for_calculation(text, structured, names.get(index)?, row, col)
                    }).or_else(|| {
                        let (row, col) = sheet::coordinate(cell.attribute("r")?).ok()?;
                        names::cell_formula(text, index, row, col, &names, &defined)
                    }).or_else(|| {
                        let (key, arg, options) = refshift::lookup_args(text)?;
                        let array = tables.entry(arg.to_owned()).or_insert_with(|| sheet::lookup_table(package, arg)).as_ref()?;
                        Some(format!("VLOOKUP({key},{array},{options})"))
                    }));
                if let Some(expanded) = expanded {
                    let edit = designllm_package::xml::set_text(bytes, &formula.range(), &expanded)?;
                    expansion_budget = expansion_budget.checked_sub(edit.replacement.len() as u64)
                        .ok_or_else(|| DltError::unsupported("expanded workbook formulas exceed the calculation limit"))?;
                    edits.push(edit);
                }
                if cell.attribute("t").is_some() || formula.attribute("t") == Some("array") || sheet::child(cell, "v").is_some() {
                    continue;
                }
                edits.push(designllm_package::xml::set_attribute(bytes, &cell.range(), "t", "str")?);
                edits.push(designllm_package::xml::insert_at(formula.range().end, r#"<v xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"></v>"#));
            }
            calc::copy_surrogates(&doc, index, &mut surrogates, manual);
            edits
        };
        if !edits.is_empty() {
            let edited = designllm_package::xml::apply_checked(package.part(&part)?, edits)?;
            package.set_part(&part, edited)?;
            edited_any = true;
        }
    }
    Ok((edited_any, pivots_complete, surrogates))
}

fn blank() -> DltResult<Vec<u8>> {
    let mut model = Model::new_empty("Workbook", "en", "UTC", "en").map_err(invalid)?;
    model.workbook.styles.fonts[0].name = "Calibri".into();
    model.workbook.styles.fonts[0].sz = 11;
    model.workbook.styles.fonts[0].scheme = ironcalc::base::types::FontScheme::None;
    model.workbook.styles.cell_styles[0].name = "Normal".into();
    let bytes = save_xlsx_to_writer(&model, Cursor::new(Vec::new())).map(|w| w.into_inner()).map_err(invalid)?;
    let mut pkg = Package::open(&bytes)?;
    for part in sheet::parts(&pkg)? {
        let bytes = pkg.part(&part)?;
        let doc = sheet::document(bytes)?;
        let root = doc.root_element();
        let before = root.children().filter(|n| n.is_element()).find(|n| matches!(n.tag_name().name(), "cols" | "sheetData")).map(|n| n.range().start);
        let format = format!(r#"<sheetFormatPr xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" baseColWidth="8" defaultColWidth="{}" defaultRowHeight="15"/>"#, 8.43 + 5.0 / 7.0);
        let edit = designllm_package::xml::insert_child(bytes, &root.range(), before, &format)?;
        pkg.set_part(&part, designllm_package::xml::apply_checked(bytes, vec![edit])?)?;
    }
    pkg.encode()
}

/// The calculation state of a loaded workbook: its mode, and whether a manual recalculation is pending.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CalcState {
    pub(crate) mode: WorkbookCalcMode,
    pub(crate) pending: bool,
    special_complete: bool,
    array_complete: bool,
    source_complete: bool,
    safety_tracked: bool,
    surrogates: calc::Surrogates,
}

fn incomplete_calculation() -> Diagnostic {
    Diagnostic { code: "CALCULATION_INCOMPLETE".into(), message: "Formula calculation could not be completed; affected displayed results may be incomplete and their cached values were not updated".into(), node_id: None, blocking: false, params: BTreeMap::new() }.with_param("severity", "warning")
}

/// The workbook-level state the desktop reads from `NativeSource::preserved`. `model` is the calculation of the workbook: the
/// engine's 값 of the formula names is evaluated in it, after the caller has read the sheets from it.
fn workbook_side_data(package: &Package, state: CalcState, model: &mut Model<'_>) -> DltResult<Vec<(String, Value)>> {
    let mut rows = names::list(package)?;
    names::engine_values(model, &mut rows)?;
    Ok(vec![
        (WORKBOOK_CALC_KEY.to_owned(), json!({ "mode": state.mode, "pending": state.pending, "special_complete": state.special_complete, "array_complete": state.array_complete, "source_complete": state.source_complete })),
        (WORKBOOK_NAMES_KEY.to_owned(), names::to_json(&rows)),
    ])
}

fn entry_input(package: &Package, sheet: usize, row: i32, col: i32, text: &str) -> DltResult<(sheet::UserInput, Option<bool>)> {
    // Plain words produce identical inline strings in text and numeric formats. Booleans depend on the format.
    let plain = !text.is_empty() && text.chars().all(|c| c.is_alphabetic() || c.is_whitespace())
        && !text.eq_ignore_ascii_case("true") && !text.eq_ignore_ascii_case("false");
    let quote = text.starts_with('\'');
    let (format, was_quoted) = if plain && !package.part("xl/styles.xml").is_ok_and(|xml| xml.windows(11).any(|w| w == b"quotePrefix")) {
        (String::new(), false)
    } else {
        let (model, _) = calculate(package, None, Some(&BTreeSet::new()))?;
        let style = model.get_style_for_cell(sheet as u32, row, col).map_err(invalid)?;
        (style.num_fmt, style.quote_prefix)
    };
    Ok((sheet::user_input(text, &format, sheet::date_system_offset(package)?)?, (quote != was_quoted).then_some(quote)))
}

fn read_model(bytes: &[u8]) -> DltResult<Model<'static>> {
    Ok(read_calc(bytes, Some(&BTreeSet::new()))?.0)
}

/// Loads and evaluates the workbook. In manual mode the formula cells outside `recalc` show their cached results; `None`
/// recalculates every formula cell.
fn read_calc(bytes: &[u8], recalc: Option<&BTreeSet<calc::Key>>) -> DltResult<(Model<'static>, CalcState)> {
    calculate(&Package::open(bytes)?, Some(bytes), recalc)
}

// Prepare one private calculation copy. Only IronCalc needs the zipped form.
fn calculate(package: &Package, bytes: Option<&[u8]>, recalc: Option<&BTreeSet<calc::Key>>) -> DltResult<(Model<'static>, CalcState)> {
    let mut copy = package.clone();
    let (mut changed, special_functions, array_formulas) = sheet::calculation_copy(&mut copy)?;
    let tables = table_refs::calculation_tables(&copy);
    let mode = calc::mode(package)?;
    let manual = if mode == WorkbookCalcMode::Manual { recalc } else { None };
    let (expanded, pivots_complete, surrogates) = prepare_formulas(&mut copy, &tables, manual)?;
    changed |= expanded;
    changed |= names::bind_for_calculation(&mut copy, &tables)?;
    drop(tables);
    let mut workbook = {
        let encoded;
        let prepared = match bytes {
            Some(bytes) if !changed => bytes,
            _ => { encoded = copy.encode()?; &encoded }
        };
        std::panic::catch_unwind(|| load_from_xlsx_bytes(prepared, "Workbook", "en", "UTC"))
            .map_err(|_| invalid("unsupported workbook structure in calculation import"))?
            .map_err(invalid)?
    };
    if workbook.worksheets.is_empty() {
        return Err(invalid("no worksheets"));
    }
    filter::register_tables(&copy, &mut workbook)?;
    table_create::register(&copy, &mut workbook)?;
    drop(copy);
    let mut model = Model::from_workbook(workbook, "en").map_err(invalid)?;
    model.set_date1904(sheet::date_system_offset(package)? != 0.0);
    model.set_korean_text_format(builtin_formats::korean());
    let manual_formulas = if manual.is_some() { Some(calc::formulas(package)?) } else { None };
    let snapshot = if mode == WorkbookCalcMode::Manual && recalc.is_some_and(|cells| !cells.is_empty()) {
        Some(model.get_all_cells().into_iter().filter_map(|pos| {
            let cell = model.workbook.worksheet(pos.index).ok()?.cell(pos.row, pos.column)?.into_owned();
            matches!(&cell, ironcalc::base::types::Cell::CellFormula { .. } | ironcalc::base::types::Cell::ArrayFormula { .. } | ironcalc::base::types::Cell::SpillCell { .. }).then_some((pos.index, pos.row, pos.column, cell))
        }).collect::<Vec<_>>())
    } else { None };
    if array_formulas && mode != WorkbookCalcMode::Manual { model.evaluate_with_cse_recovery(); } else { model.evaluate(); }
    let special_names = if special_functions { names::special_names(package)? } else { None };
    let mut special_complete = !special_functions || special::apply_with_names(&mut model, special_names.as_ref());
    let mut pending = false;
    if let (Some(formulas), Some(recalc)) = (&manual_formulas, recalc) {
        let cached = calc::cached_keys(formulas, recalc);
        // Manual mode compares raw <v> strings, then restores them before edited dependents run.
        let cache_text = |model: &mut Model, encode: bool| -> DltResult<()> {
            use ironcalc::base::types::{Cell, FormulaValue};
            for &(sheet, row, col) in &cached {
                let ws = model.workbook.worksheet_mut(sheet).map_err(invalid)?;
                if let Some(Cell::CellFormula { v: FormulaValue::Text(value), .. } | Cell::ArrayFormula { v: FormulaValue::Text(value), .. }) = ws.sheet_data.cell_mut(row, col) {
                    if encode { *value = sheet::encode_cache_text(value, surrogates.get(&(sheet as usize, row, col)).map_or(&[], Vec::as_slice)); }
                    else if value.contains("_x") { *value = sheet::decode_xstring(value); }
                }
            }
            Ok(())
        };
        cache_text(&mut model, true)?;
        pending = calc::restore(&mut model, formulas, recalc)?;
        if let Some(snapshot) = snapshot {
            for (sheet, row, column, cell) in snapshot {
                model.workbook.worksheet_mut(sheet).map_err(invalid)?.sheet_data.set_cell(row, column, cell);
            }
            calc::restore(&mut model, formulas, recalc)?;
        }
        cache_text(&mut model, false)?;
        model.set_cached_formulas(&cached);
        if !recalc.is_empty() {
            model.evaluate();
            special_complete = !special_functions || special::apply_with_names(&mut model, special_names.as_ref());
        }
    }
    special_complete &= pivots_complete;
    let array_complete = !model.has_unresolved_fixed_array();
    let source_complete = sheet::grouped_sources_complete(package, &model)?;
    let mut safety_tracked = true;
    if !special_complete || !array_complete {
        let uncertain: Vec<_> = model.get_all_cells().into_iter().filter_map(|p| {
            let is_error = model.get_cell_type(p.index, p.row, p.column).ok()? == ironcalc::base::types::CellType::ErrorValue;
            let value = model.get_cell_value_by_index(p.index, p.row, p.column).ok()?;
            (is_error && matches!(value, ironcalc::base::cell::CellValue::String(ref text) if matches!(text.as_str(), "#NAME?" | "#CIRC!"))).then_some((p.index, p.row, p.column))
        }).collect();
        safety_tracked = model.track_uncertain_formulas(&uncertain);
    }
    if !source_complete { safety_tracked = false; }
    Ok((model, CalcState { mode, pending, special_complete, array_complete, source_complete, safety_tracked, surrogates }))
}


/// `substitute` replaces the `/` of a date format with the user's date separator; a built-in id keeps the `/` Excel shows.
fn format_summary_number(value: f64, code: &str, date_offset: i64, substitute: bool) -> String {
    if code == "# ?/?" && value.is_finite() {
        let whole = value.abs().floor();
        let fraction = value.abs() - whole;
        let (numerator, denominator) = (1..=9).map(|d| ((fraction * f64::from(d)).round() as u32, d))
            .min_by(|(a, b), (c, d)| (fraction - f64::from(*a) / f64::from(*b)).abs().total_cmp(&(fraction - f64::from(*c) / f64::from(*d)).abs())).unwrap();
        let sign = if value < 0.0 { "-" } else { "" };
        if numerator == 0 { return format!("{sign}{whole:.0}"); }
        if numerator == denominator { return format!("{sign}{:.0}", whole + 1.0); }
        return if whole == 0.0 { format!("{sign} {numerator}/{denominator}") } else { format!("{sign}{whole:.0} {numerator}/{denominator}") };
    }
    let mut normalized = String::new();
    let (mut escaped, mut quoted) = (false, false);
    // `A/P` and `AM/PM` are not dates: their slash stays.
    let upper = code.to_ascii_uppercase();
    let dated = substitute && is_date_code(code) && !upper.contains("A/P") && !upper.contains("AM/PM");
    for ch in code.chars() {
        if ch == '₩' && !escaped && !quoted { normalized.push('\\'); }
        // A `/` in a date format is the date separator of the user's locale (record 124).
        if ch == '/' && dated && !escaped && !quoted { normalized.push_str(builtin_formats::date_separator()); continue; }
        normalized.push(ch);
        if ch == '"' && !escaped { quoted = !quoted; }
        if escaped { escaped = false; } else if !quoted && matches!(ch, '\\' | '_' | '*') { escaped = true; }
    }
    ironcalc::base::number_format::format_number_with_date_offset(value, &normalized, "en", date_offset).text
}

/// Whether `code` is a date or time format: a date or time letter outside quotes, escapes and brackets (`[Red]`, `[$-412]`).
fn is_date_code(code: &str) -> bool {
    let (mut escaped, mut quoted, mut bracket) = (false, false, false);
    for ch in code.chars() {
        if escaped {
            escaped = false;
        } else if quoted {
            quoted = ch != '"';
        } else if bracket {
            bracket = ch != ']';
        } else {
            match ch {
                '\\' => escaped = true,
                '"' => quoted = true,
                '[' => bracket = true,
                'd' | 'D' | 'm' | 'M' | 'y' | 'Y' | 'h' | 'H' | 's' | 'S' => return true,
                _ => {}
            }
        }
    }
    false
}

/// The displayed text of a cell. `own_code` marks a format the reader chose (a built-in id in the user's locale) that the model
/// does not apply, so a number is formatted with `code` here.
fn workbook_display(model: &Model, sheet: u32, row: i32, column: i32, code: &str, own_code: bool, date_offset: i64) -> DltResult<String> {
    use ironcalc::base::cell::CellValue;
    let value = model.get_cell_value_by_index(sheet, row, column).map_err(invalid)?;
    if let CellValue::Number(number) = value {
        // Excel rounds decimal ties away from zero. Duplicate removal also uses this displayed key.
        let fixed = code.trim_end_matches('%').trim_start_matches("#,##");
        if let Some(digits) = fixed.strip_prefix("0.").or_else(|| (fixed == "0").then_some("")) {
            if digits.len() <= 15 && digits.bytes().all(|b| b == b'0') {
                let factor = 10f64.powi(digits.len() as i32 + if code.ends_with('%') { 2 } else { 0 });
                let scaled = number * factor;
                if scaled.fract().abs() == 0.5 {
                    return Ok(format_summary_number(scaled.round() / factor, code, date_offset, false));
                }
            }
        }
        let locale_slash = builtin_formats::date_separator() != "/" && code.contains('/') && is_date_code(code);
        if own_code || code == "# ?/?" || code.contains('₩') || locale_slash { return Ok(format_summary_number(number, code, date_offset, !own_code)); }
    }
    model.get_formatted_cell_value(sheet, row, column).map_err(invalid)
}

fn view(model: &Model, package: &Package) -> DltResult<Vec<Worksheet>> {
    let date_offset = sheet::date_system_offset(package)? as i64;
    let normal_font = sheet::normal_font(package);
    let mut sheets: Vec<_> = model
        .get_worksheets_properties()
        .into_iter()
        .map(|sheet| Worksheet {
            name: sheet.name,
            sheet_kind: None,
            pivot_tables: Vec::new(),
            visible: sheet.state.eq_ignore_ascii_case("visible"),
            very_hidden: sheet.state.eq_ignore_ascii_case("veryHidden"),
            rows: 0,
            columns: 0,
            cells: BTreeMap::new(),
            notes: BTreeMap::new(),
            threads: BTreeMap::new(),
            merges: Vec::new(),
            column_widths: Vec::new(),
            row_heights: BTreeMap::new(),
            frozen_panes: None,
            default_column_width: None,
            default_row_height: None,
            hidden_rows: BTreeSet::new(),
            auto_filter: None,
            normal_font_family: normal_font.as_ref().map(|v| v.0.clone()),
            normal_font_size: normal_font.as_ref().map(|v| v.1),
            page_setup: None,
            conditional_formats: Vec::new(),
            data_validations: Vec::new(),
            tables: Vec::new(),
            drawings: Vec::new(),
            show_grid_lines: true,
            show_headers: true,
            zoom_scale: None,
            split_panes: None,
            ignored_errors: Vec::new(),
            cell_styles: Vec::new(),
        })
        .collect();
    // Conditional formats and data validation (X5-C). A sheet part the reader cannot parse shows none, so the file still opens.
    let styles = package.part("xl/styles.xml").map(|b| b.to_vec()).unwrap_or_default();
    let parts = sheet::parts(package).unwrap_or_default();
    let tables_by_sheet = tables::tables_by_sheet(package).unwrap_or_default();
    let cell_styles = cell_styles::list(package);
    for (index, target) in sheets.iter_mut().enumerate() {
        target.tables = tables_by_sheet.get(index).cloned().unwrap_or_default();
        target.cell_styles = cell_styles.clone();
        let Some(part) = parts.get(index) else { continue };
        target.notes = notes::view(package, part)?;
        target.threads = threaded_comments::view(package, part)?;
        for (cell, thread) in &target.threads {
            if thread.messages.first().is_some_and(|head| target.notes.get(cell).is_some_and(|note| note.author.eq_ignore_ascii_case(&format!("tc={}", head.id)))) {
                target.notes.remove(cell);
            }
        }
        for cell in target.notes.keys().chain(target.threads.keys()) {
            let (row, column) = sheet::coordinate(cell)?;
            target.rows = target.rows.max(row as u32);
            target.columns = target.columns.max(column as u32);
        }
        if let Ok(bytes) = package.part(part) {
            let xml = std::str::from_utf8(bytes).map_err(invalid)?;
            if xml.contains("conditionalFormatting") {
                target.conditional_formats = cond_format::view(bytes, &styles).unwrap_or_default();
            }
            if xml.contains("dataValidations") {
                target.data_validations = data_validation::view(bytes).unwrap_or_default();
            }
        }
    }
    let book = sheet::document(package.part("xl/workbook.xml")?)?;
    for (target, tab) in sheets.iter_mut().zip(book.descendants().filter(|n| n.is_element() && n.tag_name().name() == "sheet")) {
        target.very_hidden = tab.attribute("state") == Some("veryHidden");
        target.visible = tab.attribute("state").unwrap_or("visible") == "visible";
    }
    // Alignment that ironcalc does not model (indent, text rotation) comes from the sheet's cell styles (X5-E).
    let xfs = xf::cell_xfs(package)?;
    let special_names = names::special_names(package)?;
    let sheet_names = structural::names(package)?;
    let defined = names::list(package)?;
    let styles = package.part("xl/styles.xml").ok().and_then(|b| sheet::document(b).ok());
    let colors = color::Colors::new(package, styles.as_ref());
    let width_padding = sheet::normal_width_padding(package);
    for (index, part) in sheet::parts(package)?.iter().enumerate() {
        let doc = sheet::document(package.part(part)?)?;
        let root = doc.root_element();
        let target = &mut sheets[index];
        let s = index as u32;
        let extras = xf::extras_by_position(root, &xfs);
        let cells = || root.descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "c")
            .filter_map(|cell| Some((cell.attribute("r")?, cell)));
        let mut ordered = cells();
        let mut by_address = None;
        // Repeated literals with the same effective and XML styles have identical formatting. Never reuse a formula.
        let mut literals = BTreeMap::new();
        for (r, c, raw) in model.workbook.worksheet(s).map_err(invalid)?.sheet_data.cells() {
            use ironcalc::base::types::Cell;
            let address = format!("{}{r}", number_to_column(c).ok_or_else(|| invalid("invalid column"))?);
            target.rows = target.rows.max(r as u32);
            target.columns = target.columns.max(c as u32);
            // Most sheets already follow model order. Spills, implicit addresses and out-of-order cells need lookup.
            let cell = match ordered.next() {
                Some((a, cell)) if a == address => Some(cell),
                _ => by_address.get_or_insert_with(|| cells().collect::<std::collections::HashMap<_, _>>())
                    .get(address.as_str()).copied(),
            };
            let xml_style = cell.and_then(|n| n.attribute("s"));
            let extras = extras.get(&(r as u32, c as u32)).copied().unwrap_or_default();
            let key = match raw.as_ref() {
                Cell::EmptyCell { .. } => Some(None),
                Cell::NumberCell { v, .. } => Some(Some(v.to_bits())),
                _ => None,
            }.map(|value| (raw.get_style(), cell.is_some(), xml_style, extras, value));
            let mut output = if let Some(hit) = key.and_then(|k| literals.get(&k)).cloned() {
                hit
            } else {
                let style = model.get_style_for_cell(s, r, c).map_err(invalid)?;
                let color =
                    |value: &ironcalc::base::types::Color| (!value.is_none()).then(|| value.to_rgb(&model.workbook.theme));
                // A built-in format takes its code from the user's locale (see `builtin_formats`); the model's code is the fallback.
                let builtin = builtin_formats::builtin_code(extras.num_fmt_id);
                let num_fmt: &str = builtin.unwrap_or(style.num_fmt.as_str());
                let value = model.get_cell_value_by_index(s, r, c).map_err(invalid)?;
                let mut output = WorkbookCell {
                    input: match &value {
                        ironcalc::base::cell::CellValue::String(text) if style.quote_prefix && matches!(raw.as_ref(), Cell::SharedString { .. }) => text.clone(),
                        _ => model.get_localized_cell_content(s, r, c).map_err(invalid)?,
                    },
                    display: workbook_display(model, s, r, c, num_fmt, builtin.is_some(), date_offset)?,
                    bold: style.font.b,
                    italic: style.font.i,
                    color: color(&style.font.color),
                    fill: color(&style.fill.color),
                    number_format: num_fmt.to_owned(),
                    font_family: style.font.name.clone(),
                    font_size: f64::from(style.font.sz),
                    underline: style.font.u,
                    underline_kind: None,
                    numeric_value: match value {
                        ironcalc::base::cell::CellValue::Number(n) if n.is_finite() => Some(n),
                        _ => None,
                    },
                    value_kind: Some({
                        use ironcalc::base::types::CellType;
                        if matches!(value, ironcalc::base::cell::CellValue::None) {
                            "empty"
                        } else { match raw.get_type() {
                            CellType::Number => {
                                let mut format = ironcalc::base::formatter::parser::Parser::new(num_fmt);
                                format.parse();
                                if format.parts.iter().any(|part| part.is_date()) { "date" } else { "number" }
                            }
                            CellType::Text => "text",
                            CellType::LogicalValue => "boolean",
                            CellType::ErrorValue => "error",
                            _ => "empty",
                        }}.to_owned()
                    }),
                    strikethrough: style.font.strike,
                    align: style.alignment.as_ref().map(|a| a.horizontal.to_string()).unwrap_or_else(|| "general".into()),
                    vertical_align: style.alignment.as_ref().map(|a| a.vertical.to_string()).unwrap_or_else(|| "bottom".into()),
                    wrap: style.alignment.as_ref().is_some_and(|a| a.wrap_text),
                    indent: extras.indent,
                    text_rotation: extras.text_rotation,
                    border: serde_json::to_value(&style.border).map_err(invalid)?,
                    unlocked: extras.unlocked,
                };
                if let (Some(styles), Some(_)) = (&styles, cell) {
                    let style_root = styles.root_element();
                    let xf_index = xml_style.unwrap_or("0").parse::<usize>().map_err(invalid)?;
                    let xf = sheet::child(style_root, "cellXfs").and_then(|n| n.children().filter(|n| n.is_element()).nth(xf_index));
                    let font_index = xf.and_then(|n| n.attribute("fontId")).unwrap_or("0").parse::<usize>().map_err(invalid)?;
                    let font = sheet::child(style_root, "fonts").and_then(|n| n.children().filter(|n| n.is_element()).nth(font_index));
                    if let Some(size) = font.and_then(|n| sheet::child(n, "sz")).and_then(|n| n.attribute("val")) { output.font_size = size.parse().map_err(invalid)?; }
                    output.underline_kind = Some(font.and_then(|n| sheet::child(n, "u")).map_or("none", |n| match n.attribute("val") { Some("0" | "false" | "none") => "none", Some("double") => "double", Some("singleAccounting") => "singleAccounting", Some("doubleAccounting") => "doubleAccounting", _ => "single" }).to_owned());
                    if let Some(alignment) = xf.and_then(|n| sheet::child(n, "alignment")) {
                        if let Some(horizontal) = alignment.attribute("horizontal") { output.align = horizontal.to_owned(); }
                    }
                    colors.apply(style_root, xf, &mut output);
                }
                if let Some(key) = key {
                    if literals.len() < 256 { literals.insert(key, output.clone()); }
                }
                output
            };
            if let (Some(_), Some(cell)) = (&styles, cell) {
                match cell.attribute("t") {
                    Some("s" | "inlineStr" | "str") if sheet::child(cell, "f").is_none() => output.value_kind = Some("text".into()),
                    Some("b") => output.value_kind = Some("boolean".into()),
                    Some("e") => output.value_kind = Some("error".into()),
                    Some("d") => output.value_kind = Some("date".into()),
                    _ if sheet::child(cell, "v").is_none() && sheet::child(cell, "f").is_none() && sheet::child(cell, "is").is_none() => output.value_kind = Some("empty".into()),
                    _ => {}
                }
            }
            target.cells.insert(address, output);
        }
        if sheet::part_kind(package, part)? != "worksheet" {
            target.sheet_kind = Some(sheet::part_kind(package, part)?.to_owned());
            // A chart sheet shows its chart (X5-F); the other kinds have no drawings the grid draws.
            if target.sheet_kind.as_deref() == Some("chartsheet") {
                target.drawings = drawings::chart_sheet_view(package, part, root).unwrap_or_default();
            }
            continue;
        }
        if sheet::may_have_formulas(package.part(part)?) {
            sheet::restore_formula_inputs(root, target, index as u32, special_names.as_ref(), &sheet_names, &defined)?;
        }
        (target.show_grid_lines, target.show_headers, target.zoom_scale) = view_options::flags(root);
        target.split_panes = view_options::split_panes(root);
        target.ignored_errors = ignored_errors::read(root);
        if let Some(format) = sheet::child(root, "sheetFormatPr") {
            target.default_column_width = format.attribute("defaultColWidth").and_then(|v| v.parse::<f64>().ok()).map(|v| (v - width_padding).max(0.0)).or_else(|| format.attribute("baseColWidth").and_then(|v| v.parse().ok()));
            target.default_row_height = format.attribute("defaultRowHeight").and_then(|v| v.parse().ok());
        }
        target.merges = root.descendants().filter(|n| n.is_element() && n.tag_name().name() == "mergeCell").filter_map(|n| n.attribute("ref").map(str::to_owned)).collect();
        for col in root.descendants().filter(|n| n.is_element() && n.tag_name().name() == "col") {
            if let (Some(min), Some(max)) = (col.attribute("min"), col.attribute("max")) {
                let width = col.attribute("width").and_then(|v| v.parse::<f64>().ok()).map(|v| ((v - width_padding) * 100.0).round() / 100.0).unwrap_or(target.default_column_width.unwrap_or(8.43));
                target.column_widths.push(WorkbookColumnWidth { min: min.parse().map_err(invalid)?, max: max.parse().map_err(invalid)?, width, hidden: matches!(col.attribute("hidden"), Some("1" | "true")) });
            }
        }
        for row in root.descendants().filter(|n| n.is_element() && n.tag_name().name() == "row") {
            if let (Some(r), Some(h)) = (row.attribute("r"), row.attribute("ht")) { target.row_heights.insert(r.to_owned(), h.parse().map_err(invalid)?); }
            if matches!(row.attribute("hidden"), Some("1" | "true")) { if let Some(r) = row.attribute("r").and_then(|v| v.parse().ok()) { target.hidden_rows.insert(r); } }
        }
        if let Some(pane) = root.descendants().find(|n| n.is_element() && n.tag_name().name() == "pane" && matches!(n.attribute("state"), Some("frozen" | "frozenSplit"))) {
            target.frozen_panes = Some(WorkbookFrozenPanes { x_split: pane.attribute("xSplit").unwrap_or("0").parse().map_err(invalid)?, y_split: pane.attribute("ySplit").unwrap_or("0").parse().map_err(invalid)?, top_left_cell: pane.attribute("topLeftCell").map(str::to_owned), active_pane: pane.attribute("activePane").map(str::to_owned), view_top_left_cell: root.descendants().find(|n| n.is_element() && n.tag_name().name() == "sheetView").and_then(|v| v.attribute("topLeftCell")).map(str::to_owned) });
        }
        target.auto_filter = filter::view(root, package.part(part)?)?;
        target.page_setup = page_setup::view(root, &book, index);
        // A drawing part the reader cannot parse shows none, so the file still opens (as for the sheet's other parts).
        target.drawings = drawings::view(package, part, root).unwrap_or_default();
        target.pivot_tables = pivot::tables_on_sheet(package, part).unwrap_or_default();
    }
    Ok(sheets)
}

fn from_bytes(kind: ArtifactKind, bytes: &[u8], asset: AssetRef, title: &str, origin: &str) -> DltResult<Artifact> {
    let (mut package, normalized) = zip_headers::open(bytes)?;
    let preservation = package.preservation_manifest();
    let adapted = sheet::prepare_view(&mut package)? || normalized;
    sheet::parts(&package)?;
    if sheet::kind(&package)? != kind {
        return Err(invalid("workbook format does not match its file extension"));
    }
    let (mut model, state) = calculate(&package, (!adapted).then_some(bytes), Some(&BTreeSet::new()))?;
    let body = ArtifactBody::Workbook(view(&model, &package)?);
    let mut artifact = Artifact::new(kind, title, WorkbookEngine.id(), body);
    artifact.native = Some(NativeSource {
        asset,
        preserved: workbook_side_data(&package, state, &mut model)?.into_iter().collect(),
        mappings: BTreeMap::new(),
        preservation,
    });
    artifact.origin = origin.to_owned();
    artifact.capabilities = WorkbookEngine.capabilities(&artifact);
    Ok(artifact)
}

fn sheets(artifact: &Artifact) -> DltResult<&[Worksheet]> {
    match &artifact.body {
        ArtifactBody::Workbook(sheets) => Ok(sheets),
        _ => Err(invalid("missing workbook")),
    }
}

/// Most cells one range id of `artifact.inspect` lists; the rest are left out and the answer says `truncated`.
const INSPECT_RANGE_CELLS: usize = 1_000;

/// The cells of `range` (`A1:B2`, whole columns `A:C` or whole rows `2:5`) in row order, each with its address and its cell
/// (null when empty), at most [`INSPECT_RANGE_CELLS`]. Whole columns and rows stop at the sheet's used range.
fn range_cells(worksheet: &Worksheet, range: &str) -> DltResult<(Vec<Value>, bool)> {
    let (lo, hi) = range.split_once(':').ok_or_else(|| invalid("use a range such as A1:B2"))?;
    let used = (worksheet.rows as i32, worksheet.columns as i32);
    let columns_only = |end: &str| !end.is_empty() && end.bytes().all(|b| b.is_ascii_uppercase());
    let rows_only = |end: &str| !end.is_empty() && end.bytes().all(|b| b.is_ascii_digit());
    if columns_only(lo) != columns_only(hi) || rows_only(lo) != rows_only(hi) {
        return Err(invalid("both ends of a range are cells, whole columns or whole rows"));
    }
    let corner = |end: &str, last: bool| -> DltResult<(i32, i32)> {
        if columns_only(end) {
            return Ok((if last { used.0 } else { 1 }, sheet::coordinate(&format!("{end}1"))?.1));
        }
        if rows_only(end) {
            return Ok((sheet::coordinate(&format!("A{end}"))?.0, if last { used.1 } else { 1 }));
        }
        sheet::coordinate(end)
    };
    let ((r0, c0), (r1, c1)) = (corner(lo, false)?, corner(hi, true)?);
    let reversed = if columns_only(lo) { c0 > c1 } else if rows_only(lo) { r0 > r1 } else { r0 > r1 || c0 > c1 };
    if reversed {
        return Err(invalid("range endpoints are reversed"));
    }
    let mut cells = Vec::new();
    for row in r0..=r1 {
        for column in c0..=c1 {
            if cells.len() == INSPECT_RANGE_CELLS {
                return Ok((cells, true));
            }
            let address = format!("{}{row}", sqref::column_letters(column));
            let mut entry = json!({"address": address, "cell": worksheet.cells.get(&address)});
            if let Some(note) = worksheet.notes.get(&address) { entry["note"] = json!(note); }
            if let Some(thread) = worksheet.threads.get(&address) { entry["thread"] = json!(thread); }
            cells.push(entry);
        }
    }
    Ok((cells, false))
}

fn native(artifact: &Artifact) -> DltResult<&NativeSource> {
    artifact.native.as_ref().ok_or_else(|| invalid("missing native workbook"))
}

impl EngineAdapter for WorkbookEngine {
    fn id(&self) -> &'static str {
        "workbook.xlsx.v1"
    }
    fn kinds(&self) -> Vec<ArtifactKind> {
        vec![ArtifactKind::Xlsx, ArtifactKind::Xlsm]
    }
    fn create(&self, req: &CreateRequest, ctx: &EngineContext<'_>) -> DltResult<Artifact> {
        if req.template.is_some() {
            return Err(DltError::unsupported("unsupported workbook template"));
        }
        let mut bytes = blank()?;
        if req.kind == ArtifactKind::Xlsm {
            bytes = sheet::macro_enabled_blank(&bytes)?;
        }
        from_bytes(req.kind, &bytes, ctx.assets.put(&bytes, mime(req.kind))?, &req.title, "created")
    }
    fn open(&self, input: &OpenInput, ctx: &EngineContext<'_>) -> DltResult<Artifact> {
        let bytes = ctx.assets.read(&input.asset)?;
        if designllm_contracts::sha256(&bytes) != input.asset.sha256 {
            return Err(DltError::new(ErrorCode::IntegrityError, "workbook asset digest does not match"));
        }
        from_bytes(input.kind, &bytes, input.asset.clone(), &input.title, "imported")
    }
    fn office_objects(&self, a: &Artifact, ctx: &EngineContext<'_>) -> DltResult<Vec<OfficeObject>> {
        macros::list(&zip_headers::open(&ctx.assets.read(&native(a)?.asset)?)?.0)
    }
    fn evaluate_step(&self, a: &Artifact, ctx: &EngineContext<'_>, request: &WorkbookEvaluateStep) -> DltResult<WorkbookEvaluateStepResult> {
        let bytes = ctx.assets.read(&native(a)?.asset)?;
        let (mut package, _) = zip_headers::open(&bytes)?;
        sheet::prepare_view(&mut package)?;
        if let Some(formula) = &request.formula {
            if !formula.starts_with('=') { return Err(invalid("preview requires a formula")); }
            let index = request.sheet.checked_sub(1).ok_or_else(|| invalid("unknown worksheet"))? as usize;
            let part = sheet::parts(&package)?.get(index).cloned().ok_or_else(|| invalid("unknown worksheet"))?;
            let (row, column) = sheet::coordinate(&request.cell)?;
            let updated = sheet::set_cell(&package, &part, &request.cell, row, column, formula)?;
            package.set_part(&part, updated)?;
            let changed = BTreeSet::from([(index, row, column)]);
            let (model, state) = read_calc(&package.encode()?, Some(&changed))?;
            if !state.special_complete || !state.array_complete || !state.source_complete { return Err(invalid("formula preview could not be completed")); }
            let display = view(&model, &package)?[index].cells.get(&request.cell).map(|cell| cell.display.clone()).unwrap_or_default();
            return Ok(WorkbookEvaluateStepResult { formula: formula.clone(), underline: None, steps: 0, enter: None, value: Some(display) });
        }
        let mut model = read_model(&package.encode()?)?;
        let (row, column) = sheet::coordinate(&request.cell)?;
        let address = format!("{}{row}", number_to_column(column).ok_or_else(|| invalid("invalid column"))?);
        let input = request.sheet.checked_sub(1).and_then(|index| sheets(a).ok()?.get(index as usize)).and_then(|sheet| sheet.cells.get(&address)).map(|cell| cell.input.as_str()).filter(|input| input.starts_with('='));
        evaluate_steps::step(&mut model, request, input)
    }
    fn capabilities(&self, _: &Artifact) -> CapabilityReport {
        use Support::*;
        let support = FeatureSupport {
            read: Supported,
            render: Approximate,
            edit: Supported,
            preserve: Supported,
            write: Supported,
            reason: "Worksheet cell inputs and formulas; original cell styles and unrelated parts are preserved".into(),
        };
        [(Feature::NativeRoundtrip, support.clone()), (Feature::Text, support)].into()
    }
    fn supported_persisted_features(&self) -> BTreeSet<String> {
        [self.id().to_owned(), "workbook.xlsm.v1".into()].into()
    }
    fn persisted_features(&self, a: &Artifact) -> DltResult<BTreeSet<String>> {
        sheets(a)?;
        Ok(if a.kind == ArtifactKind::Xlsm {
            self.supported_persisted_features()
        } else {
            [self.id().to_owned()].into()
        })
    }
    fn inspect(&self, a: &Artifact, ids: &[Id]) -> DltResult<Value> {
        let sheets = sheets(a)?;
        let mut out = Vec::new();
        for id in ids {
            if id.contains(':') {
                let (sheet_number, range) = id.split_once('!').ok_or_else(|| invalid("use a cell or range such as 1!A1:B2"))?;
                let index = sheet_number.parse::<usize>().ok().and_then(|s| s.checked_sub(1)).ok_or_else(|| invalid("invalid sheet number"))?;
                let worksheet = sheets.get(index).ok_or_else(|| invalid("unknown sheet"))?;
                let (cells, truncated) = range_cells(worksheet, range)?;
                out.push(json!({"id":id, "sheet":worksheet.name, "range":range, "cells":cells, "truncated":truncated}));
                continue;
            }
            let (sheet, address, _, _) = sheet::target(id)?;
            let sheet = sheets.get(sheet).ok_or_else(|| invalid("unknown sheet"))?;
            let mut entry = json!({"id":id, "sheet":sheet.name, "cell":sheet.cells.get(address)});
            if let Some(note) = sheet.notes.get(address) { entry["note"] = json!(note); }
            if let Some(thread) = sheet.threads.get(address) { entry["thread"] = json!(thread); }
            out.push(entry);
        }
        Ok(Value::Array(out))
    }
    fn prepare_change(
        &self,
        artifact: &Artifact,
        operations: &[Operation],
        ctx: &EngineContext<'_>,
    ) -> DltResult<PreparedChange> {
        self.prepare_edits(artifact, operations, ctx, None)
    }
    fn validate(&self, artifact: &Artifact, _: &EngineContext<'_>) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        if let Ok(sheets) = sheets(artifact) {
            for (index, sheet) in sheets.iter().enumerate() {
                for (address, cell) in &sheet.cells {
                    if cell.input.starts_with('=') && cell.value_kind.as_deref() == Some("error") {
                        diagnostics.push(Diagnostic { code: "FORMULA_ERROR".into(), message: format!("{}!{address}: {}", sheet.name, cell.display), node_id: Some(format!("{}!{address}", index + 1)), blocking: false, params: BTreeMap::new() }.with_param("severity", "warning"));
                    }
                }
            }
        }
        if artifact.native.as_ref().and_then(|n| n.preserved.get(WORKBOOK_CALC_KEY)).is_some_and(|v| v["special_complete"].as_bool() == Some(false) || v["array_complete"].as_bool() == Some(false) || v["source_complete"].as_bool() == Some(false)) {
            diagnostics.push(incomplete_calculation());
        }
        diagnostics
    }
    fn content_digest(&self, a: &Artifact) -> DltResult<ContentDigest> {
        // Displayed results of volatile functions can change on recalculation. Hash the saved inputs.
        let values: Vec<_> = sheets(a)?
            .iter()
            .map(|s| (&s.name, s.cells.iter().filter(|(_, c)| !c.input.is_empty()).map(|(addr, c)| (addr, &c.input)).collect::<Vec<_>>()))
            .collect();
        let annotations: Vec<_> = sheets(a)?.iter().map(|s| (&s.notes, &s.threads)).collect();
        let content = if annotations.iter().all(|(notes, threads)| notes.is_empty() && threads.is_empty()) {
            json!(values)
        } else {
            json!({ "values": values, "annotations": annotations })
        };
        Ok(ContentDigest { content: sha256(canonical_json(&content)?.as_bytes()), data: sha256(&[]) })
    }
    fn layout(&self, _: &Artifact, _: &EngineContext<'_>) -> DltResult<RenderScene> {
        Err(DltError::unsupported("workbooks use a cell grid"))
    }
    fn encode_native(&self, a: &Artifact, ctx: &EngineContext<'_>) -> DltResult<EncodedOutput> {
        Ok(EncodedOutput {
            bytes: ctx.assets.read(&native(a)?.asset)?,
            mime: mime(a.kind).into(),
            editability: Editability::NativeData,
            diagnostics: vec![],
        })
    }
    fn verify_saved(&self, a: &Artifact, bytes: &[u8], _: &EngineContext<'_>) -> DltResult<PreservationVerification> {
        let src = native(a)?;
        let (mut package, _) = zip_headers::open(bytes)?;
        sheet::prepare_view(&mut package)?;
        if sha256(bytes) != src.asset.sha256 || sheet::parts(&package)?.len() != sheets(a)?.len() {
            return Err(DltError::new(ErrorCode::UnsafeRoundtrip, "saved XLSX differs from edited workbook"));
        }
        Ok(PreservationVerification {
            checked_parts: package.names().len() as u32,
            checked_regions: 0,
            diagnostics: vec![],
        })
    }
    fn export(&self, a: &Artifact, req: &ExportRequest, ctx: &EngineContext<'_>) -> DltResult<EncodedOutput> {
        if req.format.eq_ignore_ascii_case(artifact_native_extension(a.kind)) && req.page_indices.is_none() {
            return self.encode_native(a, ctx);
        }
        Err(DltError::unsupported("save the workbook as XLSX"))
    }
}

impl WorkbookEngine {
    /// Move one worksheet between zero-based positions. Adjacent swaps need the original mover for 3-D references.
    pub fn prepare_sheet_move(&self, artifact: &Artifact, from: usize, to: usize, ctx: &EngineContext<'_>) -> DltResult<PreparedChange> {
        let count = sheets(artifact)?.len();
        if from >= count || to >= count { return Err(invalid("worksheet move index out of range")); }
        let mut page_ids = (1..=count).map(|n| n.to_string()).collect::<Vec<_>>();
        let id = page_ids.remove(from);
        page_ids.insert(to, id);
        self.prepare_edits(artifact, &[Operation::ReorderPages { page_ids }], ctx, Some(from))
    }

    fn prepare_edits(&self, artifact: &Artifact, operations: &[Operation], ctx: &EngineContext<'_>, moved_sheet: Option<usize>) -> DltResult<PreparedChange> {
        // Refused up front: the operation loop below has no catch-all, so an unknown operation must not pass through it.
        if operations.iter().any(|op| matches!(op, Operation::UpdateFields)) {
            return Err(DltError::unsupported("operation update_fields is not supported for workbooks"));
        }
        let source = native(artifact)?;
        let (mut package, _) = zip_headers::open(&ctx.assets.read(&source.asset)?)?;
        if opc::has_digital_signature(&package)? {
            return Err(DltError::unsupported("editing a signed workbook would invalidate its signature"));
        }
        let strict = sheet::is_strict(&package)?;
        if strict { sheet::namespaces(&mut package, false)?; }
        let mut parts = sheet::parts(&package)?;
        let mut changed = BTreeSet::new();
        let mut diagnostics = Vec::new();
        let mut workbook_changed = false;
        let mut track_table_refs = false;
        let before = calc::formulas(&package)?;
        // The pivot tables' source values before the batch: the refresh after the batch compares them with the new ones.
        let pivot_before = pivot::snapshot(&package, &parts)?;
        // None: no F9 request. Some(None): recalculate every sheet. Some(Some(index)): recalculate one sheet.
        let mut recalculate: Option<Option<u32>> = None;
        let mut batch_applied = false;
        if operations.len() > 1 && operations.iter().all(|op| matches!(op, Operation::SetText { .. })) {
            let model = read_model(&package.encode()?)?;
            let date_offset = sheet::date_system_offset(&package)?;
            let mut batches = BTreeMap::<usize, Vec<(String, i32, i32, String)>>::new();
            let mut addresses = BTreeSet::new();
            for op in operations {
                let Operation::SetText { node_id, text } = op else { unreachable!() };
                let (s, address, row, col) = sheet::target(node_id)?;
                if text.is_empty() || !addresses.insert((s, row, col)) { batches.clear(); break; }
                let style = model.get_style_for_cell(s as u32, row, col).map_err(invalid)?;
                let input = sheet::user_input(text, &style.num_fmt, date_offset)?;
                if style.quote_prefix || text.starts_with('\'') || input.literal || input.number_format.is_some() { batches.clear(); break; }
                batches.entry(s).or_default().push((address.to_owned(), row, col, input.text));
            }
            let mut updated = Vec::new();
            for (s, cells) in &batches {
                let part = parts.get(*s).ok_or_else(|| invalid("unknown worksheet"))?;
                if sheet::part_kind(&package, part)? != "worksheet" { return Err(DltError::unsupported("sheet is read-only")); }
                if !tabs::visible(&package, *s)? { return Err(DltError::unsupported("worksheet is hidden")); }
                let Some(bytes) = sheet::set_cells(&package, part, cells)? else { updated.clear(); break };
                updated.push((part.clone(), bytes));
            }
            if !updated.is_empty() && updated.len() == batches.len() {
                for (part, bytes) in updated { package.set_part(&part, bytes)?; }
                changed.extend(operations.iter().filter_map(|op| match op { Operation::SetText { node_id, .. } => Some(node_id.clone()), _ => None }));
                workbook_changed = true;
                batch_applied = true;
            }
        }
        for op in operations.iter().filter(|_| !batch_applied) {
            if let Operation::EditOfficeObject { object_id, edit: OfficeEdit::RunMacro { procedure, sheet } } = op {
                if artifact.kind != ArtifactKind::Xlsm {
                    return Err(invalid("macros require an XLSM workbook"));
                }
                let result = macros::run(&package, object_id, procedure, *sheet)?;
                workbook_changed |= !result.writes.is_empty();
                for ((s, r, c), text) in result.writes {
                    if !tabs::visible(&package, s as usize)? {
                        return Err(DltError::unsupported("worksheet is hidden"));
                    }
                    let addr = format!("{}{r}", number_to_column(c).ok_or_else(|| invalid("invalid column"))?);
                    let part = parts.get(s as usize).ok_or_else(|| invalid("invalid macro sheet"))?;
                    if sheet::part_kind(&package, part)? != "worksheet" { return Err(DltError::unsupported("sheet is read-only")); }
                    let bytes = sheet::set_cell(&package, part, &addr, r, c, &text)?;
                    package.set_part(part, bytes)?;
                    changed.insert(format!("{}!{addr}", s + 1));
                }
                for message in result.messages {
                    diagnostics.push(Diagnostic {
                        code: "VBA_MESSAGE".into(),
                        message,
                        blocking: false,
                        node_id: None,
                        params: Default::default(),
                    });
                }
                changed.insert(object_id.clone());
                continue;
            }
            let previously_changed = workbook_changed;
            workbook_changed = true;
            if let Operation::EditOfficeObject { object_id, edit: OfficeEdit::SetCellText { cell, text, confirmed } } = op {
                // A typed entry from the grid: a Stop alert always refuses it, Warning and Information refuse it until confirmed.
                let node_id: Id = format!("{object_id}!{cell}");
                let (s, address, row, col) = sheet::target(&node_id)?;
                let part = parts.get(s).ok_or_else(|| invalid("unknown worksheet"))?;
                if sheet::part_kind(&package, part)? != "worksheet" { return Err(DltError::unsupported("sheet is read-only")); }
                if !tabs::visible(&package, s)? {
                    return Err(DltError::unsupported("worksheet is hidden"));
                }
                let (input, quote) = entry_input(&package, s, row, col, text)?;
                let refusal = validation_check::check_entry(package.part(part)?, s as u32, row, col, &input.text, &|| read_model(&package.encode()?))?;
                if let Some(refusal) = refusal {
                    if refusal.style == WorkbookAlertStyle::Stop {
                        return Err(refused(&refusal, &node_id, false));
                    }
                    if !*confirmed {
                        return Err(refused(&refusal, &node_id, true));
                    }
                }
                if let Some((table, old)) = table_create::header_cell(&package, part, row, col)? {
                    track_table_refs = true;
                    let name = tables::unique_header(&package, part, &table, &old, text)?;
                    table_create::write_cell_text(&mut package, part, address, row, col, &name)?;
                } else {
                    table_create::write_cell_text_with_mode(&mut package, part, address, row, col, &input.text, input.literal)?;
                    sheet::entry_style(&mut package, part, (row, col), input.number_format.as_deref(), quote)?;
                }
                changed.insert(node_id);
                continue;
            }
            if let Operation::EditOfficeObject { object_id, edit } = op {
                edit.refuse_document_options()?;
                let s = object_id.parse::<usize>().ok().and_then(|v| v.checked_sub(1))
                    .ok_or_else(|| invalid("object_id must be a one-based worksheet number"))?;
                let part = parts.get(s).ok_or_else(|| invalid("unknown worksheet"))?;
                // X10: a chart sheet takes the edits of its chart; every other edit needs a worksheet.
                let chart_sheet_edit = matches!(edit, OfficeEdit::EditChart { .. } | OfficeEdit::SetChartData { .. });
                let kind = sheet::part_kind(&package, part)?;
                if kind != "worksheet" && !(kind == "chartsheet" && chart_sheet_edit) {
                    return Err(DltError::unsupported("sheet is read-only"));
                }
                if !matches!(edit, OfficeEdit::SetSheetVisibility { visible: true }) && !tabs::visible(&package, s)? {
                    return Err(DltError::unsupported("worksheet is hidden"));
                }
                if matches!(edit, OfficeEdit::PivotCreate { .. } | OfficeEdit::PivotSetSpec { .. } | OfficeEdit::PivotSetSource { .. } | OfficeEdit::PivotRefresh { .. } | OfficeEdit::PivotDelete { .. }) {
                    let mut values = read_model(&package.encode()?)?;
                    if let OfficeEdit::PivotCreate { new_sheet: true, .. } = edit {
                        let taken: Vec<String> = values.get_worksheets_properties().iter().map(|p| p.name.clone()).collect();
                        tabs::insert(&mut package, s, &pivot::new_sheet_name(&taken))?;
                        parts = sheet::parts(&package)?;
                        changed.extend((s + 1..=parts.len()).map(|id| id.to_string()));
                        values = read_model(&package.encode()?)?;
                    }
                    let names: Vec<String> = values.get_worksheets_properties().iter().map(|p| p.name.clone()).collect();
                    for touched in pivot::apply(&mut package, &values, &names, &parts, s, edit)? {
                        if let Some(index) = parts.iter().position(|p| *p == touched) {
                            changed.insert((index + 1).to_string());
                        }
                    }
                    changed.insert(object_id.clone());
                    continue;
                }
                match edit {
                    OfficeEdit::SetCellNote { cell, author, text } => {
                        if author.get(..3).is_some_and(|prefix| prefix.eq_ignore_ascii_case("tc=")) { return Err(invalid("note author uses a reserved comment prefix")); }
                        notes::set(&mut package, part, cell, author, text)?;
                        changed.insert(format!("{object_id}!{cell}"));
                        continue;
                    }
                    OfficeEdit::DeleteCellNote { cell } => {
                        notes::delete(&mut package, part, cell)?;
                        changed.insert(format!("{object_id}!{cell}"));
                        continue;
                    }
                    OfficeEdit::ThreadedComment { cell, change } => {
                        threaded_comments::apply(&mut package, part, cell, change)?;
                        changed.insert(format!("{object_id}!{cell}"));
                        continue;
                    }
                    OfficeEdit::InsertChart { data, place, chart_type } => {
                        let model = read_model(&package.encode()?)?;
                        chart_edit::insert(&mut package, &model, s, part, data, place, *chart_type)?;
                        changed.insert(object_id.clone());
                    }
                    OfficeEdit::EditChart { index, spec } => {
                        let model = read_model(&package.encode()?)?;
                        chart_edit::edit(&mut package, &model, part, *index, spec)?;
                        changed.insert(object_id.clone());
                    }
                    OfficeEdit::SetDrawingAnchor { index, from, to } => {
                        chart_edit::set_anchor(&mut package, part, *index, *from, *to)?;
                        changed.insert(object_id.clone());
                    }
                    OfficeEdit::SetChartData { index, data } => {
                        let model = read_model(&package.encode()?)?;
                        chart_edit::set_data(&mut package, &model, s, part, *index, data)?;
                        changed.insert(object_id.clone());
                    }
                    OfficeEdit::InsertChartSheet { data, chart_type, name } => {
                        // X10: the chart sheet goes after the last sheet, which the rest of the batch then sees.
                        let model = read_model(&package.encode()?)?;
                        chart_edit::insert_sheet(&mut package, &model, s, data, *chart_type, name)?;
                        parts = sheet::parts(&package)?;
                        changed.insert(parts.len().to_string());
                        changed.insert(object_id.clone());
                    }
                    OfficeEdit::DeleteDrawing { index } => {
                        chart_edit::delete(&mut package, part, *index)?;
                        changed.insert(object_id.clone());
                    }
                    OfficeEdit::SetSheetVisibility { visible } => tabs::set_visibility(&mut package, s, *visible)?,
                    OfficeEdit::SetCalcMode { mode } => calc::set_mode(&mut package, *mode)?,
                    OfficeEdit::Recalculate { sheet: only } => recalculate = Some(*only),
                    OfficeEdit::AddDefinedName { name, scope, refers_to, hidden, comment } => {
                        let model = read_model(&package.encode()?)?;
                        let stored = names::stored_formula(&package, &model, s, refers_to)?;
                        names::add(&mut package, name, *scope, &stored, *hidden, comment.as_deref())?
                    }
                    OfficeEdit::EditDefinedName { name, scope, new_name, new_scope, refers_to, hidden, comment } => {
                        let model = read_model(&package.encode()?)?;
                        let stored = names::stored_formula(&package, &model, s, refers_to)?;
                        names::edit(&mut package, (name, *scope), (new_name, *new_scope), &stored, *hidden, comment.as_deref())?
                    }
                    OfficeEdit::DeleteDefinedName { name, scope } => names::delete(&mut package, name, *scope)?,
                    OfficeEdit::CreateNamesFromSelection { range, top, left, bottom, right } => {
                        let model = read_model(&package.encode()?)?;
                        let sheet_name = model.get_worksheets_properties().get(s).map(|p| p.name.clone()).ok_or_else(|| invalid("unknown worksheet"))?;
                        names::from_selection(&mut package, &model, s, &sheet_name, range, [*top, *left, *bottom, *right])?
                    }
                    OfficeEdit::InsertRows { row, count, .. } => changed.extend(structural::apply(&mut package, s, refshift::Axis::Row, *row, *count, true)?),
                    OfficeEdit::DeleteRows { row, count } => changed.extend(structural::apply(&mut package, s, refshift::Axis::Row, *row, *count, false)?),
                    OfficeEdit::InsertColumns { column, count } => changed.extend(structural::apply(&mut package, s, refshift::Axis::Column, *column, *count, true)?),
                    OfficeEdit::DeleteColumns { column, count } => changed.extend(structural::apply(&mut package, s, refshift::Axis::Column, *column, *count, false)?),
                    OfficeEdit::ColumnWidth { .. } | OfficeEdit::RowHeight { .. } => sheet::edit_dimensions(&mut package, part, edit)?,
                    OfficeEdit::FreezePanes { row, column, view_row, view_column, pane_row, pane_column } => {
                        sheet::freeze_panes(&mut package, part, *row, *column, view_row.unwrap_or(0), view_column.unwrap_or(0), (pane_row.unwrap_or(*row), pane_column.unwrap_or(*column)))?
                    }
                    OfficeEdit::SetRowsHidden { row, count, hidden } => visibility::set_rows_hidden(&mut package, part, *row, *count, *hidden)?,
                    OfficeEdit::SetColumnsHidden { column, count, hidden } => visibility::set_columns_hidden(&mut package, part, *column, *count, *hidden)?,
                    OfficeEdit::OutlineGroup { range, axis, ungroup } => {
                        let (_, ((top, left), (bottom, right))) = style::target(&format!("{object_id}!{range}"))?;
                        match axis {
                            OutlineAxis::Rows => outline::change_rows(&mut package, part, top, bottom, *ungroup)?,
                            OutlineAxis::Columns => outline::change_columns(&mut package, part, left, right, *ungroup)?,
                        }
                    }
                    OfficeEdit::OutlineShowLevels { axis, level } => match axis {
                        OutlineAxis::Rows => outline::show_row_levels(&mut package, part, *level)?,
                        OutlineAxis::Columns => outline::show_column_levels(&mut package, part, *level)?,
                    },
                    OfficeEdit::ProtectSheet { password, allow } => protect::protect_sheet(&mut package, part, password.as_deref(), allow)?,
                    OfficeEdit::UnprotectSheet { password } => protect::unprotect_sheet(&mut package, part, password.as_deref())?,
                    OfficeEdit::ProtectWorkbook { password, structure, windows } => protect::protect_workbook(&mut package, password.as_deref(), *structure, *windows)?,
                    OfficeEdit::UnprotectWorkbook { password } => protect::unprotect_workbook(&mut package, password.as_deref())?,
                    OfficeEdit::SetAutoFilter { range, .. } | OfficeEdit::ApplyFilter { range, .. } | OfficeEdit::ClearFilter { range, .. } | OfficeEdit::ReapplyFilter { range } => {
                        // Applied in operation order, so a later row change (insert, sort, hide) sees the AutoFilter.
                        let values = read_model(&package.encode()?)?;
                        filter::apply(&mut package, s, part, edit, &values)?;
                        changed.insert(format!("{}!{range}", s + 1));
                        continue;
                    }
                    OfficeEdit::CopyRange { from, to, mode } => {
                        changed.extend(copy_range::apply(&mut package, s, from, to, Some(*mode))?);
                        continue;
                    }
                    OfficeEdit::MoveRange { from, to } => {
                        changed.extend(copy_range::apply(&mut package, s, from, to, None)?);
                        continue;
                    }
                    OfficeEdit::AutoFill { source, destination, kind } => {
                        let (_, source_bounds) = style::target(&format!("{object_id}!{source}"))?;
                        let (_, destination_bounds) = style::target(&format!("{object_id}!{destination}"))?;
                        changed.extend(autofill::apply(&mut package, s, source_bounds, destination_bounds, *kind)?);
                        continue;
                    }
                    OfficeEdit::SortRange { range, key_column, descending, header } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        sort::apply(&mut package, part, s, bounds, *key_column, *descending, *header)?;
                        filter::note_sort(&mut package, part, bounds, *key_column, *descending, *header)?;
                        changed.insert(format!("{}!{range}", s + 1));
                        continue;
                    }
                    OfficeEdit::SortRangeKeys { range, keys, header, match_case } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        let sort_keys = keys.iter().map(|key| -> DltResult<sort::SortKey> {
                            Ok(sort::SortKey { column: i32::try_from(key.column).map_err(invalid)?, descending: key.descending, custom: key.custom_order.clone(), colour: sort::colour_sort(key)? })
                        }).collect::<DltResult<Vec<_>>>()?;
                        sort::apply_keys(&mut package, part, s, bounds, &sort_keys, *header, *match_case)?;
                        if let Some(first) = keys.first() { filter::note_sort(&mut package, part, bounds, first.column, first.descending, *header)?; }
                        changed.insert(format!("{}!{range}", s + 1));
                        continue;
                    }
                    OfficeEdit::RemoveDuplicates { range, columns, header } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        let columns = columns.iter().map(|column| i32::try_from(*column).map_err(invalid)).collect::<DltResult<Vec<_>>>()?;
                        sort::remove_duplicates(&mut package, part, s, bounds, &columns, *header)?;
                        changed.insert(format!("{}!{range}", s + 1));
                        continue;
                    }
                    OfficeEdit::Subtotal { range, group_column, function, columns, header } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        let group_column = i32::try_from(*group_column).map_err(invalid)?;
                        let columns = columns.iter().map(|column| i32::try_from(*column).map_err(invalid)).collect::<DltResult<Vec<_>>>()?;
                        changed.extend(subtotal::apply(&mut package, (part, s), bounds, group_column, *function, &columns, *header)?);
                        continue;
                    }
                    OfficeEdit::TextToColumns { range, split, columns } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        changed.extend(text_split::apply(&mut package, part, s, bounds, split, columns)?);
                        continue;
                    }
                    OfficeEdit::SetBorders { range, preset, color } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        style::borders(&mut package, part, bounds, *preset, color.as_deref())?;
                        changed.insert(format!("{}!{range}", s + 1));
                        continue;
                    }
                    OfficeEdit::ClearCells { range, what } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        if *what == ClearCellsWhat::All {
                            threaded_comments::clear_range(&mut package, part, bounds)?;
                            notes::clear_range(&mut package, part, bounds)?;
                        }
                        if *what != ClearCellsWhat::Formats {
                            let bytes = package.part(part)?;
                            let doc = sheet::document(bytes)?;
                            let mut cells = Vec::new();
                            for cell in doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "c" && n.tag_name().namespace() == Some("http://schemas.openxmlformats.org/spreadsheetml/2006/main") && n.parent().is_some_and(|p| p.tag_name().name() == "row")) {
                                if !cell.children().any(|n| n.is_element() && matches!(n.tag_name().name(), "v" | "f" | "is")) { continue; }
                                let addr = cell.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?;
                                let (row, col) = sheet::coordinate(addr)?;
                                if (bounds.0.0..=bounds.1.0).contains(&row) && (bounds.0.1..=bounds.1.1).contains(&col) {
                                    cells.push((addr.to_owned(), row, col));
                                }
                            }
                            for (addr, row, col) in cells {
                                let bytes = sheet::set_cell(&package, part, &addr, row, col, "")?;
                                package.set_part(part, bytes)?;
                            }
                        }
                        if *what != ClearCellsWhat::Contents { style::clear_formats(&mut package, part, bounds)?; }
                        if *what == ClearCellsWhat::All { style::unmerge_inside(&mut package, part, bounds)?; }
                        changed.insert(format!("{}!{range}", s + 1));
                        continue;
                    }
                    OfficeEdit::CellFormat { range, number_format, wrap_text } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        style::format(&mut package, part, bounds, number_format.as_deref(), *wrap_text)?;
                        if wrap_text.is_some() { autofit::fit_rows(&mut package, part, (bounds.0.0, bounds.1.0))?; }
                        changed.insert(format!("{}!{range}", s + 1));
                        continue;
                    }
                    OfficeEdit::CellIndent { range, delta } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        style::indent(&mut package, part, bounds, *delta)?;
                        changed.insert(format!("{}!{range}", s + 1));
                        continue;
                    }
                    OfficeEdit::CellUnderline { range, kind } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        style::underline(&mut package, part, bounds, *kind)?;
                        changed.insert(format!("{}!{range}", s + 1));
                        continue;
                    }
                    OfficeEdit::InsertCells { range, shift } => {
                        let op = match shift { InsertShift::Right => cellband::Op::InsertRight, InsertShift::Down => cellband::Op::InsertDown };
                        changed.extend(cellband::apply(&mut package, s, cellband::Band::new(range, op)?)?);
                        continue;
                    }
                    OfficeEdit::DeleteCells { range, shift } => {
                        let op = match shift { DeleteShift::Left => cellband::Op::DeleteLeft, DeleteShift::Up => cellband::Op::DeleteUp };
                        changed.extend(cellband::apply(&mut package, s, cellband::Band::new(range, op)?)?);
                        continue;
                    }
                    OfficeEdit::SetPageSetup { setup } => page_setup::set(&mut package, part, s, setup)?,
                    OfficeEdit::InsertPageBreak { row, column } => page_setup::break_at(&mut package, part, *row, *column, true)?,
                    OfficeEdit::RemovePageBreak { row, column } => page_setup::break_at(&mut package, part, *row, *column, false)?,
                    OfficeEdit::SetPrintArea { range } => page_setup::print_area(&mut package, s, range.as_deref())?,
                    OfficeEdit::SetPrintTitles { rows, columns } => page_setup::print_titles(&mut package, s, rows.as_deref(), columns.as_deref())?,
                    OfficeEdit::AddConditionalFormat { .. } | OfficeEdit::EditConditionalFormat { .. } | OfficeEdit::DeleteConditionalFormat { .. }
                    | OfficeEdit::MoveConditionalFormat { .. } | OfficeEdit::ClearConditionalFormats { .. } | OfficeEdit::SetDataBarOptions { .. } => {
                        let sheet_bytes = package.part(part)?.to_vec();
                        let styles = package.part("xl/styles.xml").map(|b| b.to_vec()).unwrap_or_default();
                        let (updated, styles_out) = cond_format::apply(&sheet_bytes, &styles, edit)?;
                        package.set_part(part, updated)?;
                        if styles_out != styles {
                            package.set_part("xl/styles.xml", styles_out)?;
                        }
                    }
                    OfficeEdit::SetDataValidation { .. } | OfficeEdit::ClearDataValidation { .. } => {
                        let sheet_bytes = package.part(part)?.to_vec();
                        let updated = data_validation::apply(&sheet_bytes, edit)?;
                        package.set_part(part, updated)?;
                    }
                    OfficeEdit::SetSheetView { show_grid_lines, show_headers, zoom_scale } => {
                        view_options::set_sheet_view(&mut package, part, *show_grid_lines, *show_headers, *zoom_scale)?
                    }
                    OfficeEdit::IgnoreErrors { sqref, rules } => ignored_errors::add(&mut package, part, sqref, rules)?,
                    OfficeEdit::ResetIgnoredErrors => ignored_errors::reset(&mut package, part)?,
                    OfficeEdit::SetWindowSplit { row, column, x, y, view_row, view_column, active, selections } => {
                        view_options::split_op(&mut package, part, *row, *column, *x, *y, (*view_row, *view_column), active.as_deref(), selections.as_ref())?
                    }
                    OfficeEdit::ApplyCellStyle { range, name } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        cell_styles::apply(&mut package, part, bounds, name)?
                    }
                    OfficeEdit::AddCellStyle { name, patch } => cell_styles::add(&mut package, name, patch)?,
                    OfficeEdit::EditCellStyle { name, patch } => cell_styles::edit(&mut package, name, patch)?,
                    OfficeEdit::DeleteCellStyle { name } => cell_styles::delete(&mut package, name)?,
                    OfficeEdit::RenameCellStyle { name, new_name } => cell_styles::rename(&mut package, name, new_name)?,
                    OfficeEdit::CreateTable { range, name, header, style: table_style } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        table_create::create(&mut package, part, bounds, *header, name.as_deref(), table_style.as_deref())?
                    }
                    OfficeEdit::ResizeTable { name, range } => {
                        let (_, bounds) = style::target(&format!("{object_id}!{range}"))?;
                        table_create::resize(&mut package, part, name, bounds)?
                    }
                    OfficeEdit::SetTableStyle { name, style: table_style, show_first_column, show_last_column, show_row_stripes, show_column_stripes } => {
                        table_create::set_style(&mut package, part, name, table_style, [*show_first_column, *show_last_column, *show_row_stripes, *show_column_stripes])?
                    }
                    OfficeEdit::SetTableTotalsRow { name, visible } => table_create::set_totals_row(&mut package, part, name, *visible)?,
                    OfficeEdit::SetTableTotal { name, column, function } => table_create::set_total(&mut package, part, name, *column, *function)?,
                    OfficeEdit::RenameTable { name, new_name } => {
                        table_create::rename(&mut package, part, name, new_name)?;
                        track_table_refs = true;
                    }
                    OfficeEdit::ConvertTableToRange { name } => table_convert::convert(&mut package, part, name)?,
                    OfficeEdit::SetTableHeaderRow { name, visible } => table_create::set_header_row(&mut package, part, name, *visible)?,
                    OfficeEdit::SetTableFilterButton { name, visible } => table_create::set_filter_button(&mut package, part, name, *visible)?,
                    OfficeEdit::SetTableCalculatedColumn { name, column, formula } => table_create::set_calculated_column(&mut package, part, name, *column, formula)?,
                    OfficeEdit::PaintFormats { source, from, to } => {
                        let source_index = (*source as usize).checked_sub(1).ok_or_else(|| invalid("invalid source worksheet"))?;
                        let source_part = parts.get(source_index).ok_or_else(|| invalid("unknown source worksheet"))?.clone();
                        let (_, source_bounds) = style::target(&format!("{source}!{from}"))?;
                        let (_, dest_bounds) = style::target(&format!("{object_id}!{to}"))?;
                        format_paint::paint(&mut package, &source_part, source_bounds, part, dest_bounds)?
                    }
                    OfficeEdit::ReplaceText { range, find, replace: replacement, options } => {
                        let bounds = match range {
                            Some(range) => Some(style::target(&format!("{object_id}!{range}"))?.1),
                            None => None,
                        };
                        let has_tables = !table_create::sheet_tables(&package, part)?.is_empty();
                        let cells = replace::replace_cells(&mut package, part, bounds, find, replacement, options)?;
                        diagnostics.push(Diagnostic {
                            code: "WORKBOOK_REPLACE_COUNT".into(), message: "Cells replaced".into(), node_id: Some(object_id.clone()),
                            blocking: false, params: BTreeMap::from([("count".into(), json!(cells.len()))]),
                        });
                        if cells.is_empty() {
                            workbook_changed = previously_changed;
                        } else {
                            track_table_refs |= has_tables;
                            changed.extend(cells.into_iter().map(|address| format!("{object_id}!{address}")));
                        }
                        continue;
                    }
                    _ => sheet::edit_merge(&mut package, part, edit)?,
                }
                changed.insert(object_id.clone());
                continue;
            }
            if let Operation::SetStyle { node_ids, patch } = op {
                patch.check()?;
                for id in node_ids {
                    let (s, range) = style::target(id)?;
                    let part = parts.get(s).ok_or_else(|| invalid("unknown worksheet"))?;
                    if sheet::part_kind(&package, part)? != "worksheet" { return Err(DltError::unsupported("sheet is read-only")); }
                    if !tabs::visible(&package, s)? {
                        return Err(DltError::unsupported("worksheet is hidden"));
                    }
                    style::apply(&mut package, part, range, patch)?;
                    if patch.fields().iter().any(|f| matches!(f, StyleField::FontSize | StyleField::FontFamily)) {
                        autofit::fit_rows(&mut package, part, (range.0.0, range.1.0))?;
                    }
                    changed.insert(id.clone());
                }
                continue;
            }
            match op {
                Operation::InsertPage { index, page } => {
                    if !page.nodes.is_empty() || !page.notes.is_empty() || page.role.is_some() {
                        return Err(DltError::unsupported("only empty worksheets can be inserted"));
                    }
                    tabs::insert(&mut package, *index as usize, page.name.as_deref().ok_or_else(|| invalid("worksheet name required"))?)?;
                    parts = sheet::parts(&package)?;
                    changed.insert(page.id.clone());
                    continue;
                }
                Operation::RenamePage { page_id, name } => {
                    tabs::rename(&mut package, page_id, name.as_deref().ok_or_else(|| invalid("worksheet name required"))?)?;
                    changed.insert(page_id.clone());
                    continue;
                }
                Operation::RemovePage { page_id } => {
                    tabs::remove(&mut package, page_id)?;
                    parts = sheet::parts(&package)?;
                    changed.insert(page_id.clone());
                    continue;
                }
                Operation::ReorderPages { page_ids } => {
                    tabs::reorder(&mut package, page_ids, moved_sheet)?;
                    parts = sheet::parts(&package)?;
                    changed.extend(page_ids.iter().cloned());
                    continue;
                }
                _ => {}
            }
            let Operation::SetText { node_id, text } = op else {
                return Err(DltError::unsupported("workbooks support cell edits and appending worksheets"));
            };
            let (s, address, row, col) = sheet::target(node_id)?;
            let part = parts.get(s).ok_or_else(|| invalid("unknown worksheet"))?;
            if sheet::part_kind(&package, part)? != "worksheet" { return Err(DltError::unsupported("sheet is read-only")); }
            if !tabs::visible(&package, s)? {
                return Err(DltError::unsupported("worksheet is hidden"));
            }
            // A typed entry is checked against the data validation of its cell: a stop alert refuses it, the others are reported.
            let (input, quote) = entry_input(&package, s, row, col, text)?;
            let refusal = validation_check::check_entry(package.part(part)?, s as u32, row, col, &input.text, &|| read_model(&package.encode()?))?;
            if let Some(refusal) = refusal {
                match refusal.style {
                    WorkbookAlertStyle::Stop => return Err(refused(&refusal, node_id, false)),
                    style => diagnostics.push(Diagnostic {
                        code: "DATA_VALIDATION".into(),
                        message: refusal.message,
                        blocking: false,
                        node_id: Some(node_id.clone()),
                        params: BTreeMap::from([("style".to_owned(), json!(format!("{style:?}").to_lowercase()))]),
                    }),
                }
            }
            if let Some((table, old)) = table_create::header_cell(&package, part, row, col)? {
                track_table_refs = true;
                let name = tables::unique_header(&package, part, &table, &old, text)?;
                table_create::write_cell_text(&mut package, part, address, row, col, &name)?;
            } else {
                table_create::write_cell_text_with_mode(&mut package, part, address, row, col, &input.text, input.literal)?;
                sheet::entry_style(&mut package, part, (row, col), input.number_format.as_deref(), quote)?;
            }
            changed.insert(node_id.clone());
        }
        if !workbook_changed {
            return Ok(PreparedChange {
                artifact: artifact.clone(),
                changed_ids: changed.into_iter().collect(),
                diagnostics,
            });
        }
        // Manual mode recalculates only the formulas this batch changed, plus the sheet or workbook of an F9 request.
        // Automatic mode, F9 on the whole workbook, and every batch that is not manual recalculate everything.
        let manual = calc::mode(&package)? == WorkbookCalcMode::Manual;
        let after = calc::formulas(&package)?;
        let mut recalc = calc::changed(&before, &after);
        if track_table_refs {
            for &(s, row, col) in &recalc {
                let column = number_to_column(col).ok_or_else(|| invalid("invalid column"))?;
                changed.insert(format!("{}!{column}{row}", s + 1));
            }
        }
        if let Some(only) = recalculate {
            recalc.extend(calc::keys(&after, only.map(|s| s as usize)));
        }
        let only = (manual && recalculate != Some(None)).then_some(&recalc);
        let (mut model, mut state) = calculate(&package, None, only)?;
        // A pivot table whose source values changed is refreshed in this revision, so the grid and the saved file show its new cells.
        let synced = pivot::sync(&mut package, &parts, pivot_before.as_ref(), &model)?;
        for part in &synced.sheets {
            if let Some(index) = parts.iter().position(|p| p == part) {
                changed.insert((index + 1).to_string());
            }
        }
        for (table, message) in synced.failed {
            diagnostics.push(Diagnostic { code: "PIVOT_REFRESH_FAILED".into(), message: format!("{table}: {message}"), blocking: false, node_id: None, params: Default::default() }.with_param("severity", "warning"));
        }
        if !synced.sheets.is_empty() {
            // Formulas can depend on the refreshed totals. Save and display the same calculation.
            (model, state) = calculate(&package, None, only)?;
        }
        if !state.special_complete || !state.array_complete || !state.source_complete { diagnostics.push(incomplete_calculation()); }
        let no_cells = BTreeSet::new();
        sheet::refresh_calculation_in(&mut package, &parts, &model, &state.surrogates, if state.safety_tracked { only } else { Some(&no_cells) }, !manual)?;
        // The new view replaces every cell. Cloning the old grid can double peak memory.
        let mut next = Artifact {
            schema_version: artifact.schema_version, id: artifact.id.clone(), kind: artifact.kind, revision: artifact.revision,
            title: artifact.title.clone(), engine_id: artifact.engine_id.clone(), origin: artifact.origin.clone(),
            body: ArtifactBody::Workbook(view(&model, &package)?), native: artifact.native.clone(),
            capabilities: artifact.capabilities.clone(), figure_links: artifact.figure_links.clone(),
            design_system: artifact.design_system.clone(), publishes_design_system: artifact.publishes_design_system,
            diagnostics: artifact.diagnostics.clone(),
        };
        let native = next.native.as_mut().ok_or_else(|| invalid("missing native workbook"))?;
        native.preserved.extend(workbook_side_data(&package, state, &mut model)?);
        if strict { sheet::namespaces(&mut package, true)?; }
        native.asset = ctx.assets.put(&package.encode()?, mime(artifact.kind))?;
        native.preservation = package.preservation_manifest();
        Ok(PreparedChange { artifact: next, changed_ids: changed.into_iter().collect(), diagnostics })
    }
}
