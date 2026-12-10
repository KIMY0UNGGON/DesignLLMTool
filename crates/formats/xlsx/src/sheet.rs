use super::*;
use designllm_package::xml::{self, Splice};
use ironcalc::base::{cell::CellValue, expressions::utils::column_to_number, types::{Cell, CellType, FormulaValue}};
use roxmltree::{Document, Node};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const BOOK: &str = "xl/workbook.xml";
const XLSM_MAIN: &str = "application/vnd.ms-excel.sheet.macroEnabled.main+xml";

fn relationship_kind(rel_type: &str) -> Option<&'static str> {
    let name = rel_type.rsplit('/').next()?.to_ascii_lowercase();
    match name.as_str() {
        "worksheet" => Some("worksheet"), "chartsheet" => Some("chartsheet"),
        "dialogsheet" => Some("dialogsheet"), "macrosheet" | "xlmacrosheet" | "xlintlmacrosheet" => Some("macrosheet"),
        _ => None,
    }
}

pub(super) fn part_kind(pkg: &Package, part: &str) -> DltResult<&'static str> {
    for rel in opc::parse_rels(pkg.part(&opc::rels_part_for(BOOK))?)? {
        if !rel.external {
            if let Some(kind) = relationship_kind(&rel.rel_type) {
                if opc::resolve_target(BOOK, &rel.target)? == part {
                    return Ok(kind);
                }
            }
        }
    }
    Err(invalid("missing sheet relationship"))
}

pub(super) fn document(bytes: &[u8]) -> DltResult<Document<'_>> {
    Document::parse(std::str::from_utf8(bytes).map_err(invalid)?).map_err(invalid)
}

pub(super) fn child<'a>(node: Node<'a, 'a>, tag: &str) -> Option<Node<'a, 'a>> {
    node.children().find(|n| n.has_tag_name((NS, tag)))
}

/// The text of a string item (a shared string `si`, or the `is` of an inline-string cell): its `t`, or the `t` of each
/// rich-text run `r`. The phonetic guide runs (`rPh`) are not part of the cell text.
pub(super) fn string_item_text(item: Node<'_, '_>) -> String {
    item.children()
        .filter_map(|n| if n.has_tag_name((NS, "r")) { child(n, "t") } else { n.has_tag_name((NS, "t")).then_some(n) })
        .filter_map(|t| t.text())
        .collect()
}

/// Days to add to a date serial of this workbook to get the serial of the same day in the 1900 date system: 1462 when
/// the workbook uses the 1904 date system (`workbookPr date1904`), else 0.
pub(super) fn date_system_offset(pkg: &Package) -> DltResult<f64> {
    let doc = document(pkg.part(BOOK)?)?;
    let date1904 = child(doc.root_element(), "workbookPr").and_then(|n| n.attribute("date1904")).is_some_and(|v| matches!(v, "1" | "true"));
    Ok(if date1904 { 1462.0 } else { 0.0 })
}

/// The text of shared string `index`; empty when the workbook has no shared strings.
pub(super) fn shared_string(pkg: &Package, index: usize) -> DltResult<String> {
    const SHARED: &str = "xl/sharedStrings.xml";
    if !pkg.has_part(SHARED) {
        return Ok(String::new());
    }
    let doc = document(pkg.part(SHARED)?)?;
    let item = doc.root_element().children().filter(|n| n.has_tag_name((NS, "si"))).nth(index);
    Ok(string_item_text(item.ok_or_else(|| invalid("shared string index out of range"))?))
}

/// DrawingML chart workbooks often omit the optional style collections. IronCalc needs them for its calculation model.
/// The flag tells whether a sheet uses AGGREGATE or DOLLAR, which the calculation model computes itself.
pub(super) fn calculation_copy(bytes: &[u8]) -> DltResult<(std::borrow::Cow<'_, [u8]>, bool)> {
    let mut pkg = Package::open(bytes)?;
    let rel_path = opc::rels_part_for(BOOK);
    let mut rels = opc::parse_rels(pkg.part(&rel_path)?)?;
    let mut replaced = false;
    for (index, rel) in rels.iter_mut().enumerate() {
        if !rel.external && relationship_kind(&rel.rel_type).is_some_and(|kind| kind != "worksheet") {
            let mut path = format!("xl/worksheets/__designllm_placeholder_{index}.xml");
            while pkg.has_part(&path) { path.push('_'); }
            pkg.set_part(&path, format!(r#"<worksheet xmlns="{NS}"><sheetData/></worksheet>"#).into_bytes())?;
            rel.target = path.strip_prefix("xl/").unwrap_or(&path).to_owned();
            rel.rel_type = format!("{REL}/worksheet");
            replaced = true;
        }
    }
    if replaced { pkg.set_part(&rel_path, opc::rels_to_xml(&rels))?; }
    let mut special_functions = false;
    for part in parts(&pkg)? {
        let text = String::from_utf8_lossy(pkg.part(&part)?).to_ascii_uppercase();
        special_functions |= text.contains("AGGREGATE(") || text.contains("DOLLAR(");
    }
    let part = "xl/styles.xml";
    let empty = format!(r#"<styleSheet xmlns="{NS}"></styleSheet>"#);
    let styles = if pkg.has_part(part) { pkg.part(part)? } else { empty.as_bytes() };
    let d = document(styles)?;
    let root = d.root_element();
    let mut xml = String::new();
    for (name, entry) in [
        ("fonts", r#"<font><sz val="11"/><name val="Calibri"/></font>"#),
        ("fills", r#"<fill><patternFill patternType="none"/></fill>"#),
        ("borders", "<border/>"),
        ("cellStyleXfs", r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>"#),
        ("cellXfs", r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>"#),
        ("cellStyles", r#"<cellStyle name="Normal" xfId="0" builtinId="0"/>"#),
    ] {
        if child(root, name).is_none() {
            xml.push_str(&format!(r#"<{name} xmlns="{NS}" count="1">{entry}</{name}>"#));
        }
    }
    if xml.is_empty() && !replaced {
        return Ok((std::borrow::Cow::Borrowed(bytes), special_functions));
    }
    if xml.is_empty() { return Ok((std::borrow::Cow::Owned(pkg.encode()?), special_functions)); }
    let edit = xml::insert_child(styles, &root.range(), None, &xml)?;
    let updated = xml::apply_checked(styles, vec![edit])?;
    pkg.set_part(part, updated)?;
    Ok((std::borrow::Cow::Owned(pkg.encode()?), special_functions))
}

pub(super) fn kind(pkg: &Package) -> DltResult<ArtifactKind> {
    let types = opc::ContentTypes::parse(pkg.part("[Content_Types].xml")?)?;
    match types.content_type_for(BOOK) {
        Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml") => Ok(ArtifactKind::Xlsx),
        Some(XLSM_MAIN) => Ok(ArtifactKind::Xlsm),
        _ => Err(invalid("unsupported workbook content type")),
    }
}

pub(super) fn macro_enabled_blank(bytes: &[u8]) -> DltResult<Vec<u8>> {
    let mut pkg = Package::open(bytes)?;
    let mut types = opc::ContentTypes::parse(pkg.part("[Content_Types].xml")?)?;
    types.set_override(BOOK, XLSM_MAIN);
    pkg.set_part("[Content_Types].xml", types.to_xml())?;
    pkg.encode()
}

pub(super) fn parts(pkg: &Package) -> DltResult<Vec<String>> {
    kind(pkg)?;
    let book = document(pkg.part(BOOK)?)?;
    let rels = opc::parse_rels(pkg.part(&opc::rels_part_for(BOOK))?)?;
    let sheets = child(book.root_element(), "sheets").ok_or_else(|| invalid("missing sheets"))?;
    let mut parts = Vec::new();
    for sheet in sheets.children().filter(|n| n.has_tag_name((NS, "sheet"))) {
        let id = sheet.attribute((REL, "id")).ok_or_else(|| invalid("missing sheet relationship"))?;
        let rel = rels
            .iter()
            .find(|r| r.id == id && !r.external && relationship_kind(&r.rel_type).is_some())
            .ok_or_else(|| DltError::unsupported("unsupported sheet relationship"))?;
        let part = opc::resolve_target(BOOK, &rel.target)?;
        if !pkg.has_part(&part) || parts.contains(&part) {
            return Err(invalid("missing or repeated sheet part"));
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return Err(invalid("missing worksheets"));
    }
    Ok(parts)
}

pub(super) fn target(id: &str) -> DltResult<(usize, &str, i32, i32)> {
    let (sheet, addr) = id.split_once('!').ok_or_else(|| invalid("use a cell address such as 1!A1"))?;
    let sheet =
        sheet.parse::<usize>().ok().and_then(|s| s.checked_sub(1)).ok_or_else(|| invalid("invalid sheet number"))?;
    let (r, c) = coordinate(addr)?;
    Ok((sheet, addr, r, c))
}

pub(super) fn coordinate(addr: &str) -> DltResult<(i32, i32)> {
    let letters = addr.bytes().take_while(u8::is_ascii_uppercase).count();
    if !(1..=3).contains(&letters) {
        return Err(invalid("invalid cell column"));
    }
    let (column, row) = addr.split_at(letters);
    if row.starts_with('0') || !row.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("invalid row"));
    }
    let column = column_to_number(column).map_err(invalid)?;
    let row: i32 = row.parse().map_err(invalid)?;
    if !(1..=1_048_576).contains(&row) || !(1..=16_384).contains(&column) {
        return Err(invalid("address outside worksheet"));
    }
    Ok((row, column))
}

pub(super) fn bounds(reference: &str) -> DltResult<((i32, i32), (i32, i32))> {
    let (lo, hi) = reference.split_once(':').unwrap_or((reference, reference));
    Ok((coordinate(lo)?, coordinate(hi)?))
}

pub(super) fn normal_font(pkg: &Package) -> Option<(String, f64)> {
    let get = || -> Option<(String, f64)> {
        let styles = document(pkg.part("xl/styles.xml").ok()?).ok()?;
        let root = styles.root_element();
        let normal = child(root, "cellStyles")?.children().find(|n| n.attribute("name") == Some("Normal") || n.attribute("builtinId") == Some("0"))?;
        let xf = child(root, "cellStyleXfs")?.children().filter(Node::is_element).nth(normal.attribute("xfId")?.parse().ok()?)?;
        let font = child(root, "fonts")?.children().filter(Node::is_element).nth(xf.attribute("fontId").unwrap_or("0").parse().ok()?)?;
        // Excel writes the face it displays into <name> even for a scheme font (Korean Excel: 맑은 고딕 while the
        // theme's latin face differs), so the theme is consulted only when <name> is missing.
        let named = child(font, "name").and_then(|n| n.attribute("val")).map(str::to_owned);
        let mut name = named.clone().unwrap_or_default();
        if let Some(scheme) = child(font, "scheme").and_then(|n| n.attribute("val")).filter(|_| named.is_none()) {
            let theme_part = opc::parse_rels(pkg.part(&opc::rels_part_for(BOOK)).ok()?).ok()?
                .into_iter().find(|r| !r.external && r.rel_type.ends_with("/theme"))
                .and_then(|r| opc::resolve_target(BOOK, &r.target).ok());
            if let Some(theme) = theme_part.and_then(|p| pkg.part(&p).ok()).and_then(|b| document(b).ok()) {
                let tag = if scheme == "major" { "majorFont" } else { "minorFont" };
                if let Some(typeface) = theme.descendants().find(|n| n.is_element() && n.tag_name().name() == tag)
                    .and_then(|n| n.children().find(|c| c.is_element() && c.tag_name().name() == "latin"))
                    .and_then(|n| n.attribute("typeface")) {
                    name = typeface.to_owned();
                }
            }
        }
        let size: f64 = child(font, "sz")?.attribute("val")?.parse().ok()?;
        Some((name, size))
    };
    get()
}

pub(super) fn normal_width_padding(pkg: &Package) -> f64 {
    let (name, size) = normal_font(pkg).unwrap_or_else(|| ("Calibri".to_owned(), 11.0));
    designllm_contracts::workbook_metrics::normal_width_padding(&name, size)
}

pub(super) fn freeze_panes(pkg: &mut Package, part: &str, row: u32, column: u32, view_row: u32, view_column: u32, pane: (u32, u32)) -> DltResult<()> {
    if row >= 1_048_576 || column >= 16_384 || view_row > row || view_column > column {
        return Err(invalid("freeze position outside worksheet"));
    }
    // The scrolling pane starts at or after the split: a top-left cell above or left of the split is not a pane.
    if row > view_row || column > view_column {
        if pane.0 < row || pane.1 < column || pane.0 >= 1_048_576 || pane.1 >= 16_384 { return Err(invalid("scrolling pane must start at or after the split")); }
    }
    let mut bytes = pkg.part(part)?.to_vec();
    let doc = document(&bytes)?;
    let root = doc.root_element();
    if child(root, "sheetProtection").is_some() { return Err(DltError::unsupported("worksheet is protected")); }
    if child(root, "sheetViews").is_none() {
        let before = root.children().filter(Node::is_element).find(|n| !matches!(n.tag_name().name(), "sheetPr" | "dimension")).map(|n| n.range().start);
        let edit = xml::insert_child(&bytes, &root.range(), before, &format!(r#"<sheetViews xmlns="{NS}"><sheetView workbookViewId="0"/></sheetViews>"#))?;
        bytes = xml::apply_checked(&bytes, vec![edit])?;
    }
    let doc = document(&bytes)?;
    let views = child(doc.root_element(), "sheetViews").ok_or_else(|| invalid("missing sheetViews"))?;
    if child(views, "sheetView").is_none() {
        let edit = xml::insert_child(&bytes, &views.range(), None, &format!(r#"<sheetView xmlns="{NS}" workbookViewId="0"/>"#))?;
        bytes = xml::apply_checked(&bytes, vec![edit])?;
    }
    let doc = document(&bytes)?;
    let views = child(doc.root_element(), "sheetViews").ok_or_else(|| invalid("missing sheetViews"))?;
    let view = child(views, "sheetView").ok_or_else(|| invalid("missing sheetView"))?;
    let split = row > view_row || column > view_column;
    let plain = view.children().any(|n| n.has_tag_name((NS, "selection")) && n.attribute("pane").is_none());
    // Unfreezing keeps the active cell of the pane that was active (Excel: freeze at B3, unfreeze -> selection B3).
    let active = view.children().find(|n| n.has_tag_name((NS, "pane"))).and_then(|pane| pane.attribute("activePane")).and_then(|name| {
        view.children().find(|n| n.has_tag_name((NS, "selection")) && n.attribute("pane") == Some(name))
            .map(|n| (n.attribute("activeCell").unwrap_or("A1").to_owned(), n.attribute("sqref").unwrap_or("A1").to_owned()))
    }).unwrap_or_else(|| ("A1".to_owned(), "A1".to_owned()));
    // A sheet that had a split gets the active cell back as its one selection; one without a split keeps its selection.
    let had_pane = view.children().any(|n| n.has_tag_name((NS, "pane")));
    let mut edits = Vec::new();
    for n in view.children().filter(Node::is_element) {
        let is_selection = n.has_tag_name((NS, "selection"));
        if n.has_tag_name((NS, "pane")) || (is_selection && (split || had_pane || n.attribute("pane").is_some())) {
            edits.push(xml::remove_element(&n.range()));
        }
    }
    if split {
        // The sheet view keeps the origin of the window (Excel writes sheetView/@topLeftCell while scrolled).
        match (view_row, view_column) {
            (0, 0) => {
                if let Some(splice) = crate::filter::remove_attribute(&bytes, &view.range(), "topLeftCell")? { edits.push(splice); }
            }
            _ => edits.push(xml::set_attribute(&bytes, &view.range(), "topLeftCell", &cell_address(view_row, view_column)?)?),
        }
    }
    bytes = xml::apply_checked(&bytes, edits)?;
    let doc = document(&bytes)?;
    let view = child(child(doc.root_element(), "sheetViews").unwrap(), "sheetView").unwrap();
    let fragment = if split {
        let (x_split, y_split) = (column - view_column, row - view_row);
        let x = if x_split > 0 { format!(r#" xSplit="{x_split}""#) } else { String::new() };
        let y = if y_split > 0 { format!(r#" ySplit="{y_split}""#) } else { String::new() };
        let pane_name = match (x_split > 0, y_split > 0) { (true, true) => "bottomRight", (false, true) => "bottomLeft", _ => "topRight" };
        let (pane_row, pane_column) = pane;
        let active_cell = cell_address(row, column)?;
        let mut selections = String::new();
        if (view_row, view_column) != (0, 0) {
            let origin = cell_address(view_row, view_column)?;
            selections.push_str(&format!(r#"<selection xmlns="{NS}" activeCell="{origin}" sqref="{origin}"/>"#));
        }
        if x_split > 0 && y_split > 0 {
            let top_right = cell_address(view_row, column)?;
            let bottom_left = cell_address(row, view_column)?;
            selections.push_str(&format!(r#"<selection xmlns="{NS}" pane="topRight" activeCell="{top_right}" sqref="{top_right}"/>"#));
            selections.push_str(&format!(r#"<selection xmlns="{NS}" pane="bottomLeft" activeCell="{bottom_left}" sqref="{bottom_left}"/>"#));
        }
        selections.push_str(&format!(r#"<selection xmlns="{NS}" pane="{pane_name}" activeCell="{active_cell}" sqref="{active_cell}"/>"#));
        let pane_cell = cell_address(pane_row, pane_column)?;
        format!(r#"<pane xmlns="{NS}"{x}{y} topLeftCell="{pane_cell}" activePane="{pane_name}" state="frozen"/>{selections}"#)
    } else if plain && !had_pane {
        String::new()
    } else {
        format!(r#"<selection xmlns="{NS}" activeCell="{}" sqref="{}"/>"#, active.0, active.1)
    };
    let before = view.children().find(Node::is_element).map(|n| n.range().start);
    let edit = xml::insert_child(&bytes, &view.range(), before, &fragment)?;
    pkg.set_part(part, xml::apply_checked(&bytes, vec![edit])?)
}

/// A1 address of a zero-based (row, column).
fn cell_address(row: u32, column: u32) -> DltResult<String> {
    Ok(format!("{}{}", number_to_column(column as i32 + 1).ok_or_else(|| invalid("invalid column"))?, row + 1))
}

pub(super) fn edit_dimensions(pkg: &mut Package, part: &str, edit: &OfficeEdit) -> DltResult<()> {
    let bytes = pkg.part(part)?;
    let doc = document(bytes)?;
    let root = doc.root_element();
    if child(root, "sheetProtection").is_some() { return Err(DltError::unsupported("worksheet is protected")); }
    let splice = match edit {
        OfficeEdit::RowHeight { row, height } => {
            let row = row.checked_add(1).filter(|v| *v <= 1_048_576).ok_or_else(|| invalid("invalid row"))?;
            if !height.is_finite() || *height < 0.0 || *height > 409.0 { return Err(invalid("row height must be between 0 and 409 points")); }
            let data = child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
            let mut before = None;
            let mut found = None;
            for n in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
                let index: u32 = n.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
                if index == row { found = Some(n); break; }
                if index > row { before = Some(n.range().start); break; }
            }
            if let Some(n) = found {
                let original = &bytes[n.range()];
                let updated = xml::apply(original, vec![xml::set_attribute(original, &(0..original.len()), "ht", &height.to_string())?, xml::set_attribute(original, &(0..original.len()), "customHeight", "1")?])?;
                Splice { range: n.range(), replacement: updated }
            } else {
                xml::insert_child(bytes, &data.range(), before, &format!(r#"<row xmlns="{NS}" r="{row}" ht="{height}" customHeight="1"/>"#))?
            }
        }
        OfficeEdit::ColumnWidth { column, width } => {
            let column = column.checked_add(1).filter(|v| *v <= 16_384).ok_or_else(|| invalid("invalid column"))?;
            if !width.is_finite() || *width < 0.0 || *width > 255.0 { return Err(invalid("column width must be between 0 and 255 characters")); }
            let padding = normal_width_padding(pkg);
            let width = ((width + padding) * 256.0).trunc() / 256.0;
            let fragment = format!(r#"<col xmlns="{NS}" min="{column}" max="{column}" width="{width}" customWidth="1"/>"#);
            if let Some(cols) = child(root, "cols") {
                let mut before = None;
                let mut found = None;
                for n in cols.children().filter(|n| n.has_tag_name((NS, "col"))) {
                    let min: u32 = n.attribute("min").ok_or_else(|| invalid("missing column min"))?.parse().map_err(invalid)?;
                    let max: u32 = n.attribute("max").ok_or_else(|| invalid("missing column max"))?.parse().map_err(invalid)?;
                    if min == 0 || max < min || max > 16_384 { return Err(invalid("invalid column range")); }
                    if (min..=max).contains(&column) { found = Some((n, min, max)); break; }
                    if min > column { before = Some(n.range().start); break; }
                }
                if let Some((n, min, max)) = found {
                    let original = &bytes[n.range()];
                    let copy = |a: u32, b: u32, change: bool| -> DltResult<Vec<u8>> {
                        let mut x = original.to_vec();
                        for (name, value) in [("min", a.to_string()), ("max", b.to_string())].into_iter().chain(change.then_some(("width", width.to_string()))).chain(change.then_some(("customWidth", "1".into()))) {
                            let edit = xml::set_attribute(&x, &(0..x.len()), name, &value)?;
                            x = xml::apply(&x, vec![edit])?;
                        }
                        Ok(x)
                    };
                    let mut replacement = Vec::new();
                    if min < column { replacement.extend(copy(min, column - 1, false)?); }
                    replacement.extend(copy(column, column, true)?);
                    if column < max { replacement.extend(copy(column + 1, max, false)?); }
                    Splice { range: n.range(), replacement }
                } else { xml::insert_child(bytes, &cols.range(), before, &fragment)? }
            } else {
                let before = root.children().filter(Node::is_element).find(|n| matches!(n.tag_name().name(), "sheetData" | "sheetCalcPr" | "sheetProtection" | "protectedRanges" | "scenarios" | "autoFilter" | "sortState" | "dataConsolidate" | "customSheetViews" | "mergeCells" | "phoneticPr" | "conditionalFormatting" | "dataValidations" | "hyperlinks" | "printOptions" | "pageMargins" | "pageSetup" | "headerFooter" | "rowBreaks" | "colBreaks" | "customProperties" | "cellWatches" | "ignoredErrors" | "smartTags" | "drawing" | "legacyDrawing" | "legacyDrawingHF" | "picture" | "oleObjects" | "controls" | "webPublishItems" | "tableParts" | "extLst")).map(|n| n.range().start);
                xml::insert_child(bytes, &root.range(), before, &format!(r#"<cols xmlns="{NS}">{fragment}</cols>"#))?
            }
        }
        _ => return Err(DltError::unsupported("unsupported worksheet edit")),
    };
    let updated = xml::apply_checked(bytes, vec![splice])?;
    pkg.set_part(part, updated)
}

pub(super) fn edit_merge(pkg: &mut Package, part: &str, edit: &OfficeEdit) -> DltResult<()> {
    let (row, col, span) = match edit {
        OfficeEdit::Merge { row, column, row_span, column_span } => (*row, *column, Some((*row_span, *column_span))),
        OfficeEdit::Split { row, column } => (*row, *column, None),
        _ => return Err(DltError::unsupported("unsupported worksheet edit")),
    };
    let row = row.checked_add(1).filter(|v| *v <= 1_048_576).ok_or_else(|| invalid("invalid row"))? as i32;
    let col = col.checked_add(1).filter(|v| *v <= 16_384).ok_or_else(|| invalid("invalid column"))? as i32;
    let end = if let Some((height, width)) = span {
        if height == 0 || width == 0 || (height == 1 && width == 1) {
            return Err(invalid("merge must contain at least two cells"));
        }
        let r = (row as u32).checked_add(height - 1).filter(|v| *v <= 1_048_576).ok_or_else(|| invalid("invalid merge row"))?;
        let c = (col as u32).checked_add(width - 1).filter(|v| *v <= 16_384).ok_or_else(|| invalid("invalid merge column"))?;
        (r as i32, c as i32)
    } else { (row, col) };
    let bytes = pkg.part(part)?;
    let doc = document(bytes)?;
    let root = doc.root_element();
    if child(root, "sheetProtection").is_some() { return Err(DltError::unsupported("worksheet is protected")); }
    let merges = child(root, "mergeCells");
    let mut selected = None;
    if let Some(merges) = merges {
        for merge in merges.children().filter(|n| n.has_tag_name((NS, "mergeCell"))) {
            let ((r, c), (er, ec)) = bounds(merge.attribute("ref").ok_or_else(|| invalid("missing merge reference"))?)?;
            if span.is_some() && row <= er && end.0 >= r && col <= ec && end.1 >= c {
                return Err(invalid("merge overlaps an existing merged range"));
            }
            if span.is_none() && (r, c) == (row, col) { selected = Some(merge); }
        }
    }
    if span.is_none() {
        let merge = selected.ok_or_else(|| invalid("cell is not the anchor of a merged range"))?;
        let parent = merges.unwrap();
        let count = parent.children().filter(|n| n.has_tag_name((NS, "mergeCell"))).count();
        let edits = if count == 1 { vec![xml::remove_element(&parent.range())] } else {
            vec![xml::remove_element(&merge.range()), xml::set_attribute(bytes, &parent.range(), "count", &(count - 1).to_string())?]
        };
        let result = xml::apply_checked(bytes, edits)?;
        return pkg.set_part(part, result);
    }
    for formula in root.descendants().filter(|n| n.has_tag_name((NS, "f")) && n.attribute("t").is_some()) {
        if let Some(reference) = formula.attribute("ref") {
            let ((r, c), (er, ec)) = bounds(reference)?;
            if row <= er && end.0 >= r && col <= ec && end.1 >= c {
                return Err(DltError::unsupported("merge intersects a shared or array formula"));
            }
        }
    }
    let mut cells = Vec::new();
    for cell in root.descendants().filter(|n| n.has_tag_name((NS, "c"))) {
        let addr = cell.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?;
        let (r, c) = coordinate(addr)?;
        if r >= row && r <= end.0 && c >= col && c <= end.1 && (r, c) != (row, col) {
            cells.push((addr.to_owned(), r, c));
        }
    }
    for (addr, r, c) in cells {
        let updated = set_cell(pkg, part, &addr, r, c, "")?;
        pkg.set_part(part, updated)?;
    }
    let bytes = pkg.part(part)?;
    let doc = document(bytes)?;
    let root = doc.root_element();
    let reference = format!("{}{}:{}{}", number_to_column(col).ok_or_else(|| invalid("invalid column"))?, row,
        number_to_column(end.1).ok_or_else(|| invalid("invalid column"))?, end.0);
    let fragment = format!(r#"<mergeCell xmlns="{NS}" ref="{reference}"/>"#);
    let edits = if let Some(parent) = child(root, "mergeCells") {
        let count = parent.children().filter(|n| n.has_tag_name((NS, "mergeCell"))).count();
        if count == 0 && xml::content_range(bytes, &parent.range())?.is_none() {
            let original = &bytes[parent.range()];
            let entry = xml::apply(original, vec![xml::set_attribute(original, &(0..original.len()), "count", "1")?])?;
            let edit = xml::insert_child(&entry, &(0..entry.len()), None, &fragment)?;
            vec![Splice { range: parent.range(), replacement: xml::apply_checked(&entry, vec![edit])? }]
        } else {
            vec![xml::insert_child(bytes, &parent.range(), None, &fragment)?, xml::set_attribute(bytes, &parent.range(), "count", &(count + 1).to_string())?]
        }
    } else {
        let before = root.children().filter(Node::is_element).find(|n| matches!(n.tag_name().name(),
            "phoneticPr" | "conditionalFormatting" | "dataValidations" | "hyperlinks" | "printOptions" | "pageMargins" | "pageSetup" | "headerFooter" | "rowBreaks" | "colBreaks" | "customProperties" | "cellWatches" | "ignoredErrors" | "smartTags" | "drawing" | "legacyDrawing" | "legacyDrawingHF" | "picture" | "oleObjects" | "controls" | "webPublishItems" | "tableParts" | "extLst")).map(|n| n.range().start);
        vec![xml::insert_child(bytes, &root.range(), before, &format!(r#"<mergeCells xmlns="{NS}" count="1">{fragment}</mergeCells>"#))?]
    };
    let updated = xml::apply_checked(bytes, edits)?;
    pkg.set_part(part, updated)
}

fn cell_value(input: &str) -> DltResult<(&'static str, String)> {
    if input.encode_utf16().count() > 32767 {
        return Err(invalid("cell exceeds 32767 characters"));
    }
    if let Some(formula) = input.strip_prefix('=') {
        if formula.trim().is_empty() || formula.encode_utf16().count() > 8192 {
            return Err(invalid("invalid formula length"));
        }
        return Ok(("n", format!(r#"<f xmlns="{NS}">{}</f>"#, xml::escape_text(&crate::xlfn::with_prefixes(formula))?)));
    }
    if input.is_empty() {
        return Ok(("n", String::new()));
    }
    let literal = input.strip_prefix('\'');
    if literal.is_none() {
        if input.eq_ignore_ascii_case("true") || input.eq_ignore_ascii_case("false") {
            return Ok(("b", format!(r#"<v xmlns="{NS}">{}</v>"#, u8::from(input.eq_ignore_ascii_case("true")))));
        }
        if let Ok(value) = input.parse::<f64>() {
            if value.is_finite() {
                return Ok(("n", format!(r#"<v xmlns="{NS}">{value}</v>"#)));
            }
        }
    }
    Ok((
        "inlineStr",
        format!(r#"<is xmlns="{NS}"><t xml:space="preserve">{}</t></is>"#, xml::escape_text(literal.unwrap_or(input))?),
    ))
}

pub(super) fn set_cell(pkg: &Package, part: &str, addr: &str, row: i32, col: i32, input: &str) -> DltResult<Vec<u8>> {
    let bytes = pkg.part(part)?;
    let sheet = document(bytes)?;
    let root = sheet.root_element();
    if child(root, "sheetProtection").is_some() && !crate::protect::cell_is_editable(pkg, part, addr)? {
        return Err(DltError::unsupported("the cell is locked on a protected worksheet; unprotect the sheet to change it"));
    }
    for n in root
        .descendants()
        .filter(|n| n.has_tag_name((NS, "mergeCell")) || (n.has_tag_name((NS, "f")) && n.attribute("t").is_some()))
    {
        if let Some(reference) = n.attribute("ref") {
            let ((r, c), (last_r, last_c)) = bounds(reference)?;
            if (r..=last_r).contains(&row)
                && (c..=last_c).contains(&col)
                && (n.has_tag_name((NS, "f")) || (row, col) != (r, c))
            {
                return Err(DltError::unsupported("cell belongs to a merged range or a shared or array formula"));
            }
        }
    }
    let data = child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let (ty, body) = cell_value(input)?;
    let new_cell = format!(r#"<c xmlns="{NS}" r="{addr}" t="{ty}">{body}</c>"#);
    let mut changes = Vec::new();
    let mut later_row = None;
    let mut found_row = None;
    for r in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let nr: i32 = r
            .attribute("r")
            .ok_or_else(|| invalid("implicit row references are not editable"))?
            .parse()
            .map_err(invalid)?;
        if nr == row {
            found_row = Some(r);
            break;
        }
        if nr > row {
            later_row = Some(r.range().start);
            break;
        }
    }
    if let Some(r) = found_row {
        let mut later = None;
        let mut current = None;
        for c in r.children().filter(Node::is_element) {
            if !c.has_tag_name((NS, "c")) {
                later = Some(c.range().start);
                break;
            }
            let reference = c.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?;
            let (_, nc) = coordinate(reference)?;
            if reference == addr {
                current = Some(c);
                break;
            }
            if nc > col {
                later = Some(c.range().start);
                break;
            }
        }
        if let Some(c) = current {
            if input.strip_prefix('=').is_some_and(|f| child(c, "f").is_some_and(|old| old.attribute("t").is_none() && old.text() == Some(crate::xlfn::with_prefixes(f).as_str()))) {
                return Ok(bytes.to_vec());
            }
            if c.attribute("cm").is_some()
                || c.attribute("vm").is_some()
                || c.children()
                    .filter(Node::is_element)
                    .any(|n| !(n.has_tag_name((NS, "v")) || n.has_tag_name((NS, "f")) || n.has_tag_name((NS, "is"))))
                || child(c, "f").is_some_and(|f| f.attributes().len() != 0)
                || child(c, "is").is_some_and(|n| child(n, "r").is_some())
            {
                return Err(DltError::unsupported("cell contains rich text, a special formula or metadata"));
            }
            if c.attribute("t") == Some("s") && pkg.has_part("xl/sharedStrings.xml") {
                let strings = document(pkg.part("xl/sharedStrings.xml")?)?;
                let index: usize = child(c, "v")
                    .and_then(|n| n.text())
                    .ok_or_else(|| invalid("missing string index"))?
                    .parse()
                    .map_err(invalid)?;
                if strings
                    .root_element()
                    .children()
                    .filter(|n| n.has_tag_name((NS, "si")))
                    .nth(index)
                    .is_some_and(|s| child(s, "r").is_some())
                {
                    return Err(DltError::unsupported(
                        "editing a rich-text cell would remove its character formatting",
                    ));
                }
            }
            // Replace only the cell content and type. Its style and other attributes stay on the opening tag.
            let original = &bytes[c.range()];
            let type_edit = if input.is_empty() {
                c.attributes().find(|a| a.name() == "t").map(|a| {
                    let range = a.range();
                    Splice { range: range.start - c.range().start..range.end - c.range().start, replacement: Vec::new() }
                })
            } else {
                Some(xml::set_attribute(original, &(0..original.len()), "t", ty)?)
            };
            let mut cell = xml::apply(original, type_edit.into_iter().collect())?;
            let span = 0..cell.len();
            let value = match xml::content_range(&cell, &span)? {
                Some(range) => Splice { range, replacement: body.into_bytes() },
                None => xml::insert_child(&cell, &span, None, &body)?,
            };
            cell = xml::apply(&cell, vec![value])?;
            changes.push(Splice { range: c.range(), replacement: cell });
        } else {
            if input.is_empty() { return Ok(bytes.to_vec()); }
            changes.push(xml::insert_child(bytes, &r.range(), later, &new_cell)?);
        }
    } else {
        if input.is_empty() { return Ok(bytes.to_vec()); }
        let new_row = format!(r#"<row xmlns="{NS}" r="{row}">{new_cell}</row>"#);
        changes.push(xml::insert_child(bytes, &data.range(), later_row, &new_row)?);
    }
    if let Some(dim) = child(root, "dimension") {
        let ((r, c), (end_r, end_c)) = bounds(dim.attribute("ref").ok_or_else(|| invalid("missing dimension"))?)?;
        let first = number_to_column(c.min(col)).ok_or_else(|| invalid("invalid dimension"))?;
        let last = number_to_column(end_c.max(col)).ok_or_else(|| invalid("invalid dimension"))?;
        if row < r || col < c || row > end_r || col > end_c {
            changes.push(xml::set_attribute(
                bytes,
                &dim.range(),
                "ref",
                &format!("{first}{}:{last}{}", r.min(row), end_r.max(row)),
            )?);
        }
    }
    xml::apply_checked(bytes, changes)
}

pub(super) fn append_sheet(pkg: &mut Package, name: &str) -> DltResult<String> {
    if name.eq_ignore_ascii_case("History") || name.trim().is_empty()
        || name.encode_utf16().count() > 31
        || name.contains([':', '\\', '/', '?', '*', '[', ']'])
        || name.starts_with('\'')
        || name.ends_with('\'')
    {
        return Err(invalid("invalid worksheet name"));
    }
    let bytes = pkg.part(BOOK)?;
    let book = document(bytes)?;
    if child(book.root_element(), "workbookProtection").is_some() {
        return Err(DltError::unsupported("workbook structure is protected"));
    }
    let tabs = child(book.root_element(), "sheets").ok_or_else(|| invalid("missing sheets"))?;
    let mut max_id = 0u32;
    for tab in tabs.children().filter(|n| n.has_tag_name((NS, "sheet"))) {
        if tab.attribute("name").is_some_and(|n| n.to_lowercase() == name.to_lowercase()) {
            return Err(invalid("worksheet name already exists"));
        }
        let id = tab.attribute("sheetId").ok_or_else(|| invalid("missing sheetId"))?.parse::<u32>().map_err(invalid)?;
        max_id = max_id.max(id);
    }
    let id = max_id.checked_add(1).ok_or_else(|| invalid("worksheet ID limit reached"))?;
    let rel_part = opc::rels_part_for(BOOK);
    let rels = opc::parse_rels(pkg.part(&rel_part)?)?;
    let mut n = 1u32;
    while rels.iter().any(|r| r.id == format!("rId{n}")) || pkg.has_part(&format!("xl/worksheets/sheet{n}.xml")) {
        n += 1;
    }
    let part = format!("xl/worksheets/sheet{n}.xml");
    let sheet = format!(
        r#"<sheet xmlns="{NS}" xmlns:r="{REL}" name="{}" sheetId="{id}" r:id="rId{n}"/>"#,
        xml::escape_attr(name)?
    );
    let edit = xml::insert_child(bytes, &tabs.range(), None, &sheet)?;
    pkg.set_part(BOOK, xml::apply_checked(bytes, vec![edit])?)?;
    for (path, fragment) in [
        (
            rel_part.as_str(),
            format!(
                r#"<Relationship xmlns="http://schemas.openxmlformats.org/package/2006/relationships" Id="rId{n}" Type="{REL}/worksheet" Target="worksheets/sheet{n}.xml"/>"#
            ),
        ),
        (
            "[Content_Types].xml",
            format!(
                r#"<Override xmlns="http://schemas.openxmlformats.org/package/2006/content-types" PartName="/{part}" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
            ),
        ),
    ] {
        let bytes = pkg.part(path)?;
        let root = document(bytes)?.root_element().range();
        let edit = xml::insert_child(bytes, &root, None, &fragment)?;
        pkg.set_part(path, xml::apply_checked(bytes, vec![edit])?)?;
    }
    pkg.set_part(&part, format!(r#"<worksheet xmlns="{NS}"><sheetData/></worksheet>"#).into_bytes())?;
    Ok(part)
}

/// An embedded Excel table stores its column name separately from the header cell.
pub(super) fn rename_chart_header(pkg: &mut Package, sheet: &str, row: i32, column: i32, text: &str) -> DltResult<()> {
    let rel_part = opc::rels_part_for(sheet);
    if !pkg.has_part(&rel_part) {
        return Ok(());
    }
    let rels = opc::parse_rels(pkg.part(&rel_part)?)?;
    for rel in rels.iter().filter(|r| r.rel_type == format!("{REL}/table") && !r.external) {
        let path = opc::resolve_target(sheet, &rel.target)?;
        let bytes = pkg.part(&path)?;
        let d = document(bytes)?;
        let root = d.root_element();
        let Some(reference) = root.attribute("ref") else { continue };
        // PptxGenJS 4.0.1 leaves a trailing apostrophe in the embedded table's ref.
        let reference = reference.strip_suffix('\'').unwrap_or(reference).replace('$', "");
        let ((r, c), (_, last)) = bounds(&reference)?;
        if row != r || !(c..=last).contains(&column) || root.attribute("headerRowCount") == Some("0") {
            continue;
        }
        let columns = child(root, "tableColumns").ok_or_else(|| invalid("missing table columns"))?;
        let list = columns.children().filter(|n| n.has_tag_name((NS, "tableColumn"))).collect::<Vec<_>>();
        let i = (column - c) as usize;
        let col = list.get(i).ok_or_else(|| invalid("table width and header count differ"))?;
        if col.attribute("name") == Some(text) {
            continue;
        }
        if text.trim().is_empty()
            || text.encode_utf16().count() > 255
            || list
                .iter()
                .enumerate()
                .any(|(j, n)| i != j && n.attribute("name").is_some_and(|v| v.eq_ignore_ascii_case(text)))
        {
            return Err(invalid("Excel table headers must be nonempty, unique and at most 255 characters"));
        }
        // A structured reference follows its column name. Leave its original workbook intact until it can be renamed together.
        if let Some(name) = col.attribute("name") {
            let token = format!("[{name}]").to_lowercase();
            for part in pkg
                .names()
                .iter()
                .filter(|p| p.starts_with("xl/worksheets/") || p.starts_with("xl/tables/") || p.as_str() == BOOK)
                .filter(|p| p.ends_with(".xml"))
            {
                if document(pkg.part(part)?)?
                    .descendants()
                    .filter(|n| {
                        matches!(
                            n.tag_name().name(),
                            "f" | "definedName" | "calculatedColumnFormula" | "totalsRowFormula"
                        )
                    })
                    .any(|n| n.text().is_some_and(|t| t.to_lowercase().contains(&token)))
                {
                    return Err(invalid("a structured formula refers to this table column name"));
                }
            }
        }
        let edit = xml::set_attribute(bytes, &col.range(), "name", text)?;
        pkg.set_part(&path, xml::apply_checked(bytes, vec![edit])?)?;
    }
    Ok(())
}

/// Writes the model's results into the cached `<v>` of the formula cells. In manual mode nothing else is written: the
/// formulas keep their cached results (`fullCalcOnLoad` is not set either).
pub(super) fn refresh_calculation(pkg: &mut Package, parts: &[String], model: &Model) -> DltResult<()> {
    if calc::mode(pkg)? == WorkbookCalcMode::Manual {
        return refresh_calculation_in(pkg, parts, model, Some(&BTreeSet::new()), false);
    }
    refresh_calculation_in(pkg, parts, model, None, true)
}

/// [`refresh_calculation`] for the formula cells in `only` (`None`: all of them). `full_calc_on_load` marks the workbook
/// for a full recalculation when Excel opens it.
pub(super) fn refresh_calculation_in(pkg: &mut Package, parts: &[String], model: &Model, only: Option<&BTreeSet<calc::Key>>, full_calc_on_load: bool) -> DltResult<()> {
    let book = document(pkg.part(BOOK)?)?;
    let unsupported_names: Vec<String> = book.descendants().filter(|n| n.has_tag_name((NS, "definedName")))
        .filter_map(|n| n.attribute("name").filter(|name| !ironcalc::base::expressions::utils::is_valid_a1_identifier(name) || unsupported_reference(n.text().unwrap_or(""))))
        .map(|name| name.to_lowercase()).collect();
    for (s, part) in parts.iter().enumerate() {
        let bytes = pkg.part(part)?;
        let doc = document(bytes)?;
        if part_kind(pkg, part)? != "worksheet" { continue; }
        let mut edits = Vec::new();
        for cell in doc
            .descendants()
            .filter(|c| c.has_tag_name((NS, "c")) && child(*c, "f").is_some_and(|f| f.attribute("t").is_none()))
        {
            let (r, c) = coordinate(cell.attribute("r").ok_or_else(|| invalid("missing formula address"))?)?;
            if only.is_some_and(|only| !only.contains(&(s, r, c))) {
                continue;
            }
            let formula = child(cell, "f").and_then(|f| f.text()).unwrap_or("");
            if unsupported_reference(formula) || unsupported_name(formula, &unsupported_names) { continue; }
            if model.workbook.worksheet(s as u32).map_err(invalid)?.cell(r, c).is_some_and(|cell| matches!(cell.as_ref(), Cell::CellFormula { v: FormulaValue::Unevaluated, .. } | Cell::ArrayFormula { v: FormulaValue::Unevaluated, .. })) { continue; }
            let (ty, value) = match model.get_cell_value_by_index(s as u32, r, c).map_err(invalid)? {
                CellValue::Number(v) => ("n", v.to_string()),
                CellValue::Boolean(v) => ("b", u8::from(v).to_string()),
                CellValue::String(v)
                    if model.get_cell_type(s as u32, r, c).map_err(invalid)? == CellType::ErrorValue =>
                {
                    // An unsupported function may have a valid cached result from the source application.
                    if v == "#NAME?" || !excel_error(&v) {
                        continue;
                    }
                    ("e", v)
                }
                CellValue::String(v) => ("str", v),
                CellValue::None => continue,
            };
            if cell.attribute("t").unwrap_or("n") != ty {
                edits.push(xml::set_attribute(bytes, &cell.range(), "t", ty)?);
            }
            if let Some(v) = child(cell, "v") {
                if v.text().unwrap_or("") != value {
                    edits.push(xml::set_text(bytes, &v.range(), &value)?);
                }
            } else {
                let after = child(cell, "f").unwrap().range().end;
                edits.push(xml::insert_at(after, &format!(r#"<v xmlns="{NS}">{}</v>"#, xml::escape_text(&value)?)));
            }
        }
        if !edits.is_empty() {
            pkg.set_part(part, xml::apply_checked(bytes, edits)?)?;
        }
    }
    let bytes = pkg.part(BOOK)?;
    let book = document(bytes)?;
    let root = book.root_element();
    let marks = if !full_calc_on_load {
        Vec::new()
    } else if let Some(calc) = child(root, "calcPr") {
        vec![xml::set_attribute(bytes, &calc.range(), "fullCalcOnLoad", "1")?]
    } else {
        let after_calc = [
            "oleSize",
            "customWorkbookViews",
            "pivotCaches",
            "smartTagPr",
            "smartTagTypes",
            "webPublishing",
            "fileRecoveryPr",
            "webPublishObjects",
            "extLst",
        ];
        let before = root
            .children()
            .find(|n| n.is_element() && after_calc.contains(&n.tag_name().name()))
            .map(|n| n.range().start);
        vec![xml::insert_child(bytes, &root.range(), before, &format!(r#"<calcPr xmlns="{NS}" fullCalcOnLoad="1"/>"#))?]
    };
    pkg.set_part(BOOK, xml::apply_checked(bytes, marks)?)?;
    let rel_part = opc::rels_part_for(BOOK);
    let rels = document(pkg.part(&rel_part)?)?;
    let chain = rels.root_element().children().find(|n| n.attribute("Type").is_some_and(|t| t.ends_with("/calcChain")));
    if let Some(chain) = chain {
        let path =
            opc::resolve_target(BOOK, chain.attribute("Target").ok_or_else(|| invalid("missing calculation chain"))?)?;
        if !document(pkg.part(&path)?)?.root_element().has_tag_name((NS, "calcChain")) {
            return Err(invalid("calculation-chain relationship points to an unexpected part"));
        }
        let changes = vec![xml::remove_element(&chain.range())];
        pkg.set_part(&rel_part, xml::apply_checked(pkg.part(&rel_part)?, changes)?)?;
        let types_part = "[Content_Types].xml";
        let bytes = pkg.part(types_part)?;
        let types = document(bytes)?;
        let part_name = format!("/{path}");
        let edits = types
            .root_element()
            .children()
            .filter(|n| n.attribute("PartName") == Some(&part_name))
            .map(|n| xml::remove_element(&n.range()))
            .collect();
        pkg.set_part(types_part, xml::apply_checked(bytes, edits)?)?;
        pkg.remove_part(&path)?;
    }
    Ok(())
}

fn excel_error(value: &str) -> bool {
    matches!(value, "#NULL!" | "#DIV/0!" | "#VALUE!" | "#REF!" | "#NAME?" | "#NUM!" | "#N/A" | "#GETTING_DATA" | "#SPILL!" | "#CALC!" | "#FIELD!" | "#BLOCKED!" | "#CONNECT!" | "#BUSY!" | "#UNKNOWN!")
}

fn unsupported_name(formula: &str, names: &[String]) -> bool {
    let mut quoted = false;
    let mut word = String::new();
    for ch in formula.chars().chain(std::iter::once(' ')) {
        if ch == '"' { quoted = !quoted; }
        if !quoted && (ch.is_alphanumeric() || ch == '_' || ch == '.') {
            word.push(ch);
        } else {
            if !word.is_empty() && names.contains(&word.to_lowercase()) { return true; }
            word.clear();
        }
    }
    false
}

fn unsupported_reference(formula: &str) -> bool {
    let mut quoted = false;
    let mut sheet_quoted = false;
    let mut token = String::new();
    for ch in formula.chars() {
        if ch == '"' { quoted = !quoted; continue; }
        if quoted { continue; }
        if ch == '\'' { sheet_quoted = !sheet_quoted; }
        if ch == '[' { return true; }
        if ch == '!' && token.contains(':') { return true; }
        if ch == '(' && !sheet_quoted {
            let name = token.rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).next().unwrap_or("");
            if !name.is_empty() && ironcalc::base::language::get_default_language().functions.lookup(name).is_none() && !crate::special::handles(name) { return true; }
        }
        if !sheet_quoted && matches!(ch, '(' | ')' | ',' | ';' | '+' | '-' | '*' | '/' | '^' | '=' | '<' | '>' | '&' | ' ') { token.clear(); } else { token.push(ch); }
    }
    false
}
