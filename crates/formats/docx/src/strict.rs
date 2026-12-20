//! Strict Office Open XML packages (ISO/IEC 29500 Strict, `w:conformance="strict"`) read as Transitional.
//!
//! Word opens a Strict document and saves it as Strict again (Word 16: `SaveFormat` 24 before and after `Save`); its Save As Word
//! Document writes the same content as Transitional. The engine reads and writes Transitional only, so an imported Strict package
//! is converted once, as Word's Save As does, and saved as Transitional (bugs/docx-strict-package.md). The conversion maps the
//! namespaces and relationship types, and the value forms Strict uses where Transitional has others (measured on
//! `oxmlsdk__Strict01.docx` against Word's Save As): universal measures (`72pt`) to twips or half points, percentages (`50%`) to
//! fiftieths of a percent (`w:type="pct"` widths), whole percents (`w:zoom`, `w:w`) or thousandths (DrawingML), `start` and `end`
//! to `left` and `right` (`w:jc`, `w:lvlJc`, `w:tab`, the `w:ind` sides, and the border and margin sides of tables and
//! paragraphs). A `wps` shape, which Word's Strict file writes in the wordprocessingDrawing namespace (`wp:wsp`, its `wp:spPr`,
//! `wp:txbx` and `wp:bodyPr`) with its text in `wne:txbxContent`, takes the `wps` and `w` names Word's Save As writes, and the
//! shares of `wp14:sizeRelH`/`wp14:sizeRelV` and `wp14:pctPosHOffset`/`wp14:pctPosVOffset` (`40%`) their thousandths (`40000`)
//! (word-layout-model.md §4.28, record 391). Everything else is kept byte for byte.

use std::ops::Range;

use designllm_contracts::{DltError, DltResult};
use designllm_package::{opc, Package};
use roxmltree::{Document, Node};

const STRICT_W: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";
const STRICT_REL_PREFIX: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships/";
const TRANSITIONAL_REL_PREFIX: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
/// Chart namespaces: their percentages are whole numbers in Transitional (`c:gapWidth`, `c:holeSize`, `c:overlap`).
const STRICT_CHART: [&str; 2] = ["http://purl.oclc.org/ooxml/drawingml/chart", "http://purl.oclc.org/ooxml/drawingml/chartDrawing"];
const STRICT_DRAWING_PREFIX: &str = "http://purl.oclc.org/ooxml/drawingml/";
const STRICT_WP: &str = "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing";
const NS_WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";
const NS_WNE: &str = "http://schemas.microsoft.com/office/word/2006/wordml";
const NS_WP14: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing";
/// The children of a `wps:wsp` (CT_WordprocessingShape) that a Strict file writes in the wordprocessingDrawing namespace.
const SHAPE_PARTS: [&str; 9] = ["cNvPr", "cNvSpPr", "cNvCnPr", "spPr", "style", "extLst", "txbx", "linkedTxbx", "bodyPr"];

/// Strict namespace and its Transitional namespace (ECMA-376 Part 1, Annex A; Part 4 for Transitional).
const NAMESPACES: [(&str, &str); 21] = [
    (STRICT_W, "http://schemas.openxmlformats.org/wordprocessingml/2006/main"),
    ("http://purl.oclc.org/ooxml/officeDocument/relationships", "http://schemas.openxmlformats.org/officeDocument/2006/relationships"),
    ("http://purl.oclc.org/ooxml/officeDocument/math", "http://schemas.openxmlformats.org/officeDocument/2006/math"),
    ("http://purl.oclc.org/ooxml/officeDocument/customXml", "http://schemas.openxmlformats.org/officeDocument/2006/customXml"),
    ("http://purl.oclc.org/ooxml/officeDocument/extendedProperties", "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"),
    ("http://purl.oclc.org/ooxml/officeDocument/customProperties", "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"),
    ("http://purl.oclc.org/ooxml/officeDocument/docPropsVTypes", "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"),
    ("http://purl.oclc.org/ooxml/officeDocument/sharedTypes", "http://schemas.openxmlformats.org/officeDocument/2006/sharedTypes"),
    ("http://purl.oclc.org/ooxml/officeDocument/bibliography", "http://schemas.openxmlformats.org/officeDocument/2006/bibliography"),
    ("http://purl.oclc.org/ooxml/drawingml/main", "http://schemas.openxmlformats.org/drawingml/2006/main"),
    ("http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing", "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"),
    ("http://purl.oclc.org/ooxml/drawingml/picture", "http://schemas.openxmlformats.org/drawingml/2006/picture"),
    ("http://purl.oclc.org/ooxml/drawingml/chart", "http://schemas.openxmlformats.org/drawingml/2006/chart"),
    ("http://purl.oclc.org/ooxml/drawingml/chartDrawing", "http://schemas.openxmlformats.org/drawingml/2006/chartDrawing"),
    ("http://purl.oclc.org/ooxml/drawingml/diagram", "http://schemas.openxmlformats.org/drawingml/2006/diagram"),
    ("http://purl.oclc.org/ooxml/drawingml/lockedCanvas", "http://schemas.openxmlformats.org/drawingml/2006/lockedCanvas"),
    ("http://purl.oclc.org/ooxml/drawingml/compatibility", "http://schemas.openxmlformats.org/drawingml/2006/compatibility"),
    ("http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing", "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"),
    ("http://purl.oclc.org/ooxml/spreadsheetml/main", "http://schemas.openxmlformats.org/spreadsheetml/2006/main"),
    ("http://purl.oclc.org/ooxml/presentationml/main", "http://schemas.openxmlformats.org/presentationml/2006/main"),
    ("http://purl.oclc.org/ooxml/schemaLibrary/main", "http://schemas.openxmlformats.org/schemaLibrary/2006/main"),
];

/// Relationship types whose Transitional name differs from the Strict one.
const RENAMED_TYPES: [(&str, &str); 2] = [("extendedProperties", "extended-properties"), ("customProperties", "custom-properties")];

/// The package `bytes` as Transitional when it is Strict, `None` when it is not.
pub(crate) fn to_transitional(bytes: &[u8]) -> DltResult<Option<Vec<u8>>> {
    // A file that is not a package is refused by the reader with its own reason.
    let Ok(mut package) = Package::open(bytes) else { return Ok(None) };
    if !is_strict(&package) {
        return Ok(None);
    }
    for name in package.names() {
        let lower = name.to_ascii_lowercase();
        if !(lower.ends_with(".xml") || lower.ends_with(".rels")) {
            continue;
        }
        // A part that is not UTF-8 or not well-formed is kept; the reader reports it as it would in any package.
        let Ok(text) = std::str::from_utf8(package.part(&name)?) else { continue };
        let Ok(converted) = convert_xml(text) else { continue };
        if converted != text {
            package.set_part(&name, converted.into_bytes())?;
        }
    }
    Ok(Some(package.encode()?))
}

/// Whether the package's main document relationship or part is Strict.
fn is_strict(package: &Package) -> bool {
    let Ok(rels) = package.part("_rels/.rels").and_then(opc::parse_rels) else { return false };
    let main = rels.iter().find(|r| !r.external && r.rel_type.ends_with("/officeDocument"));
    if main.is_some_and(|r| r.rel_type.starts_with(STRICT_REL_PREFIX)) {
        return true;
    }
    let name = main.and_then(|r| opc::resolve_target("", &r.target).ok()).unwrap_or_else(|| "word/document.xml".into());
    package.part(&name).ok().and_then(|b| std::str::from_utf8(b).ok()).is_some_and(|text| text.contains(STRICT_W))
}

/// One XML part with Strict namespaces and values in their Transitional form.
fn convert_xml(text: &str) -> DltResult<String> {
    let doc = Document::parse(text).map_err(|e| DltError::invalid(e.to_string()))?;
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    // The prefix the `wps` names take: one the part binds to that namespace, else `wps` declared on the root when no element
    // binds it to another (a prefix of its own otherwise).
    let declared = doc.descendants().flat_map(|n| n.namespaces().map(|ns| (ns.name().map(str::to_string), ns.uri().to_string())).collect::<Vec<_>>()).collect::<Vec<_>>();
    let bound = doc.root_element().lookup_prefix(NS_WPS).map(str::to_string);
    let wps = bound.clone().unwrap_or_else(|| {
        let taken = |prefix: &str| declared.iter().any(|(name, uri)| name.as_deref() == Some(prefix) && uri != NS_WPS);
        if taken("wps") { "wps2010".to_string() } else { "wps".to_string() }
    });
    let mut shapes = false;
    for node in doc.descendants().filter(Node::is_element) {
        let tag = start_tag(text, node.range().start);
        let ns = node.tag_name().namespace().unwrap_or("");
        let local = node.tag_name().name();
        let in_shape = node.parent_element().is_some_and(|p| p.tag_name().namespace() == Some(STRICT_WP) && p.tag_name().name() == "wsp");
        if ns == STRICT_WP && (local == "wsp" || (in_shape && SHAPE_PARTS.contains(&local))) {
            requalify(text, node, &format!("{wps}:{local}"), &mut edits);
            shapes = true;
        }
        if ns == NS_WNE && local == "txbxContent" {
            match node.lookup_prefix(STRICT_W) {
                Some("") | None => {}
                Some(prefix) => requalify(text, node, &format!("{prefix}:txbxContent"), &mut edits),
            }
        }
        if ns == NS_WP14 && matches!(local, "pctWidth" | "pctHeight" | "pctPosHOffset" | "pctPosVOffset") {
            if let Some(value) = node.first_child().filter(|c| c.is_text()) {
                if let Some(share) = value.text().and_then(|t| percent(t.trim())) {
                    edits.push((value.range(), format!("{}", (share * 1_000.0).round() as i64)));
                }
            }
        }
        // Namespace declarations and attributes that name a namespace (`a:graphicData uri`).
        for (strict, transitional) in NAMESPACES {
            for quote in ['"', '\''] {
                let needle = format!("{quote}{strict}{quote}");
                let mut from = tag.start;
                while let Some(at) = text[from..tag.end].find(&needle) {
                    let start = from + at + 1;
                    edits.push((start..start + strict.len(), transitional.to_string()));
                    from = start + strict.len();
                }
            }
        }
        if ns == STRICT_W && matches!(local, "start" | "end") {
            let parent = node.parent_element().filter(|p| p.tag_name().namespace() == Some(STRICT_W)).map(|p| p.tag_name().name());
            if matches!(parent, Some("tblBorders" | "tcBorders" | "tblCellMar" | "tcMar" | "pBdr" | "tblPrEx")) {
                rename_element(text, node, if local == "start" { "left" } else { "right" }, &mut edits);
            }
        }
        for attr in node.attributes() {
            let value = attr.value();
            let range = attr.range_value();
            if attr.name() == "Type" && local == "Relationship" {
                if let Some(rest) = value.strip_prefix(STRICT_REL_PREFIX) {
                    let name = RENAMED_TYPES.iter().find(|(s, _)| *s == rest).map_or(rest, |(_, t)| t);
                    edits.push((range, format!("{TRANSITIONAL_REL_PREFIX}{name}")));
                }
                continue;
            }
            if ns == STRICT_W && attr.namespace() == Some(STRICT_W) {
                let name = attr.name();
                if name == "conformance" {
                    // Transitional has no conformance class to state (Word's Save As writes none).
                    let qname = attr.range_qname();
                    let start = if text[..qname.start].ends_with(|c: char| c.is_ascii_whitespace()) { qname.start - 1 } else { qname.start };
                    edits.push((start..range.end + 1, String::new()));
                    continue;
                }
                if local == "ind" {
                    let renamed = match name {
                        "start" => Some("left"),
                        "end" => Some("right"),
                        "startChars" => Some("leftChars"),
                        "endChars" => Some("rightChars"),
                        _ => None,
                    };
                    if let Some(renamed) = renamed {
                        let qname = attr.range_qname();
                        edits.push((qname.end - name.len()..qname.end, renamed.to_string()));
                    }
                }
                if name == "val" && matches!(local, "jc" | "lvlJc" | "tab") {
                    match value {
                        "start" => edits.push((range, "left".into())),
                        "end" => edits.push((range, "right".into())),
                        _ => {}
                    }
                    continue;
                }
                if let Some(points) = universal_points(value) {
                    // Half points for the font size, kerning and position of a run, twips for every other length.
                    let per_point = if matches!(local, "sz" | "szCs" | "kern" | "position") { 2.0 } else { 20.0 };
                    edits.push((range, format!("{}", (points * per_point).round() as i64)));
                } else if let Some(percent) = percent(value) {
                    let pct_width = name == "w" && node.attribute((STRICT_W, "type")) == Some("pct");
                    let scaled = if pct_width { percent * 50.0 } else { percent };
                    edits.push((range, format!("{}", scaled.round() as i64)));
                }
            } else if ns.starts_with(STRICT_DRAWING_PREFIX) && attr.namespace().is_none() {
                if let Some(points) = universal_points(value) {
                    edits.push((range, format!("{}", (points * 12_700.0).round() as i64)));
                } else if let Some(percent) = percent(value) {
                    let scale = if STRICT_CHART.contains(&ns) { 1.0 } else { 1_000.0 };
                    edits.push((range, format!("{}", (percent * scale).round() as i64)));
                }
            }
        }
    }
    if shapes && bound.is_none() {
        let root = start_tag(text, doc.root_element().range().start);
        let at = if text[..root.end].ends_with("/>") { root.end - 2 } else { root.end - 1 };
        edits.push((at..at, format!(" xmlns:{wps}=\"{NS_WPS}\"")));
    }
    edits.sort_by_key(|(range, _)| range.start);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (range, replacement) in edits {
        if range.start < at {
            return Err(DltError::invalid("overlapping Strict conversion edits"));
        }
        out.push_str(&text[at..range.start]);
        out.push_str(&replacement);
        at = range.end;
    }
    out.push_str(&text[at..]);
    Ok(out)
}

/// The start tag of the element starting at `start`: through its `>`, quotes respected.
fn start_tag(text: &str, start: usize) -> Range<usize> {
    let mut quote = None;
    for (i, c) in text[start..].char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '>') => return start..start + i + 1,
            _ => {}
        }
    }
    start..text.len()
}

/// Renames the local name of `node` in its start tag and, when it has one, its end tag.
fn rename_element(text: &str, node: Node<'_, '_>, local: &str, edits: &mut Vec<(Range<usize>, String)>) {
    let range = node.range();
    let name_end = text[range.start + 1..].find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').map_or(range.end, |i| range.start + 1 + i);
    let qname = &text[range.start + 1..name_end];
    let old = node.tag_name().name();
    if !qname.ends_with(old) {
        return;
    }
    edits.push((name_end - old.len()..name_end, local.to_string()));
    let element = &text[range.clone()];
    if !element.ends_with("/>") {
        if let Some(close) = element.rfind("</") {
            let name_start = range.start + close + 2;
            let name_end = name_start + qname.len();
            if text.get(name_start..name_end) == Some(qname) {
                edits.push((name_end - old.len()..name_end, local.to_string()));
            }
        }
    }
}

/// Gives `node` the qualified name `qname` in its start tag and, when it has one, its end tag.
fn requalify(text: &str, node: Node<'_, '_>, qname: &str, edits: &mut Vec<(Range<usize>, String)>) {
    let range = node.range();
    let name_end = text[range.start + 1..].find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').map_or(range.end, |i| range.start + 1 + i);
    let old = &text[range.start + 1..name_end];
    edits.push((range.start + 1..name_end, qname.to_string()));
    let element = &text[range.clone()];
    if !element.ends_with("/>") {
        if let Some(close) = element.rfind("</") {
            let name_start = range.start + close + 2;
            if text.get(name_start..name_start + old.len()) == Some(old) {
                edits.push((name_start..name_start + old.len(), qname.to_string()));
            }
        }
    }
}

/// Points of a universal measure (`-?n(.n)?` followed by `mm`, `cm`, `in`, `pt`, `pc` or `pi`).
fn universal_points(value: &str) -> Option<f64> {
    let unit = value.get(value.len().checked_sub(2)?..)?;
    let per_unit = match unit {
        "pt" => 1.0,
        "in" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "pc" | "pi" => 12.0,
        _ => return None,
    };
    number(&value[..value.len() - 2]).map(|n| n * per_unit)
}

/// The number of a percentage (`-?n(.n)?%`).
fn percent(value: &str) -> Option<f64> {
    number(value.strip_suffix('%')?)
}

fn number(text: &str) -> Option<f64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let valid = !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit() || c == '.') && digits.matches('.').count() <= 1 && !digits.starts_with('.');
    valid.then(|| text.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write::MAIN_DOCUMENT_PART;

    /// The blank package with `body` as its body, written in the Strict namespaces (the reverse of `NAMESPACES`).
    fn strict_package(body: &str, sect: &str) -> Vec<u8> {
        let mut package = Package::open(&crate::template::blank_package(None, "Strict").unwrap()).unwrap();
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{STRICT_W}" xmlns:r="http://purl.oclc.org/ooxml/officeDocument/relationships" w:conformance="strict"><w:body>{body}<w:sectPr>{sect}</w:sectPr></w:body></w:document>"#
        );
        package.set_part(MAIN_DOCUMENT_PART, xml.into_bytes()).unwrap();
        for name in package.names() {
            if !(name.ends_with(".xml") || name.ends_with(".rels")) || name == MAIN_DOCUMENT_PART {
                continue;
            }
            let mut text = String::from_utf8(package.part(&name).unwrap().to_vec()).unwrap();
            text = text.replace(TRANSITIONAL_REL_PREFIX, STRICT_REL_PREFIX).replace("/extended-properties", "/extendedProperties");
            for (strict, transitional) in NAMESPACES {
                text = text.replace(&format!("\"{transitional}\""), &format!("\"{strict}\""));
            }
            package.set_part(&name, text.into_bytes()).unwrap();
        }
        package.encode().unwrap()
    }

    #[test]
    fn a_strict_package_is_read_as_the_transitional_package_word_saves() {
        // bugs/docx-strict-package.md: oxmlsdk Strict01 and AnnotationRef did not open ("root is not w:document").
        let original = strict_package(
            concat!(
                r#"<w:p><w:pPr><w:jc w:val="end"/><w:ind w:start="36pt" w:hanging="18pt"/><w:spacing w:after="10pt" w:line="12pt" w:lineRule="auto"/></w:pPr>"#,
                r#"<w:r><w:rPr><w:sz w:val="11pt"/></w:rPr><w:t>Strict text</w:t></w:r></w:p>"#,
                r#"<w:tbl><w:tblPr><w:tblW w:w="50%" w:type="pct"/><w:tblCellMar><w:start w:w="5.4pt" w:type="dxa"/></w:tblCellMar></w:tblPr>"#,
                r#"<w:tblGrid><w:gridCol w:w="2in"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#
            ),
            r#"<w:pgSz w:w="612pt" w:h="792pt"/><w:pgMar w:top="72pt" w:right="1in" w:bottom="2.54cm" w:left="25.4mm" w:header="36pt" w:footer="36pt" w:gutter="0pt"/>"#,
        );
        let converted = to_transitional(&original).unwrap().expect("a Strict package is converted");
        let package = Package::open(&converted).unwrap();
        let xml = String::from_utf8(package.part(MAIN_DOCUMENT_PART).unwrap().to_vec()).unwrap();
        for expected in [
            r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#,
            r#"<w:jc w:val="right"/><w:ind w:left="720" w:hanging="360"/><w:spacing w:after="200" w:line="240" w:lineRule="auto"/>"#,
            r#"<w:sz w:val="22"/>"#,
            r#"<w:tblW w:w="2500" w:type="pct"/><w:tblCellMar><w:left w:w="108" w:type="dxa"/></w:tblCellMar>"#,
            r#"<w:gridCol w:w="2880"/>"#,
            r#"<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>"#,
        ] {
            assert!(xml.contains(expected), "{expected} missing: {xml}");
        }
        assert!(!xml.contains("conformance") && !xml.contains("purl.oclc.org"), "{xml}");
        let rels = String::from_utf8(package.part("_rels/.rels").unwrap().to_vec()).unwrap();
        assert!(rels.contains(&format!("{TRANSITIONAL_REL_PREFIX}officeDocument")) && rels.contains("/extended-properties"), "{rels}");
        assert_eq!(to_transitional(&converted).unwrap(), None, "a Transitional package is left alone");
        // The converted package opens and keeps its text and table.
        let (state, _) = crate::write::tracked_writer_tests::state_of(&converted);
        assert_eq!(crate::write::tracked_writer_tests::paragraph_texts(&state), ["Strict text", ""]);
        assert!(matches!(state.document.sections[0].blocks[1], designllm_contracts::FlowBlock::Table(_)));
        assert_eq!(state.document.sections[0].setup.margin_top, crate::units::twips_to_emu(1440).unwrap());
    }

    #[test]
    fn a_strict_wps_text_box_takes_the_names_and_shares_words_save_as_writes() {
        // Word 16's Strict save of a text box (strict_textbox_cases.py `strict01`), and its Save As Word Document (record 391).
        let xml = format!(
            r#"<w:document xmlns:w="{STRICT_W}" xmlns:wp="{STRICT_WP}" xmlns:wne="{NS_WNE}" xmlns:wp14="{NS_WP14}"><w:body><w:p><w:r><w:drawing><wp:anchor><wp:extent cx="1" cy="1"/><a:graphic xmlns:a="http://purl.oclc.org/ooxml/drawingml/main"><a:graphicData uri="{NS_WPS}"><wp:wsp><wp:cNvSpPr txBox="1"/><wp:spPr><a:prstGeom prst="rect"/></wp:spPr><wp:txbx><wne:txbxContent><w:p><w:r><w:t>Box</w:t></w:r></w:p></wne:txbxContent></wp:txbx><wp:bodyPr lIns="7.2pt"><a:spAutoFit/></wp:bodyPr></wp:wsp></a:graphicData></a:graphic><wp14:sizeRelH relativeFrom="margin"><wp14:pctWidth>40%</wp14:pctWidth></wp14:sizeRelH><wp14:sizeRelV relativeFrom="margin"><wp14:pctHeight>12.5%</wp14:pctHeight></wp14:sizeRelV></wp:anchor></w:drawing></w:r></w:p></w:body></w:document>"#
        );
        let out = convert_xml(&xml).unwrap();
        for expected in [
            r#"xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">"#,
            r#"<wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:prstGeom prst="rect"/></wps:spPr><wps:txbx><w:txbxContent><w:p>"#,
            r#"</w:txbxContent></wps:txbx><wps:bodyPr lIns="91440"><a:spAutoFit/></wps:bodyPr></wps:wsp>"#,
            "<wp14:pctWidth>40000</wp14:pctWidth>",
            "<wp14:pctHeight>12500</wp14:pctHeight>",
            "<wp:anchor><wp:extent",
        ] {
            assert!(out.contains(expected), "{expected} missing: {out}");
        }
        assert!(Document::parse(&out).is_ok(), "{out}");
    }

    #[test]
    fn drawingml_percentages_take_their_transitional_scale() {
        let a = "http://purl.oclc.org/ooxml/drawingml/main";
        let c = "http://purl.oclc.org/ooxml/drawingml/chart";
        let xml = format!(r#"<c:chartSpace xmlns:c="{c}" xmlns:a="{a}"><c:gapWidth val="150%"/><a:lumMod val="75%"/><a:off x="1in" y="0"/></c:chartSpace>"#);
        let out = convert_xml(&xml).unwrap();
        assert!(out.contains(r#"<c:gapWidth val="150"/><a:lumMod val="75000"/><a:off x="914400" y="0"/>"#), "{out}");
        assert!(out.contains("http://schemas.openxmlformats.org/drawingml/2006/chart"), "{out}");
    }
}
