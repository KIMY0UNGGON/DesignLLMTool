//! Calculation mode of a workbook (`calcPr calcMode`) and manual recalculation.
//!
//! In manual mode a formula cell keeps the result cached in its `<v>` until the cell is recalculated: when its formula
//! changes, or on F9 (Shift+F9 for one sheet). The model still evaluates everything, and the cached results are then put
//! back into the formula cells that are not recalculated, so their dependents keep the old values, as in Excel.
use crate::{invalid, sheet};
use designllm_contracts::{DltResult, WorkbookCalcMode};
use designllm_package::{xml, Package};
use ironcalc::base::{cell::CellValue, expressions::token::{get_error_by_english_name, Error}, types::{Cell, FormulaValue}, Model};
use std::collections::{BTreeMap, BTreeSet};

const BOOK: &str = "xl/workbook.xml";
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
/// The elements that follow `calcPr` in the workbook part (CT_Workbook order).
const AFTER_CALC: [&str; 9] = ["oleSize", "customWorkbookViews", "pivotCaches", "smartTagPr", "smartTagTypes", "webPublishing", "fileRecoveryPr", "webPublishObjects", "extLst"];

/// A cell of a worksheet: zero-based sheet index, row and column, as the model indexes them.
pub(crate) type Key = (usize, i32, i32);

/// A formula cell as the file stores it: the `<f>` element (its text and attributes, to see whether the formula changed)
/// and the cached `<v>` result. Error results are not cached here; they are evaluated again.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Formula {
    text: String,
    cached: Option<Cached>,
}

#[derive(Clone, Debug, PartialEq)]
enum Cached {
    Number(f64),
    Text(String),
    Boolean(bool),
    Error(Error),
}

/// The calculation mode the workbook part records. A missing `calcMode` is automatic.
pub(crate) fn mode(package: &Package) -> DltResult<WorkbookCalcMode> {
    let book = sheet::document(package.part(BOOK)?)?;
    let calc = book.descendants().find(|n| n.is_element() && n.tag_name().name() == "calcPr");
    Ok(match calc.and_then(|n| n.attribute("calcMode")) {
        Some("manual") => WorkbookCalcMode::Manual,
        Some("autoNoTable") => WorkbookCalcMode::AutomaticExceptTables,
        _ => WorkbookCalcMode::Automatic,
    })
}

/// Writes the calculation mode into `calcPr` (added when the workbook has none).
pub(crate) fn set_mode(package: &mut Package, mode: WorkbookCalcMode) -> DltResult<()> {
    let value = match mode {
        WorkbookCalcMode::Automatic => "auto",
        WorkbookCalcMode::AutomaticExceptTables => "autoNoTable",
        WorkbookCalcMode::Manual => "manual",
    };
    let updated = {
        let bytes = package.part(BOOK)?;
        let book = sheet::document(bytes)?;
        let root = book.root_element();
        let edit = match root.descendants().find(|n| n.is_element() && n.tag_name().name() == "calcPr") {
            Some(calc) => xml::set_attribute(bytes, &calc.range(), "calcMode", value)?,
            None => {
                let before = root
                    .children()
                    .find(|n| n.is_element() && AFTER_CALC.contains(&n.tag_name().name()))
                    .map(|n| n.range().start);
                xml::insert_child(bytes, &root.range(), before, &format!(r#"<calcPr xmlns="{NS}" calcMode="{value}"/>"#))?
            }
        };
        xml::apply_checked(bytes, vec![edit])?
    };
    package.set_part(BOOK, updated)?;
    Ok(())
}

/// Every formula cell of the workbook, keyed by sheet index, row and column.
pub(crate) fn formulas(package: &Package) -> DltResult<BTreeMap<Key, Formula>> {
    let mut out = BTreeMap::new();
    let parts = sheet::parts(package)?;
    for (index, part) in parts.iter().enumerate() {
        if sheet::part_kind(package, part)? != "worksheet" {
            continue;
        }
        let doc = sheet::document(package.part(part)?)?;
        for cell in doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "c") {
            let Some(f) = cell.children().find(|n| n.is_element() && n.tag_name().name() == "f") else { continue };
            let (row, column) = sheet::coordinate(cell.attribute("r").ok_or_else(|| invalid("cell without an address"))?)?;
            let attributes: Vec<String> = f.attributes().map(|a| format!("{}={}", a.name(), a.value())).collect();
            let text = format!("{}|{}", f.text().unwrap_or(""), attributes.join(" "));
            let value = cell.children().find(|n| n.is_element() && n.tag_name().name() == "v").and_then(|n| n.text());
            let cached = match (cell.attribute("t").unwrap_or("n"), value) {
                ("n", Some(v)) => v.trim().parse::<f64>().ok().map(Cached::Number),
                ("str", Some(v)) => Some(Cached::Text(v.to_owned())),
                ("b", Some(v)) => Some(Cached::Boolean(v == "1")),
                ("e", Some(v)) => get_error_by_english_name(v).map(Cached::Error),
                _ => None,
            };
            out.insert((index, row, column), Formula { text, cached });
        }
    }
    Ok(out)
}

/// The formula cells whose formula, or the formula's position, differs between `before` and `after`.
pub(crate) fn changed(before: &BTreeMap<Key, Formula>, after: &BTreeMap<Key, Formula>) -> BTreeSet<Key> {
    after
        .iter()
        .filter(|(key, formula)| before.get(key).map(|old| &old.text) != Some(&formula.text))
        .map(|(key, _)| *key)
        .collect()
}

/// The formula cells of one sheet, or of every sheet when `sheet` is `None`.
pub(crate) fn keys(formulas: &BTreeMap<Key, Formula>, sheet: Option<usize>) -> BTreeSet<Key> {
    formulas.keys().filter(|(s, _, _)| sheet.map_or(true, |index| *s == index)).copied().collect()
}

pub(crate) fn cached_keys(formulas: &BTreeMap<Key, Formula>, recalc: &BTreeSet<Key>) -> Vec<(u32, i32, i32)> {
    formulas.iter().filter(|(key, formula)| formula.cached.is_some() && !recalc.contains(key)).map(|(&(sheet, row, column), _)| (sheet as u32, row, column)).collect()
}

/// Puts the cached results into the formula cells of `model` that are not in `recalc`. Returns true when one of those
/// results differs from the value the model computes now, that is, when a recalculation is pending.
pub(crate) fn restore(model: &mut Model, formulas: &BTreeMap<Key, Formula>, recalc: &BTreeSet<Key>) -> DltResult<bool> {
    let mut pending = false;
    for (&(s, r, c), formula) in formulas {
        let Some(cached) = &formula.cached else { continue };
        if recalc.contains(&(s, r, c)) {
            continue;
        }
        let fresh = model.get_cell_value_by_index(s as u32, r, c).map_err(invalid)?;
        pending |= !same(&fresh, cached);
        let worksheet = model.workbook.worksheet_mut(s as u32).map_err(invalid)?;
        if let Some(Cell::CellFormula { v, .. } | Cell::ArrayFormula { v, .. }) = worksheet.sheet_data.cell_mut(r, c) {
            *v = match cached {
                Cached::Number(n) => FormulaValue::Number(*n),
                Cached::Text(text) => FormulaValue::Text(text.clone()),
                Cached::Boolean(flag) => FormulaValue::Boolean(*flag),
                Cached::Error(error) => FormulaValue::new_error(error.clone(), String::new(), String::new()),
            };
        }
    }
    Ok(pending)
}

fn same(fresh: &CellValue, cached: &Cached) -> bool {
    match (fresh, cached) {
        (CellValue::Number(a), Cached::Number(b)) => a == b,
        (CellValue::String(a), Cached::Text(b)) => a == b,
        (CellValue::Boolean(a), Cached::Boolean(b)) => a == b,
        (CellValue::String(a), Cached::Error(b)) => a == &b.to_string(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{blank, read_calc};

    const SHEET: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>5</v></c><c r="B1"><f>A1*2</f><v>999</v></c></row></sheetData></worksheet>"#;

    fn book(mode: Option<WorkbookCalcMode>) -> Vec<u8> {
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        pkg.set_part("xl/worksheets/sheet1.xml", SHEET.as_bytes().to_vec()).unwrap();
        if let Some(mode) = mode {
            set_mode(&mut pkg, mode).unwrap();
        }
        pkg.encode().unwrap()
    }

    #[test]
    fn manual_mode_keeps_the_cached_result_until_recalculated() {
        let bytes = book(Some(WorkbookCalcMode::Manual));
        let (model, state) = read_calc(&bytes, Some(&BTreeSet::new())).unwrap();
        assert_eq!(state.mode, WorkbookCalcMode::Manual);
        assert!(state.pending);
        assert_eq!(model.get_formatted_cell_value(0, 1, 2).unwrap(), "999");
        let (model, state) = read_calc(&bytes, Some(&BTreeSet::from([(0, 1, 2)]))).unwrap();
        assert!(!state.pending);
        assert_eq!(model.get_formatted_cell_value(0, 1, 2).unwrap(), "10");
    }

    #[test]
    fn automatic_mode_evaluates_every_formula() {
        let bytes = book(None);
        let (model, state) = read_calc(&bytes, Some(&BTreeSet::new())).unwrap();
        assert_eq!(state.mode, WorkbookCalcMode::Automatic);
        assert!(!state.pending);
        assert_eq!(model.get_formatted_cell_value(0, 1, 2).unwrap(), "10");
    }

    #[test]
    fn calc_mode_round_trips_through_calc_pr() {
        let mut pkg = Package::open(&book(None)).unwrap();
        set_mode(&mut pkg, WorkbookCalcMode::AutomaticExceptTables).unwrap();
        assert_eq!(mode(&pkg).unwrap(), WorkbookCalcMode::AutomaticExceptTables);
        set_mode(&mut pkg, WorkbookCalcMode::Manual).unwrap();
        let reopened = Package::open(&pkg.encode().unwrap()).unwrap();
        assert_eq!(mode(&reopened).unwrap(), WorkbookCalcMode::Manual);
    }
}
