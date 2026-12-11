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
mod tests;
pub struct WorkbookEngine;
const MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// Adjust relative cell references when a formula is copied to another position.
pub fn translate_formula(formula: &str, row_offset: i64, column_offset: i64) -> DltResult<String> {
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
    let package = Package::open(bytes)?;
    let parts = sheet::parts(&package)?;
    let part = parts.get(sheet).ok_or_else(|| invalid("unknown worksheet"))?;
    let refusal = validation_check::check_entry(package.part(part)?, sheet as u32, row, column, text, &|| read_model(bytes))?;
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
    let after = read_model(&pkg.encode()?)?;
    sheet::refresh_calculation(&mut pkg, &parts, &after)?;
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
/// on a loop are calculated as before. `None` when no cell changes.
fn uncached_formulas_as_empty_text(prepared: &[u8]) -> DltResult<Option<Vec<u8>>> {
    let mut package = Package::open(prepared)?;
    let mut edited_any = false;
    for part in sheet::parts(&package)? {
        if sheet::part_kind(&package, &part)? != "worksheet" {
            continue;
        }
        let edits = {
            let bytes = package.part(&part)?;
            let doc = sheet::document(bytes)?;
            let mut edits = Vec::new();
            for cell in doc.descendants().filter(|c| c.has_tag_name(("http://schemas.openxmlformats.org/spreadsheetml/2006/main", "c")) && c.attribute("t").is_none()) {
                let Some(formula) = sheet::child(cell, "f") else {
                    continue;
                };
                if formula.attribute("t") == Some("array") || sheet::child(cell, "v").is_some() {
                    continue;
                }
                edits.push(designllm_package::xml::set_attribute(bytes, &cell.range(), "t", "str")?);
                edits.push(designllm_package::xml::insert_at(formula.range().end, r#"<v xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"></v>"#));
            }
            edits
        };
        if !edits.is_empty() {
            let edited = designllm_package::xml::apply_checked(package.part(&part)?, edits)?;
            package.set_part(&part, edited)?;
            edited_any = true;
        }
    }
    if !edited_any {
        return Ok(None);
    }
    Ok(Some(package.encode()?))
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
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CalcState {
    pub(crate) mode: WorkbookCalcMode,
    pub(crate) pending: bool,
}

/// The workbook-level state the desktop reads from `NativeSource::preserved`. `model` is the calculation of the workbook: the
/// engine's 값 of the formula names is evaluated in it, after the caller has read the sheets from it.
fn workbook_side_data(package: &Package, state: CalcState, model: &mut Model<'_>) -> DltResult<Vec<(String, Value)>> {
    let mut rows = names::list(package)?;
    names::engine_values(model, &mut rows)?;
    Ok(vec![
        (WORKBOOK_CALC_KEY.to_owned(), json!({ "mode": state.mode, "pending": state.pending })),
        (WORKBOOK_NAMES_KEY.to_owned(), names::to_json(&rows)),
    ])
}

fn read_model(bytes: &[u8]) -> DltResult<Model<'static>> {
    Ok(read_calc(bytes, Some(&BTreeSet::new()))?.0)
}

/// Loads and evaluates the workbook. In manual mode the formula cells outside `recalc` show their cached results; `None`
/// recalculates every formula cell.
fn read_calc(bytes: &[u8], recalc: Option<&BTreeSet<calc::Key>>) -> DltResult<(Model<'static>, CalcState)> {
    let (prepared, special_functions) = sheet::calculation_copy(bytes)?;
    let prepared = uncached_formulas_as_empty_text(&prepared)?.map_or(prepared, std::borrow::Cow::Owned);
    let prepared = names::bind_for_calculation(&prepared)?.map_or(prepared, std::borrow::Cow::Owned);
    let mut workbook = std::panic::catch_unwind(|| load_from_xlsx_bytes(&prepared, "Workbook", "en", "UTC"))
        .map_err(|_| invalid("unsupported workbook structure in calculation import"))?
        .map_err(invalid)?;
    if workbook.worksheets.is_empty() {
        return Err(invalid("no worksheets"));
    }
    filter::register_tables(&prepared, &mut workbook)?;
    table_create::register(&prepared, &mut workbook)?;
    let mut model = Model::from_workbook(workbook, "en").map_err(invalid)?;
    model.evaluate();
    if special_functions {
        special::apply(&mut model);
    }
    let package = Package::open(bytes)?;
    let mode = calc::mode(&package)?;
    let mut pending = false;
    if let (WorkbookCalcMode::Manual, Some(recalc)) = (mode, recalc) {
        pending = calc::restore(&mut model, &calc::formulas(&package)?, recalc)?;
    }
    Ok((model, CalcState { mode, pending }))
}


fn format_summary_number(value: f64, code: &str) -> String {
    if code == "# ?/?" && value.is_finite() {
        let whole = value.abs().floor();
        let fraction = value.abs() - whole;
        let (numerator, denominator) = (1..=9).map(|d| ((fraction * f64::from(d)).round() as u32, d))
            .min_by(|(a, b), (c, d)| (fraction - f64::from(*a) / f64::from(*b)).abs().total_cmp(&(fraction - f64::from(*c) / f64::from(*d)).abs())).unwrap();
        let sign = if value < 0.0 { "-" } else { "" };
        if numerator == 0 { return format!("{sign}{whole:.0}"); }
        if numerator == denominator { return format!("{sign}{:.0}", whole + 1.0); }
        return if whole == 0.0 { format!("{sign}{numerator}/{denominator}") } else { format!("{sign}{whole:.0} {numerator}/{denominator}") };
    }
    let mut normalized = String::new();
    let (mut escaped, mut quoted) = (false, false);
    for ch in code.chars() {
        if ch == '₩' && !escaped && !quoted { normalized.push('\\'); }
        normalized.push(ch);
        if ch == '"' && !escaped { quoted = !quoted; }
        if escaped { escaped = false; } else if !quoted && matches!(ch, '\\' | '_' | '*') { escaped = true; }
    }
    ironcalc::base::number_format::format_number(value, &normalized, "en").text
}

/// The displayed text of a cell. `own_code` marks a format the reader chose (a built-in id in the user's locale) that the model
/// does not apply, so a number is formatted with `code` here.
fn workbook_display(model: &Model, sheet: u32, row: i32, column: i32, code: &str, own_code: bool) -> DltResult<String> {
    use ironcalc::base::cell::CellValue;
    let value = model.get_cell_value_by_index(sheet, row, column).map_err(invalid)?;
    if let CellValue::Number(number) = value {
        if own_code || code == "# ?/?" || code.contains('₩') { return Ok(format_summary_number(number, code)); }
    }
    model.get_formatted_cell_value(sheet, row, column).map_err(invalid)
}

fn view(model: &Model, package: &Package) -> DltResult<Vec<Worksheet>> {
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
    let tables_by_sheet = tables::tables_by_sheet(&package).unwrap_or_default();
    let cell_styles = cell_styles::list(&package);
    for (index, target) in sheets.iter_mut().enumerate() {
        target.tables = tables_by_sheet.get(index).cloned().unwrap_or_default();
        target.cell_styles = cell_styles.clone();
        let Some(part) = parts.get(index) else { continue };
        if let Ok(bytes) = package.part(part) {
            target.conditional_formats = cond_format::view(bytes, &styles).unwrap_or_default();
            target.data_validations = data_validation::view(bytes).unwrap_or_default();
        }
    }
    let book = sheet::document(package.part("xl/workbook.xml")?)?;
    for (target, tab) in sheets.iter_mut().zip(book.descendants().filter(|n| n.is_element() && n.tag_name().name() == "sheet")) {
        target.very_hidden = tab.attribute("state") == Some("veryHidden");
        target.visible = tab.attribute("state").unwrap_or("visible") == "visible";
    }
    // Alignment that ironcalc does not model (indent, text rotation) comes from the sheet's cell styles (X5-E).
    let xfs = xf::cell_xfs(&package)?;
    let extras_by_sheet = sheet::parts(&package)?
        .iter()
        .map(|part| xf::sheet_extras(&package, part, &xfs))
        .collect::<DltResult<Vec<_>>>()?;
    for pos in model.get_all_cells() {
        let (s, r, c) = (pos.index, pos.row, pos.column);
        let address = format!("{}{r}", number_to_column(c).ok_or_else(|| invalid("invalid column"))?);
        let style = model.get_style_for_cell(s, r, c).map_err(invalid)?;
        let extras = extras_by_sheet.get(s as usize).and_then(|m| m.get(&(r as u32, c as u32))).copied().unwrap_or_default();
        let color =
            |value: &ironcalc::base::types::Color| (!value.is_none()).then(|| value.to_rgb(&model.workbook.theme));
        // A built-in format takes its code from the user's locale (see `builtin_formats`); the model's code is the fallback.
        let builtin = builtin_formats::builtin_code(extras.num_fmt_id);
        let num_fmt: &str = builtin.unwrap_or(style.num_fmt.as_str());
        let sheet = &mut sheets[s as usize];
        sheet.rows = sheet.rows.max(r as u32);
        sheet.columns = sheet.columns.max(c as u32);
        sheet.cells.insert(
            address,
            WorkbookCell {
                input: model.get_localized_cell_content(s, r, c).map_err(invalid)?,
                display: workbook_display(model, s, r, c, num_fmt, builtin.is_some())?,
                bold: style.font.b,
                italic: style.font.i,
                color: color(&style.font.color),
                fill: color(&style.fill.color),
                number_format: num_fmt.to_owned(),
                font_family: style.font.name.clone(),
                font_size: f64::from(style.font.sz),
                underline: style.font.u,
                underline_kind: None,
                numeric_value: match model.get_cell_value_by_index(s, r, c).map_err(invalid)? {
                    ironcalc::base::cell::CellValue::Number(n) if n.is_finite() => Some(n),
                    _ => None,
                },
                value_kind: Some({
                    use ironcalc::base::types::CellType;
                    if matches!(model.get_cell_value_by_index(s, r, c).map_err(invalid)?, ironcalc::base::cell::CellValue::None) {
                        "empty"
                    } else { match model.get_cell_type(s, r, c).map_err(invalid)? {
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
            },
        );
    }
    let styles = package.part("xl/styles.xml").ok().and_then(|b| sheet::document(b).ok());
    let colors = color::Colors::new(package, styles.as_ref());
    let width_padding = sheet::normal_width_padding(package);
    for (index, part) in sheet::parts(package)?.iter().enumerate() {
        let doc = sheet::document(package.part(part)?)?;
        let root = doc.root_element();
        let target = &mut sheets[index];
        if sheet::part_kind(package, part)? != "worksheet" {
            target.sheet_kind = Some(sheet::part_kind(package, part)?.to_owned());
            // A chart sheet shows its chart (X5-F); the other kinds have no drawings the grid draws.
            if target.sheet_kind.as_deref() == Some("chartsheet") {
                target.drawings = drawings::chart_sheet_view(package, part, root).unwrap_or_default();
            }
            continue;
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
        if let Some(styles) = &styles {
            let style_root = styles.root_element();
            for cell in root.descendants().filter(|n| n.is_element() && n.tag_name().name() == "c") {
                let Some(output) = cell.attribute("r").and_then(|a| target.cells.get_mut(a)) else { continue };
                let xf_index = cell.attribute("s").unwrap_or("0").parse::<usize>().map_err(invalid)?;
                let xf = sheet::child(style_root, "cellXfs").and_then(|n| n.children().filter(|n| n.is_element()).nth(xf_index));
                let font_index = xf.and_then(|n| n.attribute("fontId")).unwrap_or("0").parse::<usize>().map_err(invalid)?;
                let font = sheet::child(style_root, "fonts").and_then(|n| n.children().filter(|n| n.is_element()).nth(font_index));
                if let Some(size) = font.and_then(|n| sheet::child(n, "sz")).and_then(|n| n.attribute("val")) { output.font_size = size.parse().map_err(invalid)?; }
                output.underline_kind = Some(font.and_then(|n| sheet::child(n, "u")).map_or("none", |n| match n.attribute("val") { Some("0" | "false" | "none") => "none", Some("double") => "double", Some("singleAccounting") => "singleAccounting", Some("doubleAccounting") => "doubleAccounting", _ => "single" }).to_owned());
                if let Some(alignment) = xf.and_then(|n| sheet::child(n, "alignment")) {
                    if let Some(horizontal) = alignment.attribute("horizontal") { output.align = horizontal.to_owned(); }
                }
                match cell.attribute("t") {
                    Some("s" | "inlineStr" | "str") if sheet::child(cell, "f").is_none() => output.value_kind = Some("text".into()),
                    Some("b") => output.value_kind = Some("boolean".into()),
                    Some("e") => output.value_kind = Some("error".into()),
                    Some("d") => output.value_kind = Some("date".into()),
                    _ if sheet::child(cell, "v").is_none() && sheet::child(cell, "f").is_none() && sheet::child(cell, "is").is_none() => output.value_kind = Some("empty".into()),
                    _ => {}
                }
                colors.apply(style_root, xf, output);
            }
        }
    }
    Ok(sheets)
}

fn from_bytes(kind: ArtifactKind, bytes: &[u8], asset: AssetRef, title: &str, origin: &str) -> DltResult<Artifact> {
    let package = Package::open(bytes)?;
    sheet::parts(&package)?;
    if sheet::kind(&package)? != kind {
        return Err(invalid("workbook format does not match its file extension"));
    }
    let (mut model, state) = read_calc(bytes, Some(&BTreeSet::new()))?;
    let body = ArtifactBody::Workbook(view(&model, &package)?);
    let mut artifact = Artifact::new(kind, title, WorkbookEngine.id(), body);
    artifact.native = Some(NativeSource {
        asset,
        preserved: workbook_side_data(&package, state, &mut model)?.into_iter().collect(),
        mappings: BTreeMap::new(),
        preservation: package.preservation_manifest(),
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
            cells.push(json!({"address": address, "cell": worksheet.cells.get(&address)}));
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
        macros::list(&Package::open(&ctx.assets.read(&native(a)?.asset)?)?)
    }
    fn evaluate_step(&self, a: &Artifact, ctx: &EngineContext<'_>, request: &WorkbookEvaluateStep) -> DltResult<WorkbookEvaluateStepResult> {
        let mut model = read_model(&ctx.assets.read(&native(a)?.asset)?)?;
        evaluate_steps::step(&mut model, request)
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
            out.push(json!({"id":id, "sheet":sheet.name, "cell":sheet.cells.get(address)}));
        }
        Ok(Value::Array(out))
    }
    fn prepare_change(
        &self,
        artifact: &Artifact,
        operations: &[Operation],
        ctx: &EngineContext<'_>,
    ) -> DltResult<PreparedChange> {
        let source = native(artifact)?;
        let mut package = Package::open(&ctx.assets.read(&source.asset)?)?;
        if opc::has_digital_signature(&package)? {
            return Err(DltError::unsupported("editing a signed workbook would invalidate its signature"));
        }
        let mut parts = sheet::parts(&package)?;
        let mut changed = BTreeSet::new();
        let mut diagnostics = Vec::new();
        let mut workbook_changed = false;
        let before = calc::formulas(&package)?;
        // None: no F9 request. Some(None): recalculate every sheet. Some(Some(index)): recalculate one sheet.
        let mut recalculate: Option<Option<u32>> = None;
        for op in operations {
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
                let refusal = validation_check::check_entry(package.part(part)?, s as u32, row, col, text, &|| read_model(&package.encode()?))?;
                if let Some(refusal) = refusal {
                    if refusal.style == WorkbookAlertStyle::Stop {
                        return Err(refused(&refusal, &node_id, false));
                    }
                    if !*confirmed {
                        return Err(refused(&refusal, &node_id, true));
                    }
                }
                table_create::write_cell_text(&mut package, part, address, row, col, text)?;
                changed.insert(node_id);
                continue;
            }
            if let Operation::EditOfficeObject { object_id, edit } = op {
                let s = object_id.parse::<usize>().ok().and_then(|v| v.checked_sub(1))
                    .ok_or_else(|| invalid("object_id must be a one-based worksheet number"))?;
                let part = parts.get(s).ok_or_else(|| invalid("unknown worksheet"))?;
                if sheet::part_kind(&package, part)? != "worksheet" {
                    return Err(DltError::unsupported("sheet is read-only"));
                }
                if !matches!(edit, OfficeEdit::SetSheetVisibility { visible: true }) && !tabs::visible(&package, s)? {
                    return Err(DltError::unsupported("worksheet is hidden"));
                }
                if matches!(edit, OfficeEdit::PivotCreate { .. } | OfficeEdit::PivotSetSpec { .. } | OfficeEdit::PivotSetSource { .. } | OfficeEdit::PivotRefresh { .. } | OfficeEdit::PivotDelete { .. }) {
                    let values = read_model(&package.encode()?)?;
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
                        names::edit(&mut package, name, *scope, new_name, *new_scope, &stored, *hidden, comment.as_deref())?
                    }
                    OfficeEdit::DeleteDefinedName { name, scope } => names::delete(&mut package, name, *scope)?,
                    OfficeEdit::CreateNamesFromSelection { range, top, left, bottom, right } => {
                        let model = read_model(&package.encode()?)?;
                        let sheet_name = model.get_worksheets_properties().get(s).map(|p| p.name.clone()).ok_or_else(|| invalid("unknown worksheet"))?;
                        names::from_selection(&mut package, &model, s, &sheet_name, range, [*top, *left, *bottom, *right])?
                    }
                    OfficeEdit::InsertRows { row, count } => changed.extend(structural::apply(&mut package, s, refshift::Axis::Row, *row, *count, true)?),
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
                        changed.extend(subtotal::apply(&mut package, part, s, bounds, group_column, *function, &columns, *header)?);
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
                    OfficeEdit::RenameTable { name, new_name } => table_create::rename(&mut package, part, name, new_name)?,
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
                        replace::replace(&mut package, part, bounds, find, replacement, options)?;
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
                    tabs::reorder(&mut package, page_ids)?;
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
            let refusal = validation_check::check_entry(package.part(part)?, s as u32, row, col, text, &|| read_model(&package.encode()?))?;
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
            table_create::write_cell_text(&mut package, part, address, row, col, text)?;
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
        if let Some(only) = recalculate {
            recalc.extend(calc::keys(&after, only.map(|s| s as usize)));
        }
        let only = (manual && recalculate != Some(None)).then_some(&recalc);
        let (mut model, state) = read_calc(&package.encode()?, only)?;
        sheet::refresh_calculation_in(&mut package, &parts, &model, only, !manual)?;
        let bytes = package.encode()?;
        let mut next = artifact.clone();
        next.body = ArtifactBody::Workbook(view(&model, &package)?);
        let native = next.native.as_mut().ok_or_else(|| invalid("missing native workbook"))?;
        native.asset = ctx.assets.put(&bytes, mime(artifact.kind))?;
        native.preservation = package.preservation_manifest();
        native.preserved.extend(workbook_side_data(&package, state, &mut model)?);
        Ok(PreparedChange { artifact: next, changed_ids: changed.into_iter().collect(), diagnostics })
    }
    fn validate(&self, _: &Artifact, _: &EngineContext<'_>) -> Vec<Diagnostic> {
        vec![]
    }
    fn content_digest(&self, a: &Artifact) -> DltResult<ContentDigest> {
        // Displayed results of volatile functions can change on recalculation. Hash the saved inputs.
        let values: Vec<_> = sheets(a)?
            .iter()
            .map(|s| (&s.name, s.cells.iter().filter(|(_, c)| !c.input.is_empty()).map(|(addr, c)| (addr, &c.input)).collect::<Vec<_>>()))
            .collect();
        Ok(ContentDigest { content: sha256(canonical_json(&json!(values))?.as_bytes()), data: sha256(&[]) })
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
        let package = Package::open(bytes)?;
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
