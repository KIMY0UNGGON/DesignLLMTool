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

/// Excel 16 counts UTF-16 units for ordinary text positions. In ko-KR LENB measures UTF-8,
/// while byte-position functions count each non-ASCII BMP character twice.
pub(super) fn text_function(formula: &str) -> bool {
    let Some((name, _)) = formula.split_once('(') else { return false };
    ["LEN", "FIND", "SEARCH"].iter().any(|n| name.eq_ignore_ascii_case(n))
        || (crate::builtin_formats::korean() && ["LENB", "FINDB", "SEARCHB", "LEFTB", "MIDB", "MID", "LEFT", "RIGHT", "REPLACE", "REPLACEB"].iter().any(|n| name.eq_ignore_ascii_case(n)))
}

fn slice_units(text: &str, start: usize, end: usize, bytes: bool, left: bool, units: &mut Vec<u16>) {
    let mut i = 0;
    for ch in text.chars() {
        let width = if !bytes { ch.len_utf16() } else if ch.is_ascii() || (left && ch.len_utf16() == 2) { 1 } else { 2 };
        let next = i + width;
        if next > start && i < end {
            if i >= start && next <= end {
                units.extend_from_slice(ch.encode_utf16(&mut [0; 2]));
            } else if ch.len_utf16() == 2 {
                units.push(ch.encode_utf16(&mut [0; 2])[usize::from(start > i)]);
            } else {
                units.push(b' ' as u16);
            }
        }
        i = next;
        if i >= end { break; }
    }
}

pub(super) fn text_result(formula: &str, surrogates: &mut Vec<usize>, mut lookup: impl FnMut(&str) -> Option<String>) -> Option<String> {
    if !text_function(formula) { return None; }
    let (name, args) = crate::refshift::simple_args(formula)?;
    let name = name.to_ascii_uppercase();
    let mut value = |arg: &str| crate::refshift::literal(arg).or_else(|| lookup(arg));
    let width = |ch: char| if ch.is_ascii() { 1 } else { 2 };
    match (name.as_str(), args.as_slice()) {
        ("LEN" | "LENB", [arg]) => {
            let text = value(arg)?;
            if text.is_ascii() { return None; }
            Some(if name == "LEN" { text.encode_utf16().count() } else { text.len() }.to_string())
        }
        ("FIND" | "FINDB" | "SEARCH" | "SEARCHB", [what, arg]) => {
            let needle = value(what)?;
            let text = value(arg)?;
            if text.is_ascii() { return None; }
            let pos = if name.starts_with("SEARCH") {
                if needle.contains(['*', '?', '~']) { return None; }
                let folded = text.to_lowercase();
                let hit = folded.find(&needle.to_lowercase())?;
                // A Unicode lowercase mapping may change the number of bytes before the match.
                let mut bytes = 0;
                text.char_indices().find(|(_, ch)| {
                    let at_hit = bytes == hit;
                    bytes += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
                    at_hit
                })?.0
            } else { text.find(&needle)? };
            let prefix = &text[..pos];
            let count = if name.ends_with('B') { prefix.chars().map(width).sum() } else { prefix.encode_utf16().count() };
            Some((count + 1).to_string())
        }
        ("LEFT" | "RIGHT", [arg] | [arg, _]) => {
            let text = value(arg)?;
            if !text.chars().any(|ch| ch.len_utf16() == 2) { return None; }
            let count = args.get(1).unwrap_or(&"1").parse::<usize>().ok()?;
            let first = if name == "LEFT" { 0 } else { text.chars().count().saturating_sub(count) };
            let result: String = text.chars().skip(first).take(count).collect();
            Some(format!("\"{}\"", result.replace('"', "\"\"")))
        }
        ("LEFTB", [arg] | [arg, _]) | ("MIDB" | "MID", [arg, _, _]) | ("REPLACE" | "REPLACEB", [arg, _, _, _]) => {
            let text = value(arg)?;
            let existing = matches!(name.as_str(), "MIDB" | "LEFTB");
            let left = name == "LEFTB";
            let (start, count) = if left { (0, args.get(1).unwrap_or(&"1").parse::<usize>().ok()?) }
                else { (args[1].parse::<usize>().ok()?.checked_sub(1)?, args[2].parse::<usize>().ok()?) };
            // Excel 16 treats a zero-length insertion inside a DBCS character differently at the end.
            if name == "REPLACEB" && count == 0 {
                let mut at = 0;
                for (byte, ch) in text.char_indices() {
                    if at >= start { break; }
                    at += width(ch);
                    if at > start && ch.len_utf16() == 1 {
                        let mut result = if byte + ch.len_utf8() == text.len() { text.clone() } else { format!("{} ", &text[..byte]) };
                        result.push_str(&value(args[3])?);
                        if result.encode_utf16().count() > 32767 { return None; }
                        return Some(format!("\"{}\"", result.replace('"', "\"\"")));
                    }
                }
            }
            if !existing && !text.chars().any(|ch| ch.len_utf16() == 2) { return None; }
            let end = start.checked_add(count)?;
            let mut units = Vec::new();
            let bytes = name.ends_with('B');
            if name.starts_with("REPLACE") {
                let replacement = value(args[3])?;
                if count == 0 && replacement.is_empty() {
                    return Some(format!("\"{}\"", text.replace('"', "\"\"")));
                }
                slice_units(&text, 0, start, bytes, false, &mut units);
                units.extend(replacement.encode_utf16());
                slice_units(&text, end, usize::MAX, bytes, false, &mut units);
                if units.len() > 32767 { return None; }
            } else if count != 0 {
                slice_units(&text, start, end, bytes, left, &mut units);
            }
            let mut result = String::new();
            for ch in char::decode_utf16(units) {
                match ch {
                    Ok(ch) => result.push(ch),
                    Err(err) => {
                        surrogates.push(result.len());
                        result.push_str(&format!("_x{:04X}_", err.unpaired_surrogate()));
                    }
                }
            }
            if !existing && surrogates.is_empty() { return None; }
            Some(format!("\"{}\"", result.replace('"', "\"\"")))
        }
        _ => None,
    }
}

/// A cell of a worksheet: zero-based sheet index, row and column, as the model indexes them.
pub(crate) type Key = (usize, i32, i32);

/// Byte offsets of generated UTF-16 escapes in each unquoted formula result. Literal tokens have no entry.
pub(super) type Surrogates = BTreeMap<Key, Vec<usize>>;

/// Only a bare same-sheet reference copies a value without transforming its text.
pub(super) fn copy_surrogates(doc: &roxmltree::Document<'_>, index: usize, positions: &mut Surrogates, manual: Option<&BTreeSet<Key>>) {
    let mut pending: Vec<_> = positions.range((index, 0, 0)..(index + 1, 0, 0)).map(|(&key, _)| key).collect();
    if pending.is_empty() { return; }
    let mut references = BTreeMap::<Key, Vec<Key>>::new();
    for cell in doc.descendants().filter(|n| n.has_tag_name((NS, "c"))) {
        let Some(f) = sheet::child(cell, "f").filter(|f| f.attribute("t").is_none()) else { continue };
        let Some((r, c)) = f.text().and_then(crate::refshift::single_cell) else { continue };
        let Some((row, col)) = cell.attribute("r").and_then(|v| sheet::coordinate(v).ok()) else { continue };
        references.entry((index, r, c)).or_default().push((index, row, col));
    }
    while let Some(source) = pending.pop() {
        // A partial recalculation uses retained source values, which can differ from the fresh calculation.
        if manual.is_some_and(|keys| !keys.is_empty() && !keys.contains(&source)) { continue; }
        let Some(targets) = references.remove(&source) else { continue };
        for target in targets {
            positions.insert(target, positions[&source].clone());
            pending.push(target);
        }
    }
}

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
    // The XLSX host supplies its XML parser before evaluating workbook formulas.
    Model::register_filterxml(crate::special::filterxml::select);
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
        let bytes = package.part(part)?;
        if !sheet::may_have_formulas(bytes) { continue; }
        let doc = sheet::document(bytes)?;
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
    formulas.keys().filter(|(s, _, _)| sheet.is_none_or(|index| *s == index)).copied().collect()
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

    #[test]
    fn excel16_formula_caches_survive_reopen() {
        let cases = [
            ("SIN(2^27)", "e", "#NUM!"),
            ("_xlfn.AGGREGATE(9,6,{3;1;4;1.5;9},#DIV/0!)", "e", "#DIV/0!"),
            ("SUMSQ(\"12\")", "n", "144"),
            ("_xlfn.CEILING.MATH(2.5,)", "n", "3"),
            ("BAHTTEXT(1.005)", "str", "หนึ่งบาทหนึ่งสตางค์"),
            ("DBCS(\"abc\")", "str", "ａｂｃ"),
            (
                "_xlfn.FILTERXML(\"<a><b>1</b><b>2</b></a>\",\"//b[2]\")",
                "n",
                "2",
            ),
            ("_xlfn.WEBSERVICE(\"\")", "e", "#VALUE!"),
            ("CUBEMEMBER(\"Conn\",\"m\")", "e", "#N/A"),
            ("AREAS((A1,B2))", "n", "2"),
            ("_xlfn.SHEETS(A1)", "n", "1"),
            ("COUNT({1,2,TRUE,\"3\"})", "n", "2"),
            ("NPV(0,{-100;30;40;50})", "n", "20"),
            ("SUMIF(A1:A2,\">0\",B1)", "n", "30"),
            ("COUNTIF(A3,\"=\")", "n", "1"),
            ("SUMIFS(B1:B2,A1,1)", "e", "#VALUE!"),
            ("IF(TRUE,{1,2;3,4})", "n", "1"),
            ("IFERROR({1,2;3,4},2.5)", "n", "1"),
            ("_xlfn.IFNA({1,2;3,4},0)", "n", "1"),
            ("_xlfn.IFS(TRUE,{1,2;3,4})", "n", "1"),
            ("_xlfn.SWITCH(1,1,{1,2;3,4})", "n", "1"),
            ("TRANSPOSE(A1:B2)", "e", "#VALUE!"),
        ];
        let mut xml = format!(r#"<worksheet xmlns="{NS}"><sheetData>"#);
        for (i, (formula, _, _)) in cases.iter().enumerate() {
            let row = i + 1;
            xml.push_str(&format!(r#"<row r="{row}">"#));
            if row <= 2 {
                xml.push_str(&format!(
                    r#"<c r="A{row}"><v>{row}</v></c><c r="B{row}"><v>{row}0</v></c>"#
                ));
            }
            let f = designllm_package::xml::escape_text(formula).unwrap();
            xml.push_str(&format!(
                r#"<c r="K{row}"><f>{f}</f><v>-987654321</v></c></row>"#
            ));
        }
        xml.push_str(r#"<row r="24"><c r="M24"><f t="array" ref="M24:O26">_xlfn.MUNIT(2)</f><v>0</v></c><c r="N24"><v>0</v></c><c r="O24"><v>0</v></c></row><row r="25"><c r="M25"><v>0</v></c><c r="N25"><v>0</v></c><c r="O25"><v>0</v></c></row><row r="26"><c r="M26"><v>0</v></c><c r="N26"><v>0</v></c><c r="O26"><v>0</v></c></row></sheetData></worksheet>"#);
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        let part = "xl/worksheets/sheet1.xml";
        pkg.set_part(part, xml.into_bytes()).unwrap();
        for _ in 0..2 {
            let (model, state) = crate::calculate(&pkg, None, None).unwrap();
            sheet::refresh_calculation(&mut pkg, &[part.into()], &model, &state.surrogates).unwrap();
            let encoded = pkg.encode().unwrap();
            pkg = Package::open(&encoded).unwrap();
            let doc = sheet::document(pkg.part(part).unwrap()).unwrap();
            let cell = |addr: &str| {
                doc.descendants()
                    .find(|n| n.attribute("r") == Some(addr))
                    .unwrap()
            };
            for (i, (formula, ty, want)) in cases.iter().enumerate() {
                let c = cell(&format!("K{}", i + 1));
                assert_eq!(sheet::child(c, "f").unwrap().text(), Some(*formula));
                assert_eq!(
                    sheet::child(c, "v").unwrap().text(),
                    Some(*want),
                    "{formula}"
                );
                assert_eq!(c.attribute("t").unwrap_or("n"), *ty, "{formula}");
            }
            assert_eq!(sheet::child(cell("O26"), "v").unwrap().text(), Some("#N/A"));
        }
    }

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
    #[test]
    fn statistical_and_reference_caches_survive_reopen() {
        let mut pkg = Package::open(&blank().unwrap()).unwrap();
        let xml = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>
            <row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>2</v></c><c r="D1"><f>INDEX(A1:B2,2)</f><v>-9876</v></c></row>
            <row r="2"><c r="A2"><v>3</v></c><c r="B2"><v>4</v></c><c r="D2"><f>LARGE({1,2,3},0.2)</f><v>-9876</v></c></row>
            <row r="3"><c r="D3"><f>MODE(#DIV/0!)</f><v>-9876</v></c></row>
            <row r="4"><c r="D4"><f>ZTEST({3;1;4;1.5;9},1.5,-1)</f><v>-9876</v></c></row>
            <row r="5"><c r="D5"><f>_xlfn.UNICHAR(64976)</f><v>-9876</v></c></row>
            <row r="6"><c r="D6"><f>STANDARDIZE(TRUE,0,1.5)</f><v>-9876</v></c></row>
            </sheetData></worksheet>"#;
        let part = "xl/worksheets/sheet1.xml";
        pkg.set_part(part, xml.as_bytes().to_vec()).unwrap();
        let (model, state) = read_calc(&pkg.encode().unwrap(), None).unwrap();
        crate::sheet::refresh_calculation_in(&mut pkg, &[part.to_owned()], &model, &state.surrogates, None, true).unwrap();
        let bytes = pkg.encode().unwrap();
        let reopened = Package::open(&bytes).unwrap();
        let doc = crate::sheet::document(reopened.part(part).unwrap()).unwrap();
        for (addr, expected) in [("D1", "#REF!"), ("D2", "#NUM!"), ("D3", "#DIV/0!"), ("D4", "#NUM!"), ("D5", "#N/A")] {
            let cell = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some(addr)).unwrap();
            assert_eq!(cell.attribute("t"), Some("e"), "{addr}");
            assert_eq!(crate::sheet::child(cell, "v").unwrap().text(), Some(expected), "{addr}");
        }
        let number = doc.descendants().find(|n| n.tag_name().name() == "c" && n.attribute("r") == Some("D6")).unwrap();
        assert_eq!(number.attribute("t").unwrap_or("n"), "n");
        let value: f64 = crate::sheet::child(number, "v").unwrap().text().unwrap().parse().unwrap();
        assert!((value - 2.0 / 3.0).abs() < 1e-10);
        if let Some(path) = std::env::var_os("DLT_K1_REOPEN_FILE") {
            std::fs::write(path, bytes).unwrap();
        }
    }

}
