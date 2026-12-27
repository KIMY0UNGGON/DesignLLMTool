use super::*;
use designllm_package::xml::{self, Splice};
use ironcalc::base::{cell::CellValue, expressions::utils::column_to_number, types::{ArrayKind, Cell, CellType, FormulaValue}};
use roxmltree::{Document, Node};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const BOOK: &str = "xl/workbook.xml";
const XLSM_MAIN: &str = "application/vnd.ms-excel.sheet.macroEnabled.main+xml";

const STRICT_NS: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";
const STRICT_REL: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";

pub(super) fn is_strict(pkg: &Package) -> DltResult<bool> {
    Ok(document(pkg.part(BOOK)?)?.root_element().has_tag_name((STRICT_NS, "workbook")))
}

/// Convert only namespace declarations and relationship types, never cell data or external targets.
pub(super) fn namespaces(pkg: &mut Package, to_strict: bool) -> DltResult<()> {
    let pairs = if to_strict { [(NS, STRICT_NS), (REL, STRICT_REL)] } else { [(STRICT_NS, NS), (STRICT_REL, REL)] };
    for part in pkg.names().into_iter().filter(|p| p.ends_with(".rels") || (p.starts_with("xl/") && p.ends_with(".xml"))) {
        let bytes = pkg.part(&part)?;
        let text = std::str::from_utf8(bytes).map_err(invalid)?;
        if !pairs.iter().any(|(from, _)| text.contains(from)) { continue; }
        let doc = document(bytes)?;
        let mut edits = Vec::new();
        for node in doc.descendants().filter(Node::is_element) {
            if part.ends_with(".rels") && node.has_tag_name(("http://schemas.openxmlformats.org/package/2006/relationships", "Relationship")) {
                let (from, to) = pairs[1];
                if let Some(suffix) = node.attribute("Type").and_then(|ty| ty.strip_prefix(from)).filter(|s| s.starts_with('/')) {
                    edits.push(xml::set_attribute(bytes, &node.range(), "Type", &format!("{to}{suffix}"))?);
                }
            }
            for ns in node.namespaces() {
                let Some((_, to)) = pairs.iter().find(|(from, _)| *from == ns.uri()) else { continue };
                let name = ns.name().map_or_else(|| "xmlns".to_owned(), |prefix| format!("xmlns:{prefix}"));
                if let Some(range) = xml::attr_value_range(bytes, node.range().start, &name)? {
                    edits.push(xml::replace_element(&range, to));
                }
            }
        }
        if !edits.is_empty() { pkg.set_part(&part, xml::apply_checked(bytes, edits)?)?; }
    }
    Ok(())
}

/// Excel omits legacy VBA module slots from Worksheets. Keep the native workbook, including its sheet indexes, intact.
pub(super) fn prepare_view(pkg: &mut Package) -> DltResult<bool> {
    let strict = is_strict(pkg)?;
    if strict { namespaces(pkg, false)?; }
    if kind(pkg)? != ArtifactKind::Xlsm || !pkg.has_part("xl/vbaProject.bin") { return Ok(strict); }
    let bytes = pkg.part(BOOK)?;
    let doc = document(bytes)?;
    let tabs = child(doc.root_element(), "sheets").ok_or_else(|| invalid("missing sheets"))?;
    let mut omitted = Vec::new();
    let mut edits = Vec::new();
    for (index, tab) in tabs.children().filter(|n| n.has_tag_name((NS, "sheet"))).enumerate() {
        if tab.attribute("state") == Some("veryHidden") && tab.attribute((REL, "id")) == Some("") {
            edits.push(xml::remove_element(&tab.range()));
            omitted.push(index);
        }
    }
    if omitted.is_empty() { return Ok(strict); }
    for name in doc.descendants().filter(|n| n.has_tag_name((NS, "definedName"))) {
        let Some(index) = name.attribute("localSheetId") else { continue };
        let index = index.parse::<usize>().map_err(invalid)?;
        match omitted.binary_search(&index) {
            Ok(_) => edits.push(xml::remove_element(&name.range())),
            Err(count) if count > 0 => edits.push(xml::set_attribute(bytes, &name.range(), "localSheetId", &(index - count).to_string())?),
            _ => {}
        }
    }
    pkg.set_part(BOOK, xml::apply_checked(bytes, edits)?)?;
    Ok(true)
}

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

/// Negative fast path only. A qualified formula element contains `:f` even with an arbitrary prefix.
pub(super) fn may_have_formulas(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).map_or(true, |text| text.contains("<f") || text.contains(":f"))
}

pub(super) fn child<'a>(node: Node<'a, 'a>, tag: &str) -> Option<Node<'a, 'a>> {
    node.children().find(|n| n.has_tag_name((NS, tag)))
}

fn xstring_code(text: &str) -> Option<u32> {
    let hex = text.strip_prefix("_x")?.get(..4)?;
    if text.as_bytes().get(6) != Some(&b'_') || !hex.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    u32::from_str_radix(hex, 16).ok()
}

pub(super) fn decode_xstring(mut text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    while let Some(index) = text.find("_x") {
        out.push_str(&text[..index]);
        text = &text[index..];
        if let Some(unit) = xstring_code(text) {
            if let Some(ch) = char::from_u32(unit) {
                out.push(ch);
            } else {
                // A lone surrogate is shown as its full token, including the closing underscore.
                out.push_str(&text[..7]);
            }
            text = &text[7..];
        } else {
            out.push_str("_x");
            text = &text[2..];
        }
    }
    out + text
}

/// Escape a literal token's leading underscore before XML escaping. Never rescan generated escapes.
pub(super) fn encode_xstring(text: &str) -> String {
    encode_cache_text(text, &[])
}

/// Preserve token-shaped text inside literal arguments, never in a reference or a function name.
pub(super) fn formula_literals(formula: &str, encode: bool) -> Option<String> {
    if !formula.contains("_x") || !formula.contains('"') || !calc::text_function(formula) { return None; }
    let (_, args) = refshift::simple_args(formula)?;
    let mut result = String::new();
    let mut rest = formula;
    for arg in args {
        if !arg.starts_with('"') || !arg.ends_with('"') || !arg.contains("_x") { continue; }
        let (before, after) = rest.split_once(arg)?;
        result.push_str(before);
        if encode {
            result.push_str(&encode_xstring(arg));
        } else {
            result.push_str(&arg.replace("_x005F_", "_"));
        }
        rest = after;
    }
    if result.is_empty() { return None; }
    result.push_str(rest);
    (result != formula).then_some(result)
}

pub(super) fn encode_cache_text(text: &str, surrogates: &[usize]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut raw_until = 0;
    for (index, ch) in text.char_indices() {
        if ch == '_' && index >= raw_until && xstring_code(&text[index..]).is_some() {
            if surrogates.contains(&index) {
                // A generated token's closing underscore cannot start a literal escape.
                raw_until = index + 7;
                out.push('_');
            } else {
                out.push_str("_x005F_");
            }
        } else if !xml::is_xml_char(ch) {
            out.push_str(&format!("_x{:04X}_", ch as u32));
        } else {
            out.push(ch);
        }
    }
    out
}

/// The text of a string item (a shared string `si`, or the `is` of an inline-string cell): its `t`, or the `t` of each
/// rich-text run `r`. The phonetic guide runs (`rPh`) are not part of the cell text.
pub(super) fn string_item_text(item: Node<'_, '_>) -> String {
    item.children()
        .filter_map(|n| if n.has_tag_name((NS, "r")) { child(n, "t") } else { n.has_tag_name((NS, "t")).then_some(n) })
        .filter_map(|t| t.text())
        .map(decode_xstring)
        .collect()
}

/// Days to add to a date serial of this workbook to get the serial of the same day in the 1900 date system: 1462 when
/// the workbook uses the 1904 date system (`workbookPr date1904`), else 0.
pub(super) fn date_system_offset(pkg: &Package) -> DltResult<f64> {
    let doc = document(pkg.part(BOOK)?)?;
    let date1904 = child(doc.root_element(), "workbookPr").and_then(|n| n.attribute("date1904")).is_some_and(|v| matches!(v, "1" | "true"));
    Ok(if date1904 { 1462.0 } else { 0.0 })
}

#[cfg(test)]
thread_local! {
    pub(super) static SHARED_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One index per read operation. Only worksheets referencing shared strings need the XML.
#[derive(Default)]
pub(super) struct SharedStrings(std::cell::OnceCell<DltResult<Vec<String>>>);

impl SharedStrings {
    pub(super) fn get(&self, pkg: &Package, index: usize) -> DltResult<String> {
        const SHARED: &str = "xl/sharedStrings.xml";
        if !pkg.has_part(SHARED) { return Ok(String::new()); }
        let strings = self.0.get_or_init(|| {
            #[cfg(test)]
            SHARED_PARSES.set(SHARED_PARSES.get() + 1);
            let doc = document(pkg.part(SHARED)?)?;
            Ok(doc.root_element().children().filter(|n| n.has_tag_name((NS, "si"))).map(string_item_text).collect())
        }).as_ref().map_err(Clone::clone)?;
        strings.get(index).cloned().ok_or_else(|| invalid("shared string index out of range"))
    }
}

/// DrawingML chart workbooks often omit the optional style collections. IronCalc needs them for its calculation model.
/// Reports changes to the copy, use of AGGREGATE or DOLLAR, and presence of array formulas.
pub(super) fn calculation_copy(pkg: &mut Package) -> DltResult<(bool, bool, bool)> {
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
    let mut array_formulas = false;
    let book = pkg.part(BOOK)?;
    special_functions |= [b"AGGREGATE(".as_slice(), b"DOLLAR(".as_slice()].iter().any(|needle| book.windows(needle.len()).any(|text| text.eq_ignore_ascii_case(needle)));
    for part in parts(pkg)? {
        for table in table_create::sheet_tables(pkg, &part)? {
            let bytes = pkg.part(&table)?;
            let doc = document(bytes)?;
            let root = doc.root_element();
            if root.has_tag_name((NS, "table")) && root.attribute("name").is_none() {
                if let Some(name) = root.attribute("displayName").filter(|s| !s.trim().is_empty()) {
                    let edit = xml::set_attribute(bytes, &root.range(), "name", name)?;
                    pkg.set_part(&table, xml::apply_checked(bytes, vec![edit])?)?;
                    replaced = true;
                }
            }
        }
        let text = String::from_utf8_lossy(pkg.part(&part)?).to_ascii_uppercase();
        special_functions |= text.contains("AGGREGATE(") || text.contains("DOLLAR(");
        array_formulas |= text.contains("ARRAY");
        // IronCalc decodes shared strings and str values, but takes inline strings verbatim.
        if text.contains("_X") && text.contains("INLINESTR") {
            let bytes = pkg.part(&part)?;
            let doc = document(bytes)?;
            let mut edits = Vec::new();
            for cell in doc.descendants().filter(|n| n.has_tag_name((NS, "c")) && n.attribute("t") == Some("inlineStr")) {
                let Some(item) = child(cell, "is") else { continue };
                if !item.descendants().any(|t| t.is_text() && t.text().is_some_and(|v| v.contains("_x"))) { continue; }
                let value = xml::escape_text(&encode_xstring(&string_item_text(item)))?;
                edits.push(xml::set_attribute(bytes, &cell.range(), "t", "str")?);
                edits.push(Splice { range: item.range(), replacement: format!(r#"<v xmlns="{NS}" xml:space="preserve">{value}</v>"#).into_bytes() });
            }
            if !edits.is_empty() {
                pkg.set_part(&part, xml::apply_checked(bytes, edits)?)?;
                replaced = true;
            }
        }
        // Strict workbooks may use an ISO date instead of a serial. Only the calculation copy needs a number.
        if text.contains("T=\"D\"") || text.contains("T='D'") {
            let bytes = pkg.part(&part)?;
            let doc = document(bytes)?;
            let offset = date_system_offset(pkg)?;
            let mut edits = Vec::new();
            for cell in doc.descendants().filter(|n| n.has_tag_name((NS, "c")) && n.attribute("t") == Some("d")) {
                let Some(v) = child(cell, "v") else { continue };
                let Some(serial) = v.text().and_then(validation_check::date_serial) else { continue };
                let serial = serial - offset - if serial <= 60.0 { 1.0 } else { 0.0 };
                edits.push(xml::set_attribute(bytes, &cell.range(), "t", "n")?);
                edits.push(xml::set_text(bytes, &v.range(), &serial.to_string())?);
            }
            if !edits.is_empty() {
                pkg.set_part(&part, xml::apply_checked(bytes, edits)?)?;
                replaced = true;
            }
        }
        let rel_part = opc::rels_part_for(&part);
        if pkg.has_part(&rel_part) {
            let mut sheet_rels = opc::parse_rels(pkg.part(&rel_part)?)?;
            let count = sheet_rels.len();
            sheet_rels.retain(|rel| rel.rel_type != crate::notes::COMMENTS);
            if sheet_rels.len() != count {
                pkg.set_part(&rel_part, opc::rels_to_xml(&sheet_rels))?;
                replaced = true;
            }
        }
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
    if xml.is_empty() { return Ok((replaced, special_functions, array_formulas)); }
    let edit = xml::insert_child(styles, &root.range(), None, &xml)?;
    let updated = xml::apply_checked(styles, vec![edit])?;
    pkg.set_part(part, updated)?;
    Ok((true, special_functions, array_formulas))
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
    if (row > view_row || column > view_column) && (pane.0 < row || pane.1 < column || pane.0 >= 1_048_576 || pane.1 >= 16_384) {
        return Err(invalid("scrolling pane must start at or after the split"));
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
    edit_dimensions_inner(pkg, part, edit, false)
}

/// The structural insertion path has already checked its row or column permission.
pub(super) fn edit_dimensions_for_insert(pkg: &mut Package, part: &str, edit: &OfficeEdit) -> DltResult<()> {
    edit_dimensions_inner(pkg, part, edit, true)
}

/// Inherits the protection and format of a row or column into an empty inserted band.
pub(super) fn style_for_insert(pkg: &mut Package, part: &str, row: Option<u32>, column: Option<u32>, style: usize) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let doc = document(&bytes)?;
    let root = doc.root_element();
    let data = child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let target = |node: roxmltree::Node<'_, '_>| -> DltResult<bool> {
        let address = node.attribute("r").ok_or_else(|| invalid("missing cell address"))?;
        let (r, c) = coordinate(address)?;
        Ok(row.is_some_and(|value| value as i32 == r) || column.is_some_and(|value| value as i32 == c))
    };
    for cell in data.children().filter(|n| n.has_tag_name((NS, "row"))).flat_map(|r| r.children().filter(|n| n.has_tag_name((NS, "c")))) {
        if target(cell)? && cell.children().any(|n| n.is_element() && matches!(n.tag_name().name(), "v" | "f" | "is")) {
            return Err(invalid("inserted formatting would overwrite an existing cell"));
        }
    }
    let splice = if let Some(index) = row {
        let mut next = None;
        let mut found = None;
        for node in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
            let number: u32 = node.attribute("r").ok_or_else(|| invalid("missing row number"))?.parse().map_err(invalid)?;
            if number == index { found = Some(node); break; }
            if number > index { next = Some(node.range().start); break; }
        }
        if let Some(node) = found {
            let original = &bytes[node.range()];
            let edits = vec![xml::set_attribute(original, &(0..original.len()), "s", &style.to_string())?, xml::set_attribute(original, &(0..original.len()), "customFormat", "1")?];
            Splice { range: node.range(), replacement: xml::apply_checked(original, edits)? }
        } else {
            xml::insert_child(&bytes, &data.range(), next, &format!(r#"<row xmlns="{NS}" r="{index}" s="{style}" customFormat="1"/>"#))?
        }
    } else if let Some(index) = column {
        if let Some(cols) = child(root, "cols") {
            let mut next = None;
            let mut found = None;
            for node in cols.children().filter(|n| n.has_tag_name((NS, "col"))) {
                let min: u32 = node.attribute("min").ok_or_else(|| invalid("missing column min"))?.parse().map_err(invalid)?;
                let max: u32 = node.attribute("max").ok_or_else(|| invalid("missing column max"))?.parse().map_err(invalid)?;
                if min <= index && index <= max { found = Some((node, min, max)); break; }
                if min > index { next = Some(node.range().start); break; }
            }
            if let Some((node, min, max)) = found {
                let original = &bytes[node.range()];
                let copy = |first: u32, last: u32, change: bool| -> DltResult<Vec<u8>> {
                    let mut work = original.to_vec();
                    for (name, value) in [("min", first.to_string()), ("max", last.to_string())].into_iter().chain(change.then_some(("style", style.to_string()))) {
                        let edit = xml::set_attribute(&work, &(0..work.len()), name, &value)?;
                        work = xml::apply(&work, vec![edit])?;
                    }
                    Ok(work)
                };
                let mut replacement = Vec::new();
                if min < index { replacement.extend(copy(min, index - 1, false)?); }
                replacement.extend(copy(index, index, true)?);
                if index < max { replacement.extend(copy(index + 1, max, false)?); }
                Splice { range: node.range(), replacement }
            } else {
                xml::insert_child(&bytes, &cols.range(), next, &format!(r#"<col xmlns="{NS}" min="{index}" max="{index}" style="{style}"/>"#))?
            }
        } else {
            xml::insert_child(&bytes, &root.range(), Some(data.range().start), &format!(r#"<cols xmlns="{NS}"><col min="{index}" max="{index}" style="{style}"/></cols>"#))?
        }
    } else { return Err(invalid("missing inserted row or column")); };
    pkg.set_part(part, xml::apply_checked(&bytes, vec![splice])?)
}

fn edit_dimensions_inner(pkg: &mut Package, part: &str, edit: &OfficeEdit, inserted: bool) -> DltResult<()> {
    let bytes = pkg.part(part)?;
    let doc = document(bytes)?;
    let root = doc.root_element();
    let allowance = match edit { OfficeEdit::RowHeight { .. } => "formatRows", OfficeEdit::ColumnWidth { .. } => "formatColumns", _ => return Err(DltError::unsupported("unsupported worksheet edit")) };
    if !inserted && !crate::protect::allows(root, allowance) { return Err(DltError::unsupported("worksheet is protected")); }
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
        OfficeEdit::Split { row, column, .. } => (*row, *column, None),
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

fn cell_value(input: &str, literal: bool) -> DltResult<(&'static str, String)> {
    if input.encode_utf16().count() > 32767 {
        return Err(invalid("cell exceeds 32767 characters"));
    }
    if input.is_empty() {
        return Ok(("n", String::new()));
    }
    let quoted = if literal { Some(input) } else { input.strip_prefix('\'') };
    if quoted.is_none() {
        if let Some(formula) = input.strip_prefix('=') {
            if formula.trim().is_empty() || formula.encode_utf16().count() > 8192 {
                return Err(invalid("invalid formula length"));
            }
            let escaped = formula_literals(formula, true);
            return Ok(("n", format!(r#"<f xmlns="{NS}">{}</f>"#, xml::escape_text(&crate::xlfn::with_prefixes(escaped.as_deref().unwrap_or(formula)))?)));
        }
        if input.starts_with('#') {
            let error = input.to_ascii_uppercase();
            if matches!(error.as_str(), "#NULL!" | "#DIV/0!" | "#VALUE!" | "#REF!" | "#NAME?" | "#NUM!" | "#N/A") {
                return Ok(("e", format!(r#"<v xmlns="{NS}">{error}</v>"#)));
            }
        }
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
        format!(r#"<is xmlns="{NS}"><t xml:space="preserve">{}</t></is>"#, xml::escape_text(&encode_xstring(quoted.unwrap_or(input)))?),
    ))
}

pub(super) struct UserInput {
    pub text: String,
    pub literal: bool,
    pub number_format: Option<String>,
}

fn fraction(text: &str, numeric: bool) -> Option<(f64, &'static str)> {
    let (left, denominator) = text.split_once('/')?;
    let (whole, numerator) = match left.split_once(' ') {
        Some((whole, numerator)) => (whole, numerator.trim_start()),
        None if numeric => ("0", left),
        _ => return None,
    };
    let den = denominator.parse::<u32>().ok()?;
    if den == 0 { return None; }
    let value = whole.parse::<u64>().ok()? as f64 + f64::from(numerator.parse::<u32>().ok()?) / f64::from(den);
    Some((value, if denominator.len() == 1 { "# ?/?" } else { "# ??/??" }))
}

fn entry_time(text: &str) -> Option<(f64, &'static str)> {
    let (clock, pm) = match text.rsplit_once(' ') {
        Some((clock, suffix)) if suffix.eq_ignore_ascii_case("PM") => (clock, Some(true)),
        Some((clock, suffix)) if suffix.eq_ignore_ascii_case("AM") => (clock, Some(false)),
        _ if text.contains(':') => (text, None),
        _ => return None,
    };
    let mut fields = clock.split(':');
    let mut hour = fields.next()?.parse::<u32>().ok()?;
    let minute = fields.next().unwrap_or("0").parse::<u32>().ok()?;
    let seconds = fields.next();
    let second = seconds.unwrap_or("0").parse::<u32>().ok()?;
    if fields.next().is_some() || hour > 9999 || minute >= 60 || second >= 60 { return None; }
    let format = if let Some(pm) = pm {
        if hour > 12 { return None; }
        hour = hour % 12 + 12 * u32::from(pm);
        if seconds.is_some() { "h:mm:ss AM/PM" } else { "h:mm AM/PM" }
    } else if hour >= 24 { "[h]:mm:ss" } else if seconds.is_some() { "h:mm:ss" } else { "h:mm" };
    Some((f64::from(hour * 3600 + minute * 60 + second) / 86400.0, format))
}

fn entry_day(text: &str, year: i32) -> Option<(f64, &'static str)> {
    use text_values::{entry_date, Stored, DATE_TIME, MONTH_YEAR};
    if let Some((date, time)) = text.split_once(' ') {
        if let (Some((day, _)), Some((time, _))) = (entry_day(date, year), entry_time(time)) {
            return Some((day + time, DATE_TIME));
        }
    }
    if matches!(text, "1900-2-29" | "1900-02-29" | "1900/2/29" | "1900/02/29" | "2/29/1900" | "02/29/1900") {
        return Some((60.0, text_values::DATE));
    }
    if let Some(Stored::Date { serial, format }) = entry_date(text, year) { return Some((serial, format)); }
    let (a, b) = text.split_once([' ', '-', '/'])?;
    let (name, number) = if a.starts_with(|c: char| c.is_ascii_alphabetic()) { (a, b) } else { (b, a) };
    let (name, year_suffix) = name.split_once([' ', '-', '/']).map_or((name, None), |(name, y)| (name, Some(y)));
    let months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let month = months.iter().position(|m| m.eq_ignore_ascii_case(name) || m[..3].eq_ignore_ascii_case(name))? + 1;
    if let Some((day, y)) = year_suffix.map(|y| (number, y)).or_else(|| number.split_once(", ")) {
        let Stored::Date { serial, .. } = entry_date(&format!("{month}/{day}/{y}"), year)? else { return None };
        return Some((serial, "d-mmm-yy"));
    }
    let Stored::Date { serial, format } = entry_date(&format!("{month}/{number}"), year)? else { return None };
    Some((serial, if format == MONTH_YEAR { MONTH_YEAR } else { "d-mmm" }))
}

/// Return a value and the Excel built-in format code used to infer its style.
fn entry_number(text: &str) -> Option<(f64, &'static str)> {
    let accounting = text.strip_prefix('(').and_then(|s| s.strip_suffix(')'));
    let text = accounting.unwrap_or(text);
    let (text, negative) = match text.strip_prefix('-') {
        Some(v) if accounting.is_none() => (v, true),
        _ => (text, accounting.is_some()),
    };
    let currency = text.strip_prefix('$');
    let percent = text.strip_suffix('%');
    let text = currency.or(percent).unwrap_or(text);
    let integer = text.split_once('.').map_or(text, |(i, _)| i);
    let grouped = integer.contains(',');
    if grouped {
        let mut groups = integer.trim_start_matches('+').split(',');
        let first = groups.next()?;
        if !(1..=3).contains(&first.len()) || !first.bytes().all(|c| c.is_ascii_digit())
            || !groups.all(|s| s.len() == 3 && s.bytes().all(|c| c.is_ascii_digit())) { return None; }
    }
    if text[integer.len()..].contains(',') { return None; }
    let mut value = text.replace(',', "").parse::<f64>().ok()?;
    if !value.is_finite() || (value < 0.0 && (negative || currency.is_none())) { return None; }
    if negative { value = -value; }
    let decimals = text.contains('.');
    let code = if currency.is_some() {
        if builtin_formats::korean() {
            builtin_formats::builtin_code(if decimals { 8 } else { 6 })?
        } else if decimals { "$#,##0.00" } else { "$#,##0" }
    } else if percent.is_some() {
        value /= 100.0;
        if decimals { "0.00%" } else { "0%" }
    } else if text.contains(['e', 'E']) { text_values::SCIENTIFIC }
    else if grouped { if decimals { "#,##0.00" } else { "#,##0" } }
    else { "" };
    Some((value, code))
}

/// Interprets a newly typed entry; imported and copied cell values use set_cell directly.
pub(super) fn user_input(input: &str, current_format: &str, date_offset: f64) -> DltResult<UserInput> {
    if input.encode_utf16().count() > 32767 { return Err(invalid("cell exceeds 32767 characters")); }
    // Keep the quote through validation. Only cell_value strips it, so a quoted formula stays text.
    let unchanged = || UserInput { text: input.to_owned(), literal: false, number_format: None };
    if input.starts_with('\'') { return Ok(unchanged()); }
    if current_format == "@" {
        return Ok(UserInput { text: input.to_owned(), literal: true, number_format: None });
    }
    if input.starts_with('=') && input.len() > 15 {
        return Ok(UserInput { text: xlfn::typed_formula(input), literal: false, number_format: None });
    }
    if input.starts_with(['=', '#']) || !input.bytes().any(|c| c.is_ascii_digit()) { return Ok(unchanged()); }
    let general = current_format.eq_ignore_ascii_case("general");
    let dated = is_date_code(current_format);
    let percent = current_format.contains('%');
    let text = input.trim_matches(' ');
    let number = |value: f64, code: &str, change: bool| UserInput {
        text: value.to_string(), literal: false,
        number_format: (change && !code.is_empty()).then(|| code.to_owned()),
    };
    if text.contains('/') {
        if let Some((value, code)) = fraction(text.strip_prefix('-').unwrap_or(text), !general && !dated) {
            return Ok(number(if text.starts_with('-') { -value } else { value }, code, general || dated || percent));
        }
    }
    if let Some((value, code)) = entry_time(text) {
        return Ok(number(value, code, general || dated || percent));
    }
    if text.contains(['/', '-', ' ']) {
        if let Some((serial, format)) = entry_day(text, text_values::current_year()) {
            if serial < date_offset { return Ok(unchanged()); }
            let code = match format {
                text_values::DATE => "mm-dd-yy",
                text_values::DATE_TIME => "m/d/yy h:mm",
                _ => format,
            };
            return Ok(number(serial - date_offset, code, general || percent));
        }
    }
    // Excel truncates the mantissa before parsing, including grouped decimals and percentages.
    let mut significant = 0;
    let mut exponent = false;
    let normalized: String = text.chars().map(|c| {
        exponent |= matches!(c, 'e' | 'E');
        if !exponent && c.is_ascii_digit() && (significant > 0 || c != '0') {
            significant += 1;
            if significant > 15 { return '0'; }
        }
        c
    }).collect();
    let Some((value, code)) = entry_number(&normalized) else { return Ok(unchanged()) };
    let grouped = matches!(code, "#,##0" | "#,##0.00");
    Ok(number(value, code, general || (!grouped && (dated || (percent && !code.ends_with('%'))))))
}

pub(super) fn entry_style(pkg: &mut Package, part: &str, pos: (i32, i32), format: Option<&str>, quote: Option<bool>) -> DltResult<()> {
    if let Some(format) = format { style::format(pkg, part, (pos, pos), Some(format), None)?; }
    let Some(quote) = quote else { return Ok(()) };
    style::apply_with(pkg, part, (pos, pos), |styles, old| {
        let doc = document(styles)?;
        let xfs = child(doc.root_element(), "cellXfs").ok_or_else(|| invalid("missing cellXfs"))?;
        let mut records = xfs.children().filter(Node::is_element);
        let xf = records.clone().nth(old).ok_or_else(|| invalid("missing cell format"))?;
        if matches!(xf.attribute("quotePrefix"), Some("1" | "true")) == quote { return Ok(old); }
        let raw = &styles[xf.range()];
        let edit = xml::set_attribute(raw, &(0..raw.len()), "quotePrefix", if quote { "1" } else { "0" })?;
        let updated = xml::apply(raw, vec![edit])?;
        if let Some(index) = records.position(|n| styles[n.range()] == updated) { return Ok(index); }
        let count = xfs.children().filter(Node::is_element).count();
        let edits = vec![
            xml::insert_child(styles, &xfs.range(), None, std::str::from_utf8(&updated).map_err(invalid)?)?,
            xml::set_attribute(styles, &xfs.range(), "count", &(count + 1).to_string())?,
        ];
        *styles = xml::apply_checked(styles, edits)?;
        Ok(count)
    })
}

pub(super) fn set_cell(pkg: &Package, part: &str, addr: &str, row: i32, col: i32, input: &str) -> DltResult<Vec<u8>> {
    set_cell_with_mode(pkg, part, addr, row, col, input, false)
}

/// A normal paste must go through the table-aware path when it could rename headers.
pub(super) fn set_cells(pkg: &Package, part: &str, cells: &[(String, i32, i32, String)]) -> DltResult<Option<Vec<u8>>> {
    if !crate::table_create::sheet_tables(pkg, part)?.is_empty() { return Ok(None); }
    batch_cells(pkg, part, cells)
}

/// Cell writes after structural edits have already updated the table definitions.
pub(super) fn batch_cells(pkg: &Package, part: &str, cells: &[(String, i32, i32, String)]) -> DltResult<Option<Vec<u8>>> {
    let bytes = pkg.part(part)?;
    let doc = document(bytes)?;
    let root = doc.root_element();
    let Some(data) = child(root, "sheetData") else { return Ok(None) };
    if ["sheetProtection", "mergeCells", "dataValidations"].iter().any(|name| child(root, name).is_some())
        || bytes.windows(b"dataValidations".len()).any(|w| w == b"dataValidations")
        || data.children().any(|n| !(n.has_tag_name((NS, "row")) || n.is_text() && n.text().unwrap_or("").trim().is_empty()))
        || root.descendants().any(|n| n.has_tag_name((NS, "f")) && n.attribute("t").is_some())
    {
        return Ok(None);
    }
    let mut values = std::collections::BTreeMap::new();
    let mut extent = child(root, "dimension").map(|d| bounds(d.attribute("ref").ok_or_else(|| invalid("missing dimension"))?)).transpose()?;
    let previous_extent = extent;
    for (address, row, col, input) in cells {
        let (ty, body) = cell_value(input, false)?;
        if let Some(((r1, c1), (r2, c2))) = &mut extent {
            *r1 = (*r1).min(*row); *c1 = (*c1).min(*col);
            *r2 = (*r2).max(*row); *c2 = (*c2).max(*col);
        }
        values.insert((*row, *col), (address, ty, body));
    }
    let mut rows = std::collections::BTreeMap::new();
    let mut last_row = 0;
    for row in data.children().filter(Node::is_element) {
        let number: i32 = row.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
        if number <= last_row { return Ok(None); }
        last_row = number;
        rows.insert(number, row);
    }
    let row_numbers: std::collections::BTreeSet<i32> = rows.keys().copied().chain(values.keys().map(|(row, _)| *row)).collect();
    let mut content = String::new();
    for number in row_numbers {
        let new_values: std::collections::BTreeMap<i32, _> = values.range((number, 0)..=(number, i32::MAX)).map(|((_, col), value)| (*col, value)).collect();
        let Some(row) = rows.get(&number).copied() else {
            content.push_str(&format!(r#"<row xmlns="{NS}" r="{number}">"#));
            for (address, ty, body) in new_values.values() {
                content.push_str(&format!(r#"<c xmlns="{NS}" r="{address}" t="{ty}">{body}</c>"#));
            }
            content.push_str("</row>");
            continue;
        };
        if new_values.is_empty() {
            content.push_str(std::str::from_utf8(&bytes[row.range()]).map_err(invalid)?);
            continue;
        }
        if row.children().any(|n| !(n.has_tag_name((NS, "c")) || n.is_text() && n.text().unwrap_or("").trim().is_empty())) { return Ok(None); }
        let mut old_cells = std::collections::BTreeMap::new();
        let mut last_col = 0;
        for cell in row.children().filter(Node::is_element) {
            let (r, col) = coordinate(cell.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?)?;
            if r != number || col <= last_col { return Ok(None); }
            last_col = col;
            old_cells.insert(col, cell);
        }
        let columns: std::collections::BTreeSet<i32> = old_cells.keys().copied().chain(new_values.keys().copied()).collect();
        let mut row_content = String::new();
        for col in columns {
            match (old_cells.get(&col), new_values.get(&col)) {
                (Some(cell), Some((_, ty, body))) => {
                    if cell.attribute("cm").is_some() || cell.attribute("vm").is_some() || cell.attribute("t") == Some("s")
                        || child(*cell, "f").is_some() || child(*cell, "is").is_some_and(|n| child(n, "r").is_some())
                        || cell.children().filter(Node::is_element).any(|n| !(n.has_tag_name((NS, "v")) || n.has_tag_name((NS, "is"))))
                    { return Ok(None); }
                    let original = &bytes[cell.range()];
                    let mut updated = xml::apply(original, vec![xml::set_attribute(original, &(0..original.len()), "t", ty)?])?;
                    let span = 0..updated.len();
                    let edit = match xml::content_range(&updated, &span)? {
                        Some(range) => Splice { range, replacement: body.as_bytes().to_vec() },
                        None => xml::insert_child(&updated, &span, None, body)?,
                    };
                    updated = xml::apply(&updated, vec![edit])?;
                    row_content.push_str(std::str::from_utf8(&updated).map_err(invalid)?);
                }
                (Some(cell), None) => row_content.push_str(std::str::from_utf8(&bytes[cell.range()]).map_err(invalid)?),
                (None, Some((address, ty, body))) => row_content.push_str(&format!(r#"<c xmlns="{NS}" r="{address}" t="{ty}">{body}</c>"#)),
                _ => unreachable!(),
            }
        }
        let original = &bytes[row.range()];
        let span = 0..original.len();
        let edit = match xml::content_range(original, &span)? {
            Some(range) => Splice { range, replacement: row_content.into_bytes() },
            None => xml::insert_child(original, &span, None, &row_content)?,
        };
        let updated = xml::apply_checked(original, vec![edit])?;
        content.push_str(std::str::from_utf8(&updated).map_err(invalid)?);
    }
    let mut edits = Vec::new();
    if let Some(range) = xml::content_range(bytes, &data.range())? {
        edits.push(Splice { range, replacement: content.into_bytes() });
    } else if !content.is_empty() {
        edits.push(xml::insert_child(bytes, &data.range(), None, &content)?);
    }
    if extent != previous_extent {
        if let (Some(dim), Some(((r1, c1), (r2, c2)))) = (child(root, "dimension"), extent) {
            let first = number_to_column(c1).ok_or_else(|| invalid("invalid dimension"))?;
            let last = number_to_column(c2).ok_or_else(|| invalid("invalid dimension"))?;
            edits.push(xml::set_attribute(bytes, &dim.range(), "ref", &format!("{first}{r1}:{last}{r2}"))?);
        }
    }
    Ok(Some(xml::apply_checked(bytes, edits)?))
}

pub(super) fn set_cell_with_mode(pkg: &Package, part: &str, addr: &str, row: i32, col: i32, input: &str, literal: bool) -> DltResult<Vec<u8>> {
    let bytes = pkg.part(part)?;
    let sheet = document(bytes)?;
    let root = sheet.root_element();
    if child(root, "sheetProtection").is_some() && !crate::protect::cell_is_editable(pkg, part, addr)? {
        return Err(DltError::unsupported("the cell is locked on a protected worksheet; unprotect the sheet to change it"));
    }
    if may_have_formulas(bytes) || sheet.input_text().contains("mergeCell") {
        for n in root.descendants()
            .filter(|n| n.has_tag_name((NS, "mergeCell")) || (n.has_tag_name((NS, "f")) && n.attribute("t").is_some())) {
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
    }
    let data = child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let (ty, body) = cell_value(input, literal)?;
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
            if !literal && input.strip_prefix('=').is_some_and(|f| child(c, "f").is_some_and(|old| old.attribute("t").is_none() && old.text() == Some(crate::xlfn::with_prefixes(f).as_str()))) {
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

/// Read formulas that the calculation model changes from the original file.
pub(super) fn restore_formula_inputs(
    root: Node, target: &mut Worksheet, sheet_index: u32, names: Option<&crate::names::SpecialNames>,
    sheet_names: &[String], defined: &[crate::names::DefinedName],
) -> DltResult<()> {
    let Some(data) = child(root, "sheetData") else { return Ok(()) };
    let formulas = || data.descendants().filter(|n| n.has_tag_name((NS, "f")));
    let mut masters = BTreeMap::new();
    for f in formulas() {
        let Some(address) = f.parent().and_then(|c| c.attribute("r")) else { continue };
        let Some(text) = f.text() else { continue };
        let mut input = xlfn::preserved_input(text);
        let lookup = refshift::lookup_args(text).is_some() && target.cells.get(address).is_some_and(|c| c.input.contains(",{"));
        if (input.is_none() && target.cells.get(address).is_some_and(|c| c.input.strip_prefix('=') != Some(text)) && names::reads_name(text))
            || lookup || calc::text_function(text) || pivot::is_data_call(text) || refshift::span_aggregate(text, sheet_names, defined).is_some() {
            let decoded = formula_literals(text, false);
            input = Some(format!("={}", decoded.as_deref().unwrap_or(text)));
        }
        if input.is_none() {
            if let Some(names) = names {
                let (row, column) = coordinate(address)?;
                if !matches!(names.expand_cell(text, sheet_index, row, column), Ok(None)) { input = Some(format!("={text}")); }
            }
        }
        let Some(input) = input else { continue };
        if let Some(index) = f.attribute("si").filter(|_| f.attribute("t") == Some("shared")) {
            masters.insert(index, (coordinate(address)?, input.clone()));
        }
        if let Some(output) = target.cells.get_mut(address) { output.input = input; }
    }
    // A shared follower stores only the group index. Its references are relative to the master cell.
    if !masters.is_empty() {
        for f in formulas().filter(|f| f.attribute("t") == Some("shared") && f.text().is_none()) {
            let Some(((r, c), input)) = f.attribute("si").and_then(|index| masters.get(index)) else { continue };
            let Some(address) = f.parent().and_then(|cell| cell.attribute("r")) else { continue };
            if let Some(output) = target.cells.get_mut(address) {
                let (row, col) = coordinate(address)?;
                output.input = refshift::translate(input, i64::from(row - r), i64::from(col - c))?;
            }
        }
    }
    Ok(())
}

/// Writes the model's results into the cached `<v>` of the formula cells. In manual mode nothing else is written: the
/// formulas keep their cached results (`fullCalcOnLoad` is not set either).
pub(super) fn refresh_calculation(pkg: &mut Package, parts: &[String], model: &Model, surrogates: &calc::Surrogates) -> DltResult<()> {
    if calc::mode(pkg)? == WorkbookCalcMode::Manual {
        return refresh_calculation_in(pkg, parts, model, surrogates, Some(&BTreeSet::new()), false);
    }
    refresh_calculation_in(pkg, parts, model, surrogates, None, true)
}

/// [`refresh_calculation`] for the formula cells in `only` (`None`: all of them). `full_calc_on_load` marks the workbook
/// for a full recalculation when Excel opens it.
pub(super) fn refresh_calculation_in(pkg: &mut Package, parts: &[String], model: &Model, surrogates: &calc::Surrogates, only: Option<&BTreeSet<calc::Key>>, full_calc_on_load: bool) -> DltResult<()> {
    let book = document(pkg.part(BOOK)?)?;
    let tables = crate::table_refs::calculation_tables(pkg);
    let unsupported_names: Vec<String> = book.descendants().filter(|n| n.has_tag_name((NS, "definedName")))
        .filter_map(|n| {
            let name = n.attribute("name")?;
            let text = n.text().unwrap_or("");
            let expanded = crate::table_refs::for_calculation(text, &tables, "", 0, 0);
            (!ironcalc::base::expressions::utils::is_valid_a1_identifier(name)
                || unsupported_reference(expanded.as_deref().unwrap_or(text))).then(|| name.to_lowercase())
        }).collect();
    let sheets = structural::names(pkg)?;
    let defined = names::list(pkg)?;
    let arrays_resolved = !model.has_unresolved_fixed_array();
    for (s, part) in parts.iter().enumerate() {
        let bytes = pkg.part(part)?;
        if !may_have_formulas(bytes) { continue; }
        let doc = document(bytes)?;
        if part_kind(pkg, part)? != "worksheet" { continue; }
        let mut shared: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut arrays = BTreeMap::new();
        for cell in doc.descendants().filter(|n| n.has_tag_name((NS, "c"))) {
            let Some(f) = child(cell, "f") else { continue };
            match f.attribute("t") {
                Some("shared") if f.text().is_some_and(|text| !text.is_empty()) => {
                    if let Some(id) = f.attribute("si") {
                        let value = f.text().unwrap().to_owned();
                        shared.entry(id.to_owned()).and_modify(|old| *old = None).or_insert(Some(value));
                    }
                }
                Some("array") if cell.attribute("cm").is_none() && cell.attribute("vm").is_none() => {
                    if let (Some(addr), Some(reference), Some(formula)) = (cell.attribute("r"), f.attribute("ref"), f.text()) {
                        if let (Ok(anchor), Ok(bounds)) = (coordinate(addr), bounds(reference)) {
                            if bounds.0 == anchor { arrays.insert(anchor, (bounds, formula.to_owned())); }
                        }
                    }
                }
                _ => {}
            }
        }
        let model_sheet = model.workbook.worksheet(s as u32).map_err(invalid)?;
        let mut edits = Vec::new();
        for cell in doc
            .descendants()
            .filter(|c| c.has_tag_name((NS, "c")) && (!arrays.is_empty() || model.has_recovered_cse() || child(*c, "f").is_some()))
        {
            let (r, c) = coordinate(cell.attribute("r").ok_or_else(|| invalid("missing formula address"))?)?;
            let calculated = model_sheet.cell(r, c);
            let original = child(cell, "f");
            let mut array_anchor = None;
            let formula = match original.and_then(|f| f.attribute("t")) {
                None if original.is_some() => original.and_then(|f| f.text()).unwrap_or(""),
                Some("shared") if calculated.as_ref().is_some_and(|v| matches!(v.as_ref(), Cell::CellFormula { .. })) => {
                    let Some(text) = original.and_then(|f| f.attribute("si")).and_then(|id| shared.get(id)).and_then(Option::as_deref) else { continue };
                    text
                }
                Some("array") if arrays_resolved && calculated.as_ref().is_some_and(|v| matches!(v.as_ref(), Cell::ArrayFormula { kind: ArrayKind::Cse, .. })) => {
                    let Some((_, text)) = arrays.get(&(r, c)) else { continue };
                    array_anchor = Some((r, c));
                    text
                }
                None if original.is_none() && arrays_resolved => {
                    let anchor = match calculated.as_deref() {
                        Some(Cell::SpillCell { a, .. }) => Some(*a),
                        _ if model.is_recovered_cse_cell(s as u32, r, c) => {
                            let mut matches = arrays.iter().filter(|(_, (bounds, _))| (bounds.0.0..=bounds.1.0).contains(&r) && (bounds.0.1..=bounds.1.1).contains(&c));
                            let first = matches.next().map(|(anchor, _)| *anchor);
                            if matches.next().is_some() { None } else { first }
                        }
                        _ => None,
                    };
                    let Some(anchor) = anchor else { continue };
                    let Some((bounds, text)) = arrays.get(&anchor) else { continue };
                    if !(bounds.0.0..=bounds.1.0).contains(&r) || !(bounds.0.1..=bounds.1.1).contains(&c)
                        || !model_sheet.cell(anchor.0, anchor.1).is_some_and(|v| matches!(v.as_ref(), Cell::ArrayFormula { kind: ArrayKind::Cse, .. })) { continue; }
                    array_anchor = Some(anchor);
                    text
                }
                _ => continue,
            };
            if model.is_uncertain_formula(s as u32, r, c) { continue; }
            if array_anchor.is_some_and(|(ar, ac)| model.is_uncertain_formula(s as u32, ar, ac)) { continue; }
            if only.is_some_and(|only| !only.contains(&(s, r, c)) && !array_anchor.is_some_and(|(ar, ac)| only.contains(&(s, ar, ac)))) {
                continue;
            }
            let expanded = crate::table_refs::for_calculation(formula, &tables, &sheets[s], r, c);
            let checked = expanded.as_deref().unwrap_or(formula);
            if (unsupported_reference(checked) || unsupported_name(checked, &unsupported_names))
                && refshift::span_aggregate(formula, &sheets, &defined).is_none()
                && !pivot::is_data_call(formula) { continue; }
            if calculated.is_some_and(|cell| matches!(cell.as_ref(), Cell::CellFormula { v: FormulaValue::Unevaluated, .. } | Cell::ArrayFormula { v: FormulaValue::Unevaluated, .. })) { continue; }
            let (ty, value) = match model.get_cell_value_by_index(s as u32, r, c).map_err(invalid)? {
                CellValue::Number(v) if v.is_finite() => ("n", v.to_string()),
                CellValue::Number(_) => continue,
                CellValue::Boolean(v) => ("b", u8::from(v).to_string()),
                CellValue::String(v)
                    if model.get_cell_type(s as u32, r, c).map_err(invalid)? == CellType::ErrorValue =>
                {
                    // An unsupported function may have a valid cached result from the source application.
                    if (v == "#NAME?" && !names::reads_name(checked)) || !excel_error(&v) {
                        continue;
                    }
                    ("e", v)
                }
                CellValue::String(v) => ("str", encode_cache_text(&v, surrogates.get(&(s, r, c)).map_or(&[], Vec::as_slice))),
                CellValue::None => continue,
            };
            // Excel needs compatibility prefixes on future functions when it recalculates the saved formula.
            if let Some(node) = original.filter(|f| f.text().is_some_and(|text| text.contains('('))) {
                if let Some(range) = xml::content_range(bytes, &node.range())? {
                    let raw = &doc.input_text()[range.clone()];
                    // Preserve raw line endings and literal '<' and '&' inside a single CDATA section.
                    if let Some(text) = raw.strip_prefix("<![CDATA[").and_then(|s| s.strip_suffix("]]>")).filter(|s| !s.contains("]]>")) {
                        let prefixed = crate::xlfn::with_prefixes(text);
                        if prefixed != text {
                            edits.push(Splice { range, replacement: format!("<![CDATA[{prefixed}]]>").into_bytes() });
                        }
                    } else if !raw.contains('<') {
                        let text = node.text().unwrap_or_default();
                        let prefixed = crate::xlfn::with_prefixes(text);
                        if prefixed != text {
                            edits.push(xml::set_text(bytes, &node.range(), &prefixed)?);
                        }
                    }
                }
            }
            if cell.attribute("t").unwrap_or("n") != ty {
                edits.push(xml::set_attribute(bytes, &cell.range(), "t", ty)?);
            }
            let preserve = ty == "str" && value.trim() != value;
            if let Some(v) = child(cell, "v") {
                if preserve && v.attribute(("http://www.w3.org/XML/1998/namespace", "space")) != Some("preserve") {
                    edits.push(xml::set_attribute(bytes, &v.range(), "xml:space", "preserve")?);
                }
                if v.text().unwrap_or("") != value {
                    edits.push(xml::set_text(bytes, &v.range(), &value)?);
                }
            } else {
                let space = if preserve { r#" xml:space="preserve""# } else { "" };
                let text = format!(r#"<v xmlns="{NS}"{space}>{}</v>"#, xml::escape_text(&value)?);
                if let Some(formula) = child(cell, "f") {
                    edits.push(xml::insert_at(formula.range().end, &text));
                } else {
                    edits.push(xml::insert_child(bytes, &cell.range(), None, &text)?);
                }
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

/// Grouped formulas without a supported source cannot safely feed other saved results.
pub(super) fn grouped_sources_complete(pkg: &Package, model: &Model) -> DltResult<bool> {
    let book = document(pkg.part(BOOK)?)?;
    let unsupported_names: Vec<String> = book.descendants().filter(|n| n.has_tag_name((NS, "definedName")))
        .filter_map(|n| n.attribute("name").filter(|name| !ironcalc::base::expressions::utils::is_valid_a1_identifier(name) || unsupported_reference(n.text().unwrap_or(""))))
        .map(str::to_lowercase).collect();
    for (sheet_index, part) in parts(pkg)?.into_iter().enumerate() {
        if part_kind(pkg, &part)? != "worksheet" { continue; }
        let bytes = pkg.part(&part)?;
        if !may_have_formulas(bytes) { continue; }
        let doc = document(bytes)?;
        let mut present = None;
        let mut masters = BTreeMap::new();
        let mut followers = Vec::new();
        for formula in doc.descendants().filter(|n| n.has_tag_name((NS, "f"))) {
            match formula.attribute("t") {
                Some("shared") => {
                    let Some(id) = formula.attribute("si") else { return Ok(false) };
                    let Some(address) = formula.parent().and_then(|cell| cell.attribute("r")) else { return Ok(false) };
                    let Ok(cell) = coordinate(address) else { return Ok(false) };
                    if let Some(text) = formula.text().filter(|text| !text.is_empty()) {
                        if unsupported_reference(text) || unsupported_name(text, &unsupported_names) { return Ok(false); }
                        let Some(reference) = formula.attribute("ref") else { return Ok(false) };
                        let Ok(range) = bounds(reference) else { return Ok(false) };
                        if !(range.0.0..=range.1.0).contains(&cell.0) || !(range.0.1..=range.1.1).contains(&cell.1)
                            || masters.insert(id.to_owned(), range).is_some() { return Ok(false); }
                    } else { followers.push((id.to_owned(), cell)); }
                }
                Some("array") => {
                    let Some(text) = formula.text().filter(|text| !text.is_empty()) else { return Ok(false) };
                    if unsupported_reference(text) || unsupported_name(text, &unsupported_names) { return Ok(false); }
                    let Some(address) = formula.parent().and_then(|cell| cell.attribute("r")) else { return Ok(false) };
                    let (Ok(anchor), Some(reference)) = (coordinate(address), formula.attribute("ref")) else { return Ok(false) };
                    let Ok(range) = bounds(reference) else { return Ok(false) };
                    if range.0 != anchor { return Ok(false); }
                    let worksheet = model.workbook.worksheet(sheet_index as u32).map_err(invalid)?;
                    if worksheet.cell(anchor.0, anchor.1).is_some_and(|cell| matches!(cell.as_ref(), Cell::ArrayFormula { kind: ArrayKind::Cse, .. })) {
                        let size = i64::from(range.1.0 - range.0.0 + 1) * i64::from(range.1.1 - range.0.1 + 1);
                        // shortcut: arrays over 100,000 cells keep their caches, use bounded streaming verification to extend this limit.
                        if range.0.0 > range.1.0 || range.0.1 > range.1.1 || !(1..=100_000).contains(&size) { return Ok(false); }
                        let present = present.get_or_insert_with(|| doc.descendants().filter(|n| n.has_tag_name((NS, "c")))
                            .filter_map(|cell| cell.attribute("r").and_then(|address| coordinate(address).ok())).collect::<BTreeSet<_>>());
                        for row in range.0.0..=range.1.0 {
                            for col in range.0.1..=range.1.1 {
                                if !present.contains(&(row, col)) && !matches!(model.get_cell_value_by_index(sheet_index as u32, row, col), Ok(CellValue::None)) { return Ok(false); }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if followers.iter().any(|(id, cell)| !masters.get(id).is_some_and(|range|
            (range.0.0..=range.1.0).contains(&cell.0) && (range.0.1..=range.1.1).contains(&cell.1))) { return Ok(false); }
    }
    Ok(true)
}

/// Use the embedded reference cache only. The external workbook itself is never accessed.
pub(super) fn lookup_table(pkg: &Package, arg: &str) -> Option<String> {
    let book = document(pkg.part(BOOK).ok()?).ok()?;
    let refs = child(book.root_element(), "externalReferences")?;
    let named;
    let arg = if arg.starts_with('[') { arg } else {
        named = names::list(pkg).ok()?.into_iter().find(|n| n.scope.is_none() && n.name.eq_ignore_ascii_case(arg))?;
        &named.refers_to
    };
    let (index, reference) = arg.strip_prefix('[')?.split_once(']')?;
    let link = refs.children().filter(|n| n.has_tag_name((NS, "externalReference")))
        .nth(index.parse::<usize>().ok()?.checked_sub(1)?)?.attribute((REL, "id"))?;
    let rel = opc::parse_rels(pkg.part(&opc::rels_part_for(BOOK)).ok()?).ok()?.into_iter()
        .find(|r| !r.external && r.id == link && r.rel_type == format!("{REL}/externalLink"))?;
    let path = opc::resolve_target(BOOK, &rel.target).ok()?;
    let doc = document(pkg.part(&path).ok()?).ok()?;
    let external = child(doc.root_element(), "externalBook")?;
    let reference = if let Some(name) = reference.strip_prefix('!') {
        child(external, "definedNames")?.children().find(|n| n.has_tag_name((NS, "definedName"))
            && n.attribute("name").is_some_and(|s| s.eq_ignore_ascii_case(name)))?.attribute("refersTo")?.strip_prefix('=')?
    } else { reference };
    let (tab, range) = reference.rsplit_once('!')?;
    let tab = tab.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).unwrap_or(tab).replace("''", "'");
    let id = child(external, "sheetNames")?.children().filter(|n| n.has_tag_name((NS, "sheetName")))
        .position(|n| n.attribute("val").is_some_and(|s| s.eq_ignore_ascii_case(&tab)))?;
    let data = child(external, "sheetDataSet")?.children().find(|n| n.has_tag_name((NS, "sheetData"))
        && n.attribute("sheetId").and_then(|s| s.parse().ok()) == Some(id))?;
    if matches!(data.attribute("refreshError"), Some("1" | "true")) { return None; }
    let ((top, left), (bottom, right)) = bounds(&range.replace('$', "")).ok()?;
    if bottom < top || right < left || i64::from(bottom - top + 1) * i64::from(right - left + 1) > 4096 { return None; }
    let mut values = BTreeMap::new();
    for cell in data.descendants().filter(|n| n.has_tag_name((NS, "cell"))) {
        let (row, col) = coordinate(cell.attribute("r")?).ok()?;
        if !(top..=bottom).contains(&row) || !(left..=right).contains(&col) { continue; }
        let value = child(cell, "v")?.text()?;
        if value.len() > 8192 { return None; }
        let literal = match cell.attribute("t").unwrap_or("n") {
            "str" => format!("\"{}\"", value.replace('"', "\"\"")),
            "n" if value.parse::<f64>().ok()?.is_finite() => value.to_owned(),
            _ => return None,
        };
        if values.insert((row, col), literal).is_some() { return None; }
    }
    let mut array = String::from("{");
    for row in top..=bottom {
        if row > top { array.push(';'); }
        for col in left..=right {
            if col > left { array.push(','); }
            array.push_str(values.get(&(row, col))?);
            if array.len() > 8192 { return None; }
        }
    }
    array.push('}');
    Some(array)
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
            if !name.is_empty() && ironcalc::base::language::get_default_language().functions.lookup(crate::xlfn::bare(name)).is_none() && !crate::special::handles(name) { return true; }
        }
        if !sheet_quoted && matches!(ch, '(' | ')' | ',' | ';' | '+' | '-' | '*' | '/' | '^' | '=' | '<' | '>' | '&' | ' ') { token.clear(); } else { token.push(ch); }
    }
    false
}
