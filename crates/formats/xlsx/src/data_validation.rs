//! Data validation of a worksheet (X5-C): the `dataValidations` block as the model shows it, and the set and clear edits as byte
//! splices of the sheet XML. The XML follows Excel 16's saved output (spec-c.md section 2.1): attributes in Excel's order,
//! `IgnoreBlank` as `allowBlank`, `InCellDropdown` inverted as `showDropDown`, formulas without a leading `=`.
use super::*;
use crate::sheet::document;
use crate::sqref;
use designllm_package::xml::{self, Splice};
use roxmltree::Node;
use std::ops::Range;

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
/// The extension namespaces of `x14:dataValidations` and its `xm:sqref` and `xm:f` children.
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";
/// The worksheet children that come after `dataValidations` in CT_Worksheet order.
const AFTER_VALIDATIONS: &[&str] = &[
    "hyperlinks", "printOptions", "pageMargins", "pageSetup", "headerFooter", "rowBreaks", "colBreaks", "customProperties",
    "cellWatches", "ignoredErrors", "smartTags", "drawing", "legacyDrawing", "legacyDrawingHF", "picture", "oleObjects",
    "controls", "webPublishItems", "tableParts", "extLst",
];
const OPERATORS: &[&str] = &["between", "notBetween", "equal", "notEqual", "greaterThan", "lessThan", "greaterThanOrEqual", "lessThanOrEqual"];

/// The data validations of the sheet, in file order: the `dataValidations` block, then the `x14:dataValidations` of the extension
/// list. Excel writes a list that points at another sheet in the extension, so both are read.
pub(crate) fn view(sheet: &[u8]) -> DltResult<Vec<WorkbookDataValidation>> {
    let doc = document(sheet)?;
    let root = doc.root_element();
    let mut out = Vec::new();
    if let Some(container) = root.children().find(|n| n.has_tag_name((MAIN, "dataValidations"))) {
        out.extend(container.children().filter(|n| n.has_tag_name((MAIN, "dataValidation"))).filter_map(|n| read_validation(n, false)));
    }
    for ext in root.children().filter(|n| n.has_tag_name((MAIN, "extLst"))).flat_map(|list| list.children()).filter(|n| n.has_tag_name((MAIN, "ext"))) {
        for container in ext.children().filter(|n| n.has_tag_name((X14, "dataValidations"))) {
            out.extend(container.children().filter(|n| n.has_tag_name((X14, "dataValidation"))).filter_map(|n| read_validation(n, true)));
        }
    }
    Ok(out)
}

/// Applies one validation edit to the worksheet XML and returns the new bytes.
pub(crate) fn apply(sheet: &[u8], edit: &OfficeEdit) -> DltResult<Vec<u8>> {
    match edit {
        OfficeEdit::SetDataValidation { range, rule } => {
            let target = sqref::parse_list(range)?;
            let xml_rule = validation_xml(&sqref::to_list(&target), rule)?;
            let (mut splices, removed) = cut_existing(sheet, &target)?;
            match container_of(sheet)? {
                Some(container) => {
                    let remaining = container.items.len() - removed;
                    splices.push(xml::insert_child(sheet, &container.range, None, &xml_rule)?);
                    splices.push(xml::set_attribute(sheet, &container.range, "count", &(remaining + 1).to_string())?);
                }
                None => {
                    let doc = document(sheet)?;
                    let root = doc.root_element();
                    let before = root.children().filter(|n| n.is_element()).find(|n| AFTER_VALIDATIONS.contains(&n.tag_name().name())).map(|n| n.range().start);
                    splices.push(xml::insert_child(sheet, &root.range(), before, &format!(r#"<dataValidations count="1">{xml_rule}</dataValidations>"#))?);
                }
            }
            xml::apply_checked(sheet, splices)
        }
        OfficeEdit::ClearDataValidation { range } => {
            let target = sqref::parse_list(range)?;
            let Some(container) = container_of(sheet)? else { return Ok(sheet.to_vec()) };
            let (mut splices, removed) = cut_existing(sheet, &target)?;
            if splices.is_empty() {
                return Ok(sheet.to_vec());
            }
            let remaining = container.items.len() - removed;
            if remaining == 0 {
                return xml::apply_checked(sheet, vec![xml::remove_element(&container.range)]);
            }
            splices.push(xml::set_attribute(sheet, &container.range, "count", &remaining.to_string())?);
            xml::apply_checked(sheet, splices)
        }
        _ => Err(invalid("not a data-validation edit")),
    }
}

/// One `dataValidation` element of the sheet, with its sqref.
struct Item {
    range: Range<usize>,
    sqref: String,
}

/// The `dataValidations` element of the sheet and its `dataValidation` children.
struct Container {
    range: Range<usize>,
    items: Vec<Item>,
}

fn container_of(sheet: &[u8]) -> DltResult<Option<Container>> {
    let doc = document(sheet)?;
    Ok(doc.root_element().children().find(|n| n.has_tag_name((MAIN, "dataValidations"))).map(|n| Container {
        range: n.range(),
        items: n
            .children()
            .filter(|c| c.has_tag_name((MAIN, "dataValidation")))
            .map(|c| Item { range: c.range(), sqref: c.attribute("sqref").unwrap_or("").to_owned() })
            .collect(),
    }))
}

/// Removes the cells of `target` from the validations that cover them. Returns the splices and how many validations vanished.
fn cut_existing(sheet: &[u8], target: &[sqref::Rect]) -> DltResult<(Vec<Splice>, usize)> {
    let Some(container) = container_of(sheet)? else { return Ok((Vec::new(), 0)) };
    let mut splices = Vec::new();
    let mut removed = 0;
    for item in &container.items {
        let rects = sqref::parse_list(&item.sqref)?;
        if !target.iter().any(|t| sqref::overlaps(&rects, *t)) {
            continue;
        }
        let mut left = rects;
        for t in target {
            left = sqref::subtract_all(&left, *t);
        }
        if left.is_empty() {
            splices.push(xml::remove_element(&item.range));
            removed += 1;
        } else {
            splices.push(xml::set_attribute(sheet, &item.range, "sqref", &sqref::to_list(&left))?);
        }
    }
    Ok((splices, removed))
}

/// One rule. In the extension (`ext`), the range is the `xm:sqref` child and each formula is the `xm:f` text of its `x14:formula` child.
fn read_validation(node: Node, ext: bool) -> Option<WorkbookDataValidation> {
    let formula = |name: &str| {
        if ext {
            node.children().find(|n| n.has_tag_name((X14, name))).and_then(|n| n.children().find(|f| f.has_tag_name((XM, "f")))).and_then(|f| f.text()).map(str::to_owned)
        } else {
            node.children().find(|n| n.has_tag_name((MAIN, name))).and_then(|n| n.text()).map(str::to_owned)
        }
    };
    let sqref = if ext { node.children().find(|n| n.has_tag_name((XM, "sqref"))).and_then(|n| n.text()).unwrap_or("") } else { node.attribute("sqref").unwrap_or("") };
    let on = |name: &str| matches!(node.attribute(name), Some("1" | "true"));
    let operator = node.attribute("operator").unwrap_or("between").to_owned();
    let two = operator == "between" || operator == "notBetween";
    let formulas = || -> Vec<String> {
        let mut out = vec![formula("formula1").unwrap_or_default()];
        if two {
            out.push(formula("formula2").unwrap_or_default());
        }
        out
    };
    let kind = match node.attribute("type").unwrap_or("none") {
        "none" => WorkbookValidationKind::Any,
        "whole" => WorkbookValidationKind::Whole { operator: operator.clone(), formulas: formulas() },
        "decimal" => WorkbookValidationKind::Decimal { operator: operator.clone(), formulas: formulas() },
        "date" => WorkbookValidationKind::Date { operator: operator.clone(), formulas: formulas() },
        "time" => WorkbookValidationKind::Time { operator: operator.clone(), formulas: formulas() },
        "textLength" => WorkbookValidationKind::TextLength { operator: operator.clone(), formulas: formulas() },
        "list" => {
            let first = formula("formula1").unwrap_or_default();
            let source = match first.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                Some(inner) => WorkbookListSource::Items { values: inner.split(',').map(str::to_owned).collect() },
                None => WorkbookListSource::Range { range: first },
            };
            WorkbookValidationKind::List { source }
        }
        "custom" => WorkbookValidationKind::Custom { formula: formula("formula1").unwrap_or_default() },
        _ => return None,
    };
    let input = on("showInputMessage").then(|| WorkbookValidationMessage {
        title: node.attribute("promptTitle").unwrap_or("").to_owned(),
        text: node.attribute("prompt").unwrap_or("").to_owned(),
    });
    let alert = on("showErrorMessage").then(|| WorkbookValidationAlert {
        style: match node.attribute("errorStyle") {
            Some("warning") => WorkbookAlertStyle::Warning,
            Some("information") => WorkbookAlertStyle::Information,
            _ => WorkbookAlertStyle::Stop,
        },
        title: node.attribute("errorTitle").unwrap_or("").to_owned(),
        text: node.attribute("error").unwrap_or("").to_owned(),
    });
    Some(WorkbookDataValidation {
        ranges: sqref.split_whitespace().map(str::to_owned).collect(),
        rule: WorkbookValidation {
            kind,
            ignore_blank: on("allowBlank"),
            in_cell_dropdown: node.attribute("showDropDown") != Some("1"),
            input,
            alert,
        },
    })
}

/// The `dataValidation` element for `rule` over `sqref`, in Excel's attribute order.
pub(super) fn validation_xml(sqref: &str, rule: &WorkbookValidation) -> DltResult<String> {
    let mut attrs = String::new();
    let (type_name, operator, formulas, list) = match &rule.kind {
        WorkbookValidationKind::Any => (None, None, Vec::new(), false),
        WorkbookValidationKind::Whole { operator, formulas } => (Some("whole"), Some(operator.as_str()), checked(operator, formulas)?, false),
        WorkbookValidationKind::Decimal { operator, formulas } => (Some("decimal"), Some(operator.as_str()), checked(operator, formulas)?, false),
        WorkbookValidationKind::Date { operator, formulas } => (Some("date"), Some(operator.as_str()), checked(operator, formulas)?, false),
        WorkbookValidationKind::Time { operator, formulas } => (Some("time"), Some(operator.as_str()), checked(operator, formulas)?, false),
        WorkbookValidationKind::TextLength { operator, formulas } => (Some("textLength"), Some(operator.as_str()), checked(operator, formulas)?, false),
        WorkbookValidationKind::List { source } => (Some("list"), None, vec![list_formula(source)?], true),
        WorkbookValidationKind::Custom { formula } => (Some("custom"), None, vec![formula_text(formula).to_owned()], false),
    };
    if let Some(name) = type_name {
        attrs.push_str(&format!(r#" type="{name}""#));
    }
    if let Some(alert) = &rule.alert {
        match alert.style {
            WorkbookAlertStyle::Stop => {}
            WorkbookAlertStyle::Warning => attrs.push_str(r#" errorStyle="warning""#),
            WorkbookAlertStyle::Information => attrs.push_str(r#" errorStyle="information""#),
        }
    }
    if let Some(op) = operator.filter(|op| *op != "between") {
        attrs.push_str(&format!(r#" operator="{}""#, xml::escape_attr(op)?));
    }
    if rule.ignore_blank {
        attrs.push_str(r#" allowBlank="1""#);
    }
    if list && !rule.in_cell_dropdown {
        attrs.push_str(r#" showDropDown="1""#);
    }
    if rule.input.is_some() {
        attrs.push_str(r#" showInputMessage="1""#);
    }
    if rule.alert.is_some() {
        attrs.push_str(r#" showErrorMessage="1""#);
    }
    if let Some(alert) = &rule.alert {
        if !alert.title.is_empty() {
            attrs.push_str(&format!(r#" errorTitle="{}""#, xml::escape_attr(&alert.title)?));
        }
        if !alert.text.is_empty() {
            attrs.push_str(&format!(r#" error="{}""#, xml::escape_attr(&alert.text)?));
        }
    }
    if let Some(input) = &rule.input {
        if !input.title.is_empty() {
            attrs.push_str(&format!(r#" promptTitle="{}""#, xml::escape_attr(&input.title)?));
        }
        if !input.text.is_empty() {
            attrs.push_str(&format!(r#" prompt="{}""#, xml::escape_attr(&input.text)?));
        }
    }
    attrs.push_str(&format!(r#" sqref="{}""#, xml::escape_attr(sqref)?));
    let mut children = String::new();
    for (index, formula) in formulas.iter().enumerate() {
        let formula = crate::xlfn::with_prefixes(formula);
        children.push_str(&format!("<formula{}>{}</formula{}>", index + 1, xml::escape_text(&formula)?, index + 1));
    }
    Ok(if children.is_empty() {
        format!("<dataValidation{attrs}/>")
    } else {
        format!("<dataValidation{attrs}>{children}</dataValidation>")
    })
}

fn formula_text(formula: &str) -> &str {
    formula.strip_prefix('=').unwrap_or(formula)
}

/// Checks the operator and the number of operands: `between` and `notBetween` take two, the others one.
fn checked(operator: &str, formulas: &[String]) -> DltResult<Vec<String>> {
    if !OPERATORS.contains(&operator) {
        return Err(invalid("unknown validation operator"));
    }
    let wanted = if operator == "between" || operator == "notBetween" { 2 } else { 1 };
    if formulas.len() != wanted || formulas.iter().any(|f| formula_text(f).trim().is_empty()) {
        return Err(invalid("this operator takes one or two operands (formulas or numbers), as many as it needs"));
    }
    Ok(formulas.iter().map(|f| formula_text(f).to_owned()).collect())
}

/// Excel's list formula: a quoted, comma-separated literal, or the reference of the source range.
fn list_formula(source: &WorkbookListSource) -> DltResult<String> {
    match source {
        WorkbookListSource::Items { values } => {
            if values.is_empty() || values.iter().any(|v| v.is_empty() || v.contains(',') || v.contains('"')) {
                return Err(invalid("list items are non-empty, without commas or quotes"));
            }
            let literal = format!("\"{}\"", values.join(","));
            if literal.chars().count() > 257 {
                return Err(invalid("a list literal is at most 255 characters"));
            }
            Ok(literal)
        }
        WorkbookListSource::Range { range } => {
            let text = formula_text(range).trim();
            if text.is_empty() {
                return Err(invalid("a list range is required"));
            }
            Ok(text.to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/><hyperlinks/><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/></worksheet>"#;

    fn whole(lo: &str, hi: &str) -> WorkbookValidation {
        WorkbookValidation {
            kind: WorkbookValidationKind::Whole { operator: "between".into(), formulas: vec![lo.into(), hi.into()] },
            ignore_blank: true,
            in_cell_dropdown: true,
            input: Some(WorkbookValidationMessage { title: "수량".into(), text: "1~10 사이 정수".into() }),
            alert: Some(WorkbookValidationAlert { style: WorkbookAlertStyle::Stop, title: "입력 오류".into(), text: "1~10 사이만 입력".into() }),
        }
    }

    fn set(sheet: &[u8], range: &str, rule: WorkbookValidation) -> Vec<u8> {
        apply(sheet, &OfficeEdit::SetDataValidation { range: range.into(), rule }).unwrap()
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[test]
    fn whole_rule_matches_excel_xml() {
        let out = text(&set(SHEET.as_bytes(), "B2:B11", whole("1", "10")));
        assert!(out.contains(r#"<dataValidations count="1"><dataValidation type="whole" allowBlank="1" showInputMessage="1" showErrorMessage="1" errorTitle="입력 오류" error="1~10 사이만 입력" promptTitle="수량" prompt="1~10 사이 정수" sqref="B2:B11"><formula1>1</formula1><formula2>10</formula2></dataValidation></dataValidations>"#), "{out}");
        // The container goes before hyperlinks (CT_Worksheet order).
        assert!(out.find("<dataValidations").unwrap() < out.find("<hyperlinks").unwrap());
    }

    #[test]
    fn list_range_with_dropdown_hidden_and_warning_style() {
        let rule = WorkbookValidation {
            kind: WorkbookValidationKind::List { source: WorkbookListSource::Range { range: "$H$2:$H$5".into() } },
            ignore_blank: true,
            in_cell_dropdown: false,
            input: None,
            alert: Some(WorkbookValidationAlert { style: WorkbookAlertStyle::Warning, title: String::new(), text: String::new() }),
        };
        let out = text(&set(SHEET.as_bytes(), "E2:E11", rule));
        assert!(out.contains(r#"<dataValidation type="list" errorStyle="warning" allowBlank="1" showDropDown="1" showErrorMessage="1" sqref="E2:E11"><formula1>$H$2:$H$5</formula1></dataValidation>"#), "{out}");
    }

    #[test]
    fn literal_list_and_input_only_rules() {
        let list = WorkbookValidation {
            kind: WorkbookValidationKind::List { source: WorkbookListSource::Items { values: vec!["사과".into(), "배".into(), "포도".into()] } },
            ignore_blank: true,
            in_cell_dropdown: true,
            input: None,
            alert: Some(WorkbookValidationAlert { style: WorkbookAlertStyle::Information, title: "목록".into(), text: "목록에서 선택".into() }),
        };
        let out = text(&set(SHEET.as_bytes(), "D2:D11", list));
        assert!(out.contains(r#"<dataValidation type="list" errorStyle="information" allowBlank="1" showErrorMessage="1" errorTitle="목록" error="목록에서 선택" sqref="D2:D11"><formula1>"사과,배,포도"</formula1></dataValidation>"#), "{out}");
        let note = WorkbookValidation {
            kind: WorkbookValidationKind::Any,
            ignore_blank: true,
            in_cell_dropdown: true,
            input: Some(WorkbookValidationMessage { title: String::new(), text: "메모 입력".into() }),
            alert: None,
        };
        let out = text(&set(SHEET.as_bytes(), "K2:K11", note));
        assert!(out.contains(r#"<dataValidation allowBlank="1" showInputMessage="1" prompt="메모 입력" sqref="K2:K11"/>"#), "{out}");
    }

    /// The payload the GUI sends for a new rule (X5-C): input and alert on, with empty title and text, blank ignored, the
    /// dropdown on. Excel 16 saves these as below for a new rule (target/agile/x5/c/dv_default_truth.json, no xr:uid).
    #[test]
    fn gui_default_payloads_match_excels_saved_xml() {
        let whole_default = WorkbookValidation {
            kind: WorkbookValidationKind::Whole { operator: "between".into(), formulas: vec!["1".into(), "10".into()] },
            ignore_blank: true,
            in_cell_dropdown: true,
            input: Some(WorkbookValidationMessage { title: String::new(), text: String::new() }),
            alert: Some(WorkbookValidationAlert { style: WorkbookAlertStyle::Stop, title: String::new(), text: String::new() }),
        };
        let out = text(&set(SHEET.as_bytes(), "B2:B11", whole_default));
        assert!(
            out.contains(r#"<dataValidation type="whole" allowBlank="1" showInputMessage="1" showErrorMessage="1" sqref="B2:B11"><formula1>1</formula1><formula2>10</formula2></dataValidation>"#),
            "{out}"
        );
        let any_default = WorkbookValidation {
            kind: WorkbookValidationKind::Any,
            ignore_blank: true,
            in_cell_dropdown: true,
            input: Some(WorkbookValidationMessage { title: String::new(), text: String::new() }),
            alert: Some(WorkbookValidationAlert { style: WorkbookAlertStyle::Stop, title: String::new(), text: String::new() }),
        };
        let out = text(&set(SHEET.as_bytes(), "K2:K11", any_default));
        assert!(out.contains(r#"<dataValidation allowBlank="1" showInputMessage="1" showErrorMessage="1" sqref="K2:K11"/>"#), "{out}");
    }

    #[test]
    fn decimal_greater_than_writes_the_operator_after_the_style() {
        let rule = WorkbookValidation {
            kind: WorkbookValidationKind::Decimal { operator: "greaterThan".into(), formulas: vec!["0".into()] },
            ignore_blank: true,
            in_cell_dropdown: true,
            input: None,
            alert: Some(WorkbookValidationAlert { style: WorkbookAlertStyle::Warning, title: String::new(), text: "0보다 커야 함".into() }),
        };
        let out = text(&set(SHEET.as_bytes(), "C2:C11", rule));
        assert!(out.contains(r#"<dataValidation type="decimal" errorStyle="warning" operator="greaterThan" allowBlank="1" showErrorMessage="1" error="0보다 커야 함" sqref="C2:C11"><formula1>0</formula1></dataValidation>"#), "{out}");
    }

    #[test]
    fn setting_again_cuts_the_overlap_out_of_the_older_rule() {
        let first = text(&set(SHEET.as_bytes(), "B2:B11", whole("1", "10")));
        let second = text(&set(first.as_bytes(), "B5:B6", whole("1", "5")));
        let read = view(second.as_bytes()).unwrap();
        assert_eq!(read.len(), 2, "{second}");
        assert_eq!(read[0].ranges, vec!["B2:B4".to_owned(), "B7:B11".to_owned()]);
        assert_eq!(read[1].ranges, vec!["B5:B6".to_owned()]);
        assert!(second.contains(r#"<dataValidations count="2">"#), "{second}");
    }

    #[test]
    fn clearing_the_last_range_removes_the_container() {
        let made = text(&set(SHEET.as_bytes(), "B2:B11", whole("1", "10")));
        let cleared = apply(made.as_bytes(), &OfficeEdit::ClearDataValidation { range: "B2:B11".into() }).unwrap();
        assert!(!text(&cleared).contains("dataValidations"));
    }

    #[test]
    fn view_reads_back_what_was_written() {
        let out = set(SHEET.as_bytes(), "B2:B11", whole("1", "10"));
        let read = view(&out).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].ranges, vec!["B2:B11".to_owned()]);
        assert_eq!(read[0].rule, whole("1", "10"));
    }

    /// A list that Excel saved against another sheet lives in the extension list, with `xm:sqref` and `xm:f` children.
    #[test]
    fn view_reads_the_extension_list_on_another_sheet() {
        let sheet = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><sheetData/><extLst><ext uri="{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}"><x14:dataValidations count="1"><x14:dataValidation type="list" allowBlank="1" showErrorMessage="1"><x14:formula1><xm:f>Lists!$A$1:$A$2</xm:f></x14:formula1><xm:sqref>G1:G3</xm:sqref></x14:dataValidation></x14:dataValidations></ext></extLst></worksheet>"#;
        let found = view(sheet.as_bytes()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].ranges, vec!["G1:G3".to_owned()]);
        assert_eq!(found[0].rule.kind, WorkbookValidationKind::List { source: WorkbookListSource::Range { range: "Lists!$A$1:$A$2".into() } });
        assert!(found[0].rule.alert.is_some());
    }

    #[test]
    fn rejects_bad_operands() {
        let bad = WorkbookValidation { kind: WorkbookValidationKind::Whole { operator: "between".into(), formulas: vec!["1".into()] }, ..whole("1", "1") };
        assert!(apply(SHEET.as_bytes(), &OfficeEdit::SetDataValidation { range: "B2".into(), rule: bad }).is_err());
    }
}
