//! Page setup of a worksheet (X5-E). Reads the sheet's `pageSetup`, `pageMargins`, `headerFooter`, `printOptions`,
//! `rowBreaks`, `colBreaks` and `sheetPr/pageSetUpPr` elements, and the print area and print titles, which the workbook
//! keeps as defined names with the sheet's `localSheetId`.

use crate::invalid;
use designllm_contracts::{DltResult, WorkbookHeaderFooter, WorkbookPageMargins, WorkbookPageSetup};
use designllm_package::{xml, Package};
use roxmltree::{Document, Node};

/// The print settings of the sheet at `sheet_index` (its 0-based position in the workbook). `None` when the sheet part
/// has no print element and the workbook has no print name for the sheet.
pub(crate) fn view(root: Node<'_, '_>, book: &Document<'_>, sheet_index: usize) -> Option<WorkbookPageSetup> {
    let element = |name: &str| root.descendants().find(|n| n.is_element() && n.tag_name().name() == name);
    let page = element("pageSetup");
    let margins = element("pageMargins");
    let header_footer = element("headerFooter");
    let options = element("printOptions");
    let fit = element("pageSetUpPr");
    let row_breaks = element("rowBreaks");
    let col_breaks = element("colBreaks");
    let index = sheet_index.to_string();
    let names: Vec<Node<'_, '_>> = book
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "definedName" && n.attribute("localSheetId") == Some(index.as_str()))
        .collect();
    let has_print_element = [page, margins, header_footer, options, fit, row_breaks, col_breaks].iter().any(Option::is_some);
    if !has_print_element && names.is_empty() {
        return None;
    }

    let mut setup = WorkbookPageSetup::default();
    if let Some(p) = page {
        setup.paper_size = attr_u32(p, "paperSize", crate::builtin_formats::default_paper_size());
        setup.orientation = if p.attribute("orientation") == Some("landscape") { "landscape".into() } else { "portrait".into() };
        setup.scale = attr_u32(p, "scale", 100).clamp(10, 400);
        setup.fit_to_width = attr_u32(p, "fitToWidth", 1);
        setup.fit_to_height = attr_u32(p, "fitToHeight", 1);
        setup.use_first_page_number = flag(p, "useFirstPageNumber");
        setup.first_page_number = attr_u32(p, "firstPageNumber", 1);
    }
    if let Some(f) = fit {
        setup.fit_to_page = flag(f, "fitToPage");
    }
    if let Some(m) = margins {
        let d = WorkbookPageMargins::default();
        setup.margins = WorkbookPageMargins {
            left: attr_f64(m, "left", d.left),
            right: attr_f64(m, "right", d.right),
            top: attr_f64(m, "top", d.top),
            bottom: attr_f64(m, "bottom", d.bottom),
            header: attr_f64(m, "header", d.header),
            footer: attr_f64(m, "footer", d.footer),
        };
    }
    if let Some(o) = options {
        setup.center_horizontally = flag(o, "horizontalCentered");
        setup.center_vertically = flag(o, "verticalCentered");
        setup.print_gridlines = flag(o, "gridLines");
        setup.print_headings = flag(o, "headings");
    }
    if let Some(h) = header_footer {
        setup.header = section_text(h, "oddHeader");
        setup.footer = section_text(h, "oddFooter");
    }
    if let Some(r) = row_breaks {
        setup.row_breaks = breaks(r);
    }
    if let Some(c) = col_breaks {
        setup.column_breaks = breaks(c);
    }
    for name in names {
        apply_name(&mut setup, name);
    }
    Some(setup)
}

fn attr_u32(node: Node<'_, '_>, name: &str, default: u32) -> u32 {
    node.attribute(name).and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn attr_f64(node: Node<'_, '_>, name: &str, default: f64) -> f64 {
    node.attribute(name).and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn flag(node: Node<'_, '_>, name: &str) -> bool {
    matches!(node.attribute(name), Some("1" | "true"))
}

/// `brk id` counts from zero, and a break above row `id` starts the page at 1-based row `id + 1`.
fn breaks(node: Node<'_, '_>) -> Vec<u32> {
    node.children()
        .filter(|n| n.is_element() && n.tag_name().name() == "brk")
        .filter_map(|n| n.attribute("id")?.parse::<u32>().ok())
        .map(|id| id + 1)
        .collect()
}

fn section_text(header: Node<'_, '_>, tag: &str) -> WorkbookHeaderFooter {
    let text = header
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == tag)
        .and_then(|n| n.text())
        .unwrap_or("");
    split_sections(text)
}

/// Splits header or footer text at its `&L`, `&C` and `&R` codes. Other codes stay in their section. Text before any
/// section code is centred, as Excel does.
fn split_sections(text: &str) -> WorkbookHeaderFooter {
    let mut parts = [String::new(), String::new(), String::new()];
    let mut section = 1usize;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '&' {
            parts[section].push(ch);
            continue;
        }
        match chars.next() {
            Some('L') => section = 0,
            Some('C') => section = 1,
            Some('R') => section = 2,
            Some(next) => {
                parts[section].push('&');
                parts[section].push(next);
            }
            None => parts[section].push('&'),
        }
    }
    let [left, center, right] = parts;
    WorkbookHeaderFooter { left, center, right }
}

/// `_xlnm.Print_Area` and `_xlnm.Print_Titles` values look like `Report!$A$1:$F$62` and `Report!$A:$A,Report!$1:$2`.
fn apply_name(setup: &mut WorkbookPageSetup, name: Node<'_, '_>) {
    let Some(value) = name.text() else { return };
    let references = local_references(value);
    match name.attribute("name") {
        Some("_xlnm.Print_Area") => setup.print_area = Some(references.join(",")),
        Some("_xlnm.Print_Titles") => {
            for reference in references {
                let is_rows = reference.split_once(':').is_some_and(|(a, b)| {
                    !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()) && !b.is_empty() && b.chars().all(|c| c.is_ascii_digit())
                });
                if is_rows {
                    setup.print_title_rows = Some(reference);
                } else {
                    setup.print_title_columns = Some(reference);
                }
            }
        }
        _ => {}
    }
}

/// Commas inside a quoted sheet name are not area separators. Doubled apostrophes toggle twice.
fn local_references(value: &str) -> Vec<String> {
    let mut quoted = false;
    value.split(|ch| {
        if ch == '\'' { quoted = !quoted; }
        ch == ',' && !quoted
    }).map(|part| part.rsplit('!').next().unwrap_or(part).trim().replace('$', "")).collect()
}

// Writer (X5-E). The settings that `view` reads are spliced back into the sheet and workbook XML as text, so every other
// part of the sheet keeps its bytes. Each element goes where the schema sequence (`SHEET_ORDER`, `BOOK_ORDER`) puts it.

/// Worksheet children in schema sequence (CT_Worksheet).
const SHEET_ORDER: &[&str] = &[
    "sheetPr", "dimension", "sheetViews", "sheetFormatPr", "cols", "sheetData", "sheetCalcPr", "sheetProtection",
    "protectedRanges", "scenarios", "autoFilter", "sortState", "dataConsolidate", "customSheetViews", "mergeCells",
    "phoneticPr", "conditionalFormatting", "dataValidations", "hyperlinks", "printOptions", "pageMargins", "pageSetup",
    "headerFooter", "rowBreaks", "colBreaks", "customProperties", "cellWatches", "ignoredErrors", "smartTags", "drawing",
    "legacyDrawing", "legacyDrawingHF", "picture", "oleObjects", "controls", "webPublishItems", "tableParts", "extLst",
];
/// Workbook children in schema sequence (CT_Workbook).
const BOOK_ORDER: &[&str] = &[
    "fileVersion", "fileSharing", "workbookPr", "workbookProtection", "bookViews", "sheets", "functionGroups",
    "externalReferences", "definedNames", "calcPr", "oleSize", "customWorkbookViews", "pivotCaches", "smartTagPr",
    "smartTagTypes", "webPublishing", "fileRecoveryPr", "webPublishObjects", "extLst",
];
const BOOK_PART: &str = "xl/workbook.xml";
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// `brk max` of a row break is the last column (zero-based); of a column break, the last row (zero-based). Excel writes these.
const LAST_COLUMN_ZERO: u32 = 16_383;
const LAST_ROW_ZERO: u32 = 1_048_575;

fn text(package: &Package, part: &str) -> DltResult<String> {
    String::from_utf8(package.part(part)?.to_vec()).map_err(invalid)
}

fn child<'a, 'input>(parent: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    parent.children().find(|n| n.is_element() && n.tag_name().name() == name)
}

/// Offset of the closing tag of `element`, where a new child is appended.
fn closing_start(xml: &str, element: Node<'_, '_>) -> DltResult<usize> {
    let range = element.range();
    xml[range.clone()].rfind("</").map(|p| range.start + p).ok_or_else(|| invalid("element has no closing tag"))
}

/// Replaces the child `name` of the root element with `replacement`, inserts it in schema order, or removes it (`None`).
fn splice(xml: &str, order: &[&str], name: &str, replacement: Option<String>) -> DltResult<String> {
    let doc = Document::parse(xml).map_err(invalid)?;
    let root = doc.root_element();
    match (child(root, name), replacement) {
        (Some(node), Some(new)) => Ok(format!("{}{new}{}", &xml[..node.range().start], &xml[node.range().end..])),
        (Some(node), None) => Ok(format!("{}{}", &xml[..node.range().start], &xml[node.range().end..])),
        (None, None) => Ok(xml.to_owned()),
        (None, Some(new)) => {
            let rank = order.iter().position(|&o| o == name).ok_or_else(|| invalid(format!("{name} is not a known element")))?;
            let at = match root.children().filter(|n| n.is_element()).find(|n| order.iter().position(|&o| o == n.tag_name().name()).is_some_and(|r| r > rank)) {
                Some(next) => next.range().start,
                None => closing_start(xml, root)?,
            };
            Ok(format!("{}{new}{}", &xml[..at], &xml[at..]))
        }
    }
}

/// Rebuilds `sheetPr` with `pageSetUpPr fitToPage`, keeping its other attributes and children.
fn fit_to_page(xml: &str, fit: bool) -> DltResult<String> {
    let doc = Document::parse(xml).map_err(invalid)?;
    let sheet_pr = child(doc.root_element(), "sheetPr");
    if sheet_pr.is_none() && !fit {
        return Ok(xml.to_owned());
    }
    let mut attrs = String::new();
    let mut kept = String::new();
    let mut auto_breaks = String::new();
    if let Some(pr) = sheet_pr {
        for attr in pr.attributes().filter(|a| a.namespace().is_none()) {
            attrs += &format!(r#" {}="{}""#, attr.name(), xml::escape_attr(attr.value())?);
        }
        for c in pr.children().filter(|n| n.is_element()) {
            if c.tag_name().name() == "pageSetUpPr" {
                if let Some(v) = c.attribute("autoPageBreaks") {
                    auto_breaks = format!(r#" autoPageBreaks="{}""#, xml::escape_attr(v)?);
                }
            } else {
                kept += &xml[c.range()];
            }
        }
    }
    let rebuilt = format!(r#"<sheetPr{attrs}>{kept}<pageSetUpPr fitToPage="{}"{auto_breaks}/></sheetPr>"#, u8::from(fit));
    splice(xml, SHEET_ORDER, "sheetPr", Some(rebuilt))
}

fn page_setup_xml(setup: &WorkbookPageSetup, relationship: Option<&str>) -> DltResult<String> {
    let orientation = if setup.orientation == "landscape" { "landscape" } else { "portrait" };
    let mut attrs = format!(r#" paperSize="{}" orientation="{orientation}" scale="{}""#, setup.paper_size, setup.scale.clamp(10, 400));
    if setup.fit_to_page {
        attrs += &format!(r#" fitToWidth="{}" fitToHeight="{}""#, setup.fit_to_width, setup.fit_to_height);
    }
    if setup.use_first_page_number {
        attrs += &format!(r#" firstPageNumber="{}" useFirstPageNumber="1""#, setup.first_page_number);
    }
    if let Some(id) = relationship {
        attrs += &format!(r#" r:id="{}""#, xml::escape_attr(id)?);
    }
    Ok(format!("<pageSetup{attrs}/>"))
}

fn margins_xml(m: &WorkbookPageMargins) -> String {
    format!(r#"<pageMargins left="{}" right="{}" top="{}" bottom="{}" header="{}" footer="{}"/>"#, m.left, m.right, m.top, m.bottom, m.header, m.footer)
}

fn print_options_xml(setup: &WorkbookPageSetup) -> Option<String> {
    let flags = [
        ("horizontalCentered", setup.center_horizontally),
        ("verticalCentered", setup.center_vertically),
        ("headings", setup.print_headings),
        ("gridLines", setup.print_gridlines),
    ];
    let attrs: String = flags.iter().filter(|(_, on)| *on).map(|(name, _)| format!(r#" {name}="1""#)).collect();
    (!attrs.is_empty()).then(|| format!("<printOptions{attrs}/>"))
}

/// One header or footer as OOXML codes: `&L`, `&C` and `&R` sections, each only when it has text.
fn section_codes(band: &WorkbookHeaderFooter) -> Option<String> {
    let mut codes = String::new();
    if !band.left.is_empty() {
        codes += &format!("&L{}", band.left);
    }
    if !band.center.is_empty() {
        codes += &format!("&C{}", band.center);
    }
    if !band.right.is_empty() {
        codes += &format!("&R{}", band.right);
    }
    (!codes.is_empty()).then_some(codes)
}

/// The `headerFooter` element for `setup`. Even-page and first-page children and the flags of the existing element are kept.
fn header_footer_xml(xml: &str, setup: &WorkbookPageSetup) -> DltResult<Option<String>> {
    let doc = Document::parse(xml).map_err(invalid)?;
    let mut attrs = String::new();
    let mut kept = String::new();
    if let Some(existing) = child(doc.root_element(), "headerFooter") {
        for name in ["differentOddEven", "differentFirst", "scaleWithDoc", "alignWithMargins"] {
            if let Some(v) = existing.attribute(name) {
                attrs += &format!(r#" {name}="{}""#, xml::escape_attr(v)?);
            }
        }
        for c in existing.children().filter(|n| n.is_element() && !matches!(n.tag_name().name(), "oddHeader" | "oddFooter")) {
            kept += &xml[c.range()];
        }
    }
    let mut body = String::new();
    if let Some(codes) = section_codes(&setup.header) {
        body += &format!("<oddHeader>{}</oddHeader>", xml::escape_text(&codes)?);
    }
    if let Some(codes) = section_codes(&setup.footer) {
        body += &format!("<oddFooter>{}</oddFooter>", xml::escape_text(&codes)?);
    }
    body += &kept;
    Ok((!body.is_empty()).then(|| format!("<headerFooter{attrs}>{body}</headerFooter>")))
}

/// `rowBreaks` or `colBreaks` for the one-based first rows (columns) of the new pages. `None` when there are none.
fn breaks_xml(tag: &str, starts: &[u32], last: u32) -> Option<String> {
    let mut ids: Vec<u32> = starts.iter().copied().filter(|&b| b >= 2).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return None;
    }
    let items: String = ids.iter().map(|b| format!(r#"<brk id="{}" max="{last}" man="1"/>"#, b - 1)).collect();
    Some(format!(r#"<{tag} count="{n}" manualBreakCount="{n}">{items}</{tag}>"#, n = ids.len()))
}

/// The worksheet XML with the print settings of `setup` written in place. Print area and titles are workbook names.
fn sheet_xml(xml: &str, setup: &WorkbookPageSetup) -> DltResult<String> {
    let relationship = {
        let doc = Document::parse(xml).map_err(invalid)?;
        child(doc.root_element(), "pageSetup").and_then(|p| p.attribute((RELATIONSHIPS, "id")).map(str::to_owned))
    };
    let mut out = fit_to_page(xml, setup.fit_to_page)?;
    out = splice(&out, SHEET_ORDER, "pageSetup", Some(page_setup_xml(setup, relationship.as_deref())?))?;
    out = splice(&out, SHEET_ORDER, "pageMargins", Some(margins_xml(&setup.margins)))?;
    out = splice(&out, SHEET_ORDER, "printOptions", print_options_xml(setup))?;
    let header_footer = header_footer_xml(&out, setup)?;
    out = splice(&out, SHEET_ORDER, "headerFooter", header_footer)?;
    out = splice(&out, SHEET_ORDER, "rowBreaks", breaks_xml("rowBreaks", &setup.row_breaks, LAST_COLUMN_ZERO))?;
    out = splice(&out, SHEET_ORDER, "colBreaks", breaks_xml("colBreaks", &setup.column_breaks, LAST_ROW_ZERO))?;
    Ok(out)
}

/// The worksheet XML with one manual break added (`insert`) or removed. `tag` is `rowBreaks` or `colBreaks`; `at` is one-based.
fn break_xml(xml: &str, tag: &str, at: u32, insert: bool) -> DltResult<String> {
    let last = if tag == "rowBreaks" { LAST_COLUMN_ZERO } else { LAST_ROW_ZERO };
    let mut starts: Vec<u32> = {
        let doc = Document::parse(xml).map_err(invalid)?;
        child(doc.root_element(), tag)
            .map(|b| b.children().filter(|n| n.is_element() && n.tag_name().name() == "brk").filter_map(|n| n.attribute("id")?.parse::<u32>().ok()).map(|id| id + 1).collect())
            .unwrap_or_default()
    };
    if insert {
        starts.push(at);
    } else {
        starts.retain(|&b| b != at);
    }
    splice(xml, SHEET_ORDER, tag, breaks_xml(tag, &starts, last))
}

/// `Report!$A$1:$F$62` style references: the A1 text made absolute, one part per `:`.
fn absolute(reference: &str) -> String {
    reference
        .replace('$', "")
        .split(':')
        .map(|part| {
            let letters: String = part.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
            let digits = &part[letters.len()..];
            match (letters.is_empty(), digits.is_empty()) {
                (false, false) => format!("${letters}${digits}"),
                (false, true) => format!("${letters}"),
                _ => format!("${digits}"),
            }
        })
        .collect::<Vec<_>>()
        .join(":")
}

/// A print reference is letters and digits in one or two parts (`A1:F20`, `A:A`, `1:2`).
fn valid_reference(reference: &str) -> bool {
    let parts: Vec<&str> = reference.split(':').collect();
    (1..=2).contains(&parts.len())
        && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric()) && p.chars().any(|c| c.is_ascii_alphabetic()) || (!p.is_empty() && p.chars().all(|c| c.is_ascii_digit())))
}

/// The print area, print titles (columns, then rows) of sheet `index` as they are now, with the sheet prefix removed.
fn current_names(book: &str, index: usize) -> DltResult<(Option<String>, Option<String>, Option<String>)> {
    let doc = Document::parse(book).map_err(invalid)?;
    let local = index.to_string();
    let (mut area, mut columns, mut rows) = (None, None, None);
    for n in doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "definedName" && n.attribute("localSheetId") == Some(local.as_str())) {
        let value = n.text().unwrap_or("");
        match n.attribute("name") {
            Some("_xlnm.Print_Area") => area = Some(local_references(value).join(",")),
            Some("_xlnm.Print_Titles") => {
                for reference in local_references(value) {
                    let is_rows = reference.split(':').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
                    if is_rows {
                        rows = Some(reference);
                    } else {
                        columns = Some(reference);
                    }
                }
            }
            _ => {}
        }
    }
    Ok((area, columns, rows))
}

/// The workbook XML with the print area and print titles of sheet `index` replaced. `None` removes that name.
fn names_xml(book: &str, index: usize, area: Option<&str>, columns: Option<&str>, rows: Option<&str>) -> DltResult<String> {
    let doc = Document::parse(book).map_err(invalid)?;
    let root = doc.root_element();
    let sheets = child(root, "sheets").ok_or_else(|| invalid("workbook has no sheets"))?;
    let name = sheets
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "sheet")
        .nth(index)
        .and_then(|n| n.attribute("name"))
        .ok_or_else(|| invalid("unknown worksheet"))?;
    let local = index.to_string();
    let prefix = format!("'{}'!", name.replace('\'', "''"));
    let mut kept = String::new();
    if let Some(names) = child(root, "definedNames") {
        for n in names.children().filter(|n| n.is_element()) {
            let managed = matches!(n.attribute("name"), Some("_xlnm.Print_Area" | "_xlnm.Print_Titles")) && n.attribute("localSheetId") == Some(local.as_str());
            if !managed {
                kept += &book[n.range()];
            }
        }
    }
    let mut added = String::new();
    if let Some(area) = area {
        let mut ranges = Vec::new();
        for item in area.split(',').map(str::trim) {
            let plain = item.replace('$', "");
            let valid_band = plain.split_once(':').is_some_and(|(a, b)| {
                let row = |v: &str| !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit()) && crate::sheet::coordinate(&format!("A{v}")).is_ok();
                let col = |v: &str| !v.is_empty() && v.bytes().all(|c| c.is_ascii_alphabetic()) && crate::sheet::coordinate(&format!("{}1", v.to_ascii_uppercase())).is_ok();
                row(a) && row(b) || col(a) && col(b)
            });
            if !valid_band && crate::sqref::parse_rect(&plain).is_err() {
                return Err(invalid(format!("invalid print area {item}")));
            }
            ranges.push(format!("{prefix}{}", absolute(&plain)));
        }
        added += &format!(r#"<definedName name="_xlnm.Print_Area" localSheetId="{local}">{}</definedName>"#, xml::escape_text(&ranges.join(","))?);
    }
    let titles: Vec<String> = [columns, rows].into_iter().flatten().map(|t| format!("{prefix}{}", absolute(t))).collect();
    if !titles.is_empty() {
        added += &format!(r#"<definedName name="_xlnm.Print_Titles" localSheetId="{local}">{}</definedName>"#, xml::escape_text(&titles.join(","))?);
    }
    let body = format!("{kept}{added}");
    let replacement = (!body.is_empty()).then(|| format!("<definedNames>{body}</definedNames>"));
    splice(book, BOOK_ORDER, "definedNames", replacement)
}

fn write_names(package: &mut Package, index: usize, area: Option<&str>, columns: Option<&str>, rows: Option<&str>) -> DltResult<()> {
    let book = names_xml(&text(package, BOOK_PART)?, index, area, columns, rows)?;
    package.set_part(BOOK_PART, book.into_bytes())
}

/// Writes the print settings of worksheet `sheet_index` (package part `part`), with its print area and titles.
pub(crate) fn set(package: &mut Package, part: &str, sheet_index: usize, setup: &WorkbookPageSetup) -> DltResult<()> {
    let xml = sheet_xml(&text(package, part)?, setup)?;
    package.set_part(part, xml.into_bytes())?;
    write_names(package, sheet_index, setup.print_area.as_deref(), setup.print_title_columns.as_deref(), setup.print_title_rows.as_deref())
}

/// Adds (`insert`) or removes the manual page break that starts a new page at one-based `row` or `column` (exactly one).
pub(crate) fn break_at(package: &mut Package, part: &str, row: Option<u32>, column: Option<u32>, insert: bool) -> DltResult<()> {
    let (tag, at, limit) = match (row, column) {
        (Some(r), None) => ("rowBreaks", r, 1_048_576),
        (None, Some(c)) => ("colBreaks", c, 16_384),
        _ => return Err(invalid("a page break needs exactly one of row or column")),
    };
    if !(2..=limit).contains(&at) {
        return Err(invalid(format!("a page break at {at} is outside the worksheet or at its first row or column")));
    }
    let xml = break_xml(&text(package, part)?, tag, at, insert)?;
    package.set_part(part, xml.into_bytes())
}

/// Sets the print area of sheet `sheet_index` (`None` clears it) and keeps its print titles.
pub(crate) fn print_area(package: &mut Package, sheet_index: usize, range: Option<&str>) -> DltResult<()> {
    let (_, columns, rows) = current_names(&text(package, BOOK_PART)?, sheet_index)?;
    write_names(package, sheet_index, range, columns.as_deref(), rows.as_deref())
}

/// Sets the rows repeated at the top and the columns repeated at the left of sheet `sheet_index` (`None` clears each).
pub(crate) fn print_titles(package: &mut Package, sheet_index: usize, rows: Option<&str>, columns: Option<&str>) -> DltResult<()> {
    for reference in [rows, columns].into_iter().flatten() {
        if !valid_reference(reference) {
            return Err(invalid(format!("print title {reference} is not a row or column range")));
        }
    }
    let (area, _, _) = current_names(&text(package, BOOK_PART)?, sheet_index)?;
    write_names(package, sheet_index, area.as_deref(), columns, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetPr><pageSetUpPr fitToPage="1"/></sheetPr>
<printOptions horizontalCentered="1" gridLines="1"/>
<pageMargins left="0.5" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>
<pageSetup paperSize="9" fitToHeight="0" orientation="landscape"/>
<headerFooter><oddHeader>&amp;L&amp;A&amp;CQuarterly report&amp;R&amp;D</oddHeader><oddFooter>&amp;L&amp;F&amp;CPage &amp;P of &amp;N&amp;R&amp;T</oddFooter></headerFooter>
<rowBreaks count="1" manualBreakCount="1"><brk id="21" max="5" man="1"/></rowBreaks></worksheet>"#;

    const BOOK: &str = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><definedNames>
<definedName name="_xlnm.Print_Area" localSheetId="0">Report!$A$1:$F$62</definedName>
<definedName name="_xlnm.Print_Titles" localSheetId="0">Report!$A:$A,Report!$1:$2</definedName>
<definedName name="_xlnm.Print_Area" localSheetId="1">Second!$A$1:$C$10</definedName>
</definedNames></workbook>"#;

    #[test]
    fn reads_page_setup_margins_options_and_breaks() {
        let sheet = Document::parse(SHEET).unwrap();
        let book = Document::parse(BOOK).unwrap();
        let setup = view(sheet.root_element(), &book, 0).expect("setup");
        assert_eq!(setup.paper_size, 9);
        assert_eq!(setup.orientation, "landscape");
        assert!(setup.fit_to_page);
        assert_eq!(setup.fit_to_height, 0);
        assert_eq!(setup.margins.left, 0.5);
        assert!(setup.center_horizontally && setup.print_gridlines);
        assert_eq!(setup.row_breaks, vec![22]);
        assert_eq!(setup.print_area.as_deref(), Some("A1:F62"));
        assert_eq!(setup.print_title_columns.as_deref(), Some("A:A"));
        assert_eq!(setup.print_title_rows.as_deref(), Some("1:2"));
        assert_eq!(setup.header.left, "&A");
        assert_eq!(setup.header.center, "Quarterly report");
        assert_eq!(setup.header.right, "&D");
        assert_eq!(setup.footer.center, "Page &P of &N");
    }

    #[test]
    fn a_sheet_without_print_settings_has_none_and_names_follow_the_sheet_index() {
        let sheet = Document::parse(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#).unwrap();
        let book = Document::parse(BOOK).unwrap();
        assert!(view(sheet.root_element(), &book, 2).is_none());
        let second = view(sheet.root_element(), &book, 1).expect("print area of the second sheet");
        assert_eq!(second.print_area.as_deref(), Some("A1:C10"));
    }

    #[test]
    fn an_ampersand_pair_is_kept_and_does_not_start_a_section() {
        let parts = split_sections("R&&L&L");
        assert_eq!(parts.center, "R&&L");
        assert_eq!(parts.left, "");
    }
}

#[cfg(test)]
mod writer_tests {
    use super::*;
    use designllm_contracts::WorkbookHeaderFooter;

    const SHEET: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><dimension ref="A1:F62"/><sheetViews><sheetView workbookViewId="0"/></sheetViews><sheetFormatPr defaultRowHeight="15"/><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells><pageSetup paperSize="1" r:id="rId1"/><drawing r:id="rId2"/></worksheet>"#;
    const BOOK: &str = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><bookViews/><sheets><sheet name="Report" sheetId="1" r:id="rId1"/><sheet name="Second" sheetId="2" r:id="rId2"/></sheets><calcPr calcId="191029"/></workbook>"#;

    fn read_back(sheet: &str, book: &str, index: usize) -> Option<WorkbookPageSetup> {
        let sheet_doc = Document::parse(sheet).expect("sheet parses");
        let book_doc = Document::parse(book).expect("workbook parses");
        view(sheet_doc.root_element(), &book_doc, index)
    }

    #[test]
    fn settings_written_read_back_unchanged_and_in_schema_order() {
        let setup = WorkbookPageSetup {
            paper_size: 9,
            orientation: "landscape".into(),
            scale: 85,
            margins: WorkbookPageMargins { left: 0.5, right: 0.7, top: 0.75, bottom: 0.75, header: 0.3, footer: 0.3 },
            center_horizontally: true,
            print_gridlines: true,
            print_headings: true,
            header: WorkbookHeaderFooter { left: "&A".into(), center: "Quarterly report".into(), right: "&D".into() },
            footer: WorkbookHeaderFooter { left: String::new(), center: "Page &P of &N".into(), right: String::new() },
            row_breaks: vec![22],
            column_breaks: vec![4],
            print_area: Some("A1:F62".into()),
            print_title_columns: Some("A:A".into()),
            print_title_rows: Some("1:2".into()),
            ..WorkbookPageSetup::default()
        };
        let sheet = sheet_xml(SHEET, &setup).expect("sheet");
        let book = names_xml(BOOK, 0, setup.print_area.as_deref(), setup.print_title_columns.as_deref(), setup.print_title_rows.as_deref()).expect("names");
        assert_eq!(read_back(&sheet, &book, 0), Some(setup));
        let sheet_doc = Document::parse(&sheet).expect("parses");
        let order: Vec<&str> = sheet_doc.root_element().children().filter(|n| n.is_element()).map(|n| n.tag_name().name()).collect();
        assert_eq!(
            order,
            ["dimension", "sheetViews", "sheetFormatPr", "sheetData", "mergeCells", "printOptions", "pageMargins", "pageSetup", "headerFooter", "rowBreaks", "colBreaks", "drawing"]
        );
        assert!(sheet.contains(r#"r:id="rId1""#), "the printer settings relationship is kept");
    }

    #[test]
    fn a_default_setup_removes_the_print_elements_it_does_not_need() {
        let setup = WorkbookPageSetup { print_gridlines: true, ..WorkbookPageSetup::default() };
        let first = sheet_xml(SHEET, &setup).expect("sheet");
        let plain = sheet_xml(&first, &WorkbookPageSetup::default()).expect("sheet");
        assert!(!plain.contains("<printOptions"), "all-false print options drop the element");
        assert!(!plain.contains("<headerFooter"), "empty header and footer drop the element");
        assert!(!plain.contains("<rowBreaks"), "no breaks drop the element");
    }

    #[test]
    fn fit_to_page_is_written_into_sheet_pr() {
        let setup = WorkbookPageSetup { fit_to_page: true, fit_to_width: 1, fit_to_height: 0, ..WorkbookPageSetup::default() };
        let sheet = sheet_xml(SHEET, &setup).expect("sheet");
        assert!(sheet.starts_with(r#"<?xml"#) && sheet.contains(r#"<sheetPr><pageSetUpPr fitToPage="1"/></sheetPr><dimension"#));
        let read = read_back(&sheet, &names_xml(BOOK, 0, None, None, None).expect("names"), 0).expect("setup");
        assert!(read.fit_to_page);
        assert_eq!(read.fit_to_height, 0);
    }

    #[test]
    fn page_breaks_add_and_remove_in_place() {
        let once = break_xml(SHEET, "rowBreaks", 10, true).expect("insert");
        let twice = break_xml(&once, "rowBreaks", 5, true).expect("insert again");
        let starts = |xml: &str| -> Vec<u32> {
            let doc = Document::parse(xml).expect("parses");
            child(doc.root_element(), "rowBreaks")
                .map(|b| b.children().filter(|n| n.is_element()).filter_map(|n| n.attribute("id")?.parse::<u32>().ok()).map(|id| id + 1).collect())
                .unwrap_or_default()
        };
        assert_eq!(starts(&twice), vec![5, 10]);
        let removed = break_xml(&twice, "rowBreaks", 5, false).expect("remove");
        assert_eq!(starts(&removed), vec![10]);
    }

    #[test]
    fn print_areas_survive_title_changes_and_quoted_sheet_names() {
        let book = BOOK.replace("Report", "Q1, O'Brien");
        let book = names_xml(&book, 0, Some("A1:B3,A8:B10"), None, Some("1:1")).unwrap();
        assert!(book.contains("'Q1, O''Brien'!$A$1:$B$3,'Q1, O''Brien'!$A$8:$B$10"));
        let (area, _, rows) = current_names(&book, 0).unwrap();
        assert_eq!(area.as_deref(), Some("A1:B3,A8:B10"));
        assert_eq!(rows.as_deref(), Some("1:1"));
        let changed = names_xml(&book, 0, area.as_deref(), Some("A:B"), None).unwrap();
        assert_eq!(current_names(&changed, 0).unwrap().0, area);
        assert!(names_xml(&book, 0, Some("A1:B3,,A8:B10"), None, None).is_err());
    }

    #[test]
    fn print_names_keep_each_other_and_other_sheets() {
        let both = names_xml(BOOK, 0, Some("A1:F62"), None, Some("1:2")).expect("names");
        assert!(both.contains("'Report'!$A$1:$F$62") && both.contains("'Report'!$1:$2"), "absolute references with the sheet name");
        let (area, columns, rows) = current_names(&both, 0).expect("current");
        assert_eq!((area.as_deref(), columns.as_deref(), rows.as_deref()), (Some("A1:F62"), None, Some("1:2")));
        let other = names_xml(&both, 1, Some("A1:C10"), None, None).expect("second sheet");
        let (other_area, _, _) = current_names(&other, 1).expect("second");
        assert_eq!(other_area.as_deref(), Some("A1:C10"));
        let (kept_area, _, kept_rows) = current_names(&other, 0).expect("first kept");
        assert_eq!((kept_area.as_deref(), kept_rows.as_deref()), (Some("A1:F62"), Some("1:2")));
        let cleared = names_xml(&other, 0, None, Some("A:A"), Some("1:2")).expect("cleared");
        let (area, columns, _) = current_names(&cleared, 0).expect("current");
        assert_eq!((area, columns.as_deref()), (None, Some("A:A")));
    }

    #[test]
    fn invalid_references_are_refused() {
        assert!(valid_reference("A1:F20") && valid_reference("A:A") && valid_reference("1:2") && valid_reference("B2"));
        assert!(!valid_reference("") && !valid_reference("A1:") && !valid_reference("$A$1") && !valid_reference("A1:B2:C3"));
    }
}
