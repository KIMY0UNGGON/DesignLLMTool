//! HWP and HWPX conversion for a save to the other extension: an HWP artifact saved as `.hwpx`, and an HWPX artifact
//! saved as `.hwp`. rhwp reads the source document and writes the other format. The written file is read back with rhwp
//! and compared with the source document (`view::rhwp_view`), so a difference refuses the conversion.
use crate::{edit, inspect, view};
use designllm_contracts::{DltError, DltResult, ErrorCode};
use rhwp::model::control::{AutoNumberType, Control, Field, FieldType, Parameter};
use rhwp::model::document::Document;
use rhwp::model::page::{ColumnDirection, ColumnType};
use rhwp::model::paragraph::{ColumnBreakType, Paragraph};
use rhwp::parser::tags;
use rhwp::serializer::hwpx::roundtrip::{diff_documents, strip_hwpx_to_hwp_noise};
use std::collections::BTreeMap;

/// Media type of an HWPX file (the HWPX package's `mimetype`).
pub const MIME_HWPX: &str = "application/hwp+zip";

/// HWPX bytes written by rhwp from the HWP file `native`. The written file must read back as the source does.
pub fn hwp_to_hwpx(native: &[u8]) -> DltResult<Vec<u8>> {
    let mut core = edit::open_core(native)?;
    // rhwp substitutes a rectangle when an HWP drawing has no component type.
    if core.document().sections.iter().flat_map(|s| &s.paragraphs).flat_map(|p| &p.controls)
        .any(|c| matches!(c, Control::Shape(s) if s.shape_attr().ctrl_id == 0))
    {
        return Err(writer_error("HWPX", "a drawing has no shape component type"));
    }
    // rhwp assigns consecutive numbers to PAGE controls on load, even in different
    // running headers. Hangul stores the original counter in the atno record.
    if core.document().sections.iter().flat_map(|s| &s.paragraphs).flat_map(|p| &p.controls)
        .any(|c| matches!(c, Control::Header(_) | Control::Footer(_)) && story(c).into_iter().flatten()
            .flat_map(|p| &p.controls).any(|c| matches!(c, Control::AutoNumber(_)))) {
        let file = inspect::open(native).map_err(|e| writer_error("HWPX", e))?;
        if file.section_paths().len() != core.document().sections.len() {
            return Err(writer_error("HWPX", "the source section count changed"));
        }
        for (s, path) in core.document_mut().sections.iter_mut().zip(file.section_paths()) {
            let mut in_header_footer = false;
            let mut numbers = file.records[&path].iter().filter_map(|r| {
                if r.level <= 1 {
                    in_header_footer = matches!(record_control(r), Some(tags::CTRL_HEADER | tags::CTRL_FOOTER));
                }
                if in_header_footer && r.level == 3 { stored_number(r) } else { None }
            });
            for c in s.paragraphs.iter_mut().flat_map(|p| &mut p.controls) {
                let paras = match c {
                    Control::Header(h) => &mut h.paragraphs,
                    Control::Footer(f) => &mut f.paragraphs,
                    _ => continue,
                };
                for c in paras.iter_mut().flat_map(|p| &mut p.controls) {
                    if let Control::AutoNumber(n) = c {
                        n.number = numbers.next().ok_or_else(|| writer_error("HWPX", "missing header or footer number"))?;
                    }
                }
            }
            if numbers.next().is_some() { return Err(writer_error("HWPX", "unmatched header or footer number")); }
        }
    }
    // A native section may contain another secd (e.g. after a leading table). Keep rhwp's
    // HWP5 origin marker in that case so the return trip does not split it into two streams.
    let repeated = core.document().sections.iter().any(|s| s.paragraphs.iter().skip(1)
        .any(|p| p.controls.iter().any(|c| matches!(c, Control::SectionDef(_)))));
    let written = if repeated {
        core.export_hwpx_native_with_report().map_err(|e| writer_error("HWPX", e))?
    } else {
        rhwp::serializer::serialize_hwpx_with_report(core.document()).map_err(|e| writer_error("HWPX", e))?
    };
    if !written.content_loss().is_empty() { return Err(writer_error("HWPX", written.content_loss().to_json())); }
    let hwpx = written.into_bytes();
    if let Some(first) = difference(core.document(), &read_hwpx(&hwpx)?) {
        return Err(DltError::new(
            ErrorCode::UnsupportedOperation,
            format!("this HWP cannot be saved as HWPX: the written file reads back differently ({first})"),
        ));
    }
    Ok(hwpx)
}

/// Use the HWP5 export adapter before serialization. In particular, HWPX imports carry a deflated
/// Scripts/JScriptVersion even though their default FileHeader says uncompressed. Hangul 11 waits
/// indefinitely when it reads that combination. The adapter also sets the BIN_DATA embedding bits,
/// supplies the section tail and page borders, and writes table placement and cell attributes.
pub fn hwpx_to_hwp(hwpx: &[u8]) -> DltResult<Vec<u8>> {
    let controls = check_package(hwpx)?;
    let source = read_hwpx(hwpx)?;
    if source.sections.is_empty() || controls.len() != source.sections.len() {
        return Err(refused_as_hwp("the section count does not match the HWPX package"));
    }
    for section in &source.sections {
        if !section.paragraphs.first().is_some_and(|p| matches!(p.controls.first(), Some(Control::SectionDef(_)))) {
            return Err(refused_as_hwp("the opening section definition is missing or misplaced"));
        }
        check_paragraphs(&source, &section.paragraphs, Place::Body)?;
    }
    if source.doc_info.bin_data_list.iter().any(|item| item.data_type != rhwp::model::bin_data::BinDataType::Embedding
        || !matches!(item.extension.as_deref().unwrap_or_default().to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "bmp"))
    {
        return Err(refused_as_hwp("only embedded PNG, JPEG and BMP images have been verified"));
    }
    let mut doc = source.clone();
    rhwp::document_core::converters::hwpx_to_hwp::convert_hwpx_to_hwp_ir(&mut doc);
    let written = rhwp::serializer::serialize_hwp_with_report(&doc).map_err(|e| writer_error("HWP", e))?;
    if !written.content_loss().is_empty() {
        return Err(refused_as_hwp(&format!("the writer reported content loss: {}", written.content_loss().to_json())));
    }
    let out = crate::compressed::add_trailers(written.into_bytes()).map_err(|e| writer_error("HWP", e))?;
    let records = inspect::open(&out).map_err(|e| refused_as_hwp(&e))?;
    if !records.header.compressed() || records.strict_cfb.is_err() {
        return Err(refused_as_hwp("the HWP container or compression flags are invalid"));
    }
    let paths = records.section_paths();
    if records.declared_section_count().map(usize::from) != Some(source.sections.len())
        || paths.iter().enumerate().any(|(i, path)| *path != format!("/BodyText/Section{i}")) {
        return Err(refused_as_hwp("the HWP section count or stream order changed"));
    }
    if let Some(problem) = records.doc_info_consistency().into_iter()
        .chain(paths.iter().flat_map(|path| inspect::section_consistency(&records.records[path]))).next() {
        return Err(refused_as_hwp(&problem));
    }
    for (i, path) in paths.iter().enumerate() {
        let expected = controls.get(&format!("Contents/section{i}.xml")).ok_or_else(|| refused_as_hwp("missing HWPX section"))?;
        let actual = records.records[path].iter().filter(|r| r.tag == inspect::TAG_CTRL_HEADER).map(record_control);
        if !actual.eq(expected.iter().copied().map(Some)) {
            return Err(refused_as_hwp(&format!("section {i} controls differ from the XML")));
        }
    }
    let independent = view::inspect_view(&records).map_err(|e| refused_as_hwp(&e))?;
    let back = edit::open_core(&out).map_err(|e| refused_as_hwp(&e.message))?;
    if let Some(first) = view::first_difference(&view::rhwp_view(&source), &independent)
        .or_else(|| view::first_difference(&view::rhwp_view(back.document()), &independent))
    {
        return Err(refused_as_hwp(&format!("the written file reads back differently ({first})")));
    }
    // Opening the editor lays out empty cells and adds synthetic line segments. Compare the
    // actual serialized line records before pagination, including those of nested tables.
    let stored = rhwp::parser::parse_hwp(&out).map_err(|e| refused_as_hwp(&e.to_string()))?;
    let diff = strip_hwpx_to_hwp_noise(diff_documents(&source, &stored));
    if let Some(problem) = diff.differences.first() {
        return Err(refused_as_hwp(&format!("the exported document changed: {problem}")));
    }
    check_objects(&source, back.document(), &records)?;
    Ok(out)
}

// Some unmodelled elements disappear on import, before either read-back check can see them.
// Accept only the section vocabulary exercised by the converter. XML escapes literal '<' in text.
fn check_package(bytes: &[u8]) -> DltResult<BTreeMap<String, Vec<u32>>> {
    let mut package = rhwp::parser::hwpx::reader::HwpxReader::open(bytes).map_err(|e| DltError::invalid(e.to_string()))?;
    let mut sections = BTreeMap::new();
    for path in package.file_names() {
        if path.starts_with("Scripts/") || path.starts_with("Chart/") || path.starts_with("Contents/masterpage") || path.starts_with("Contents/History/") {
            return Err(refused_as_hwp(&format!("unverified package part {path}")));
        }
        if !path.starts_with("Contents/section") || !path.ends_with(".xml") { continue; }
        let xml = package.read_file(&path).map_err(|e| DltError::invalid(e.to_string()))?;
        if xml.contains(char::REPLACEMENT_CHARACTER) { return Err(refused_as_hwp("the section contains undecodable text")); }
        let mut controls = Vec::new();
        let mut fields = Vec::new();
        let mut scripts = 0;
        for tag in xml.split('<').skip(1).filter(|s| !s.starts_with(['/', '?'])) {
            let tag = tag.split('>').next().unwrap_or_default().trim_end_matches('/');
            let name = tag.split([' ', '\t', '\r', '\n', '>', '/']).next().unwrap_or_default().rsplit(':').next().unwrap_or_default();
            // The importer silently substitutes defaults for unrecognised enum values.
            let attr = |key: &str| tag.split_ascii_whitespace().skip(1).find_map(|a| {
                let (k, v) = a.split_once('=')?;
                (k == key).then(|| v.trim_matches(['"', '\'']))
            });
            match name {
                "sec" | "p" | "run" | "t" | "lineBreak" | "tab" | "nbSpace" | "fwSpace" | "ctrl" | "linesegarray" | "lineseg"
                | "grid" | "startNum" | "visibility" | "lineNumberShape" | "pagePr" | "margin" | "pageBorderFill"
                | "footNotePr" | "endNotePr" | "autoNumFormat" | "noteLine" | "noteSpacing" | "numbering" | "placement" | "offset"
                | "sz" | "pos" | "outMargin" | "inMargin" | "tr" | "tc" | "subList" | "cellAddr" | "cellSpan" | "cellSz" | "cellMargin"
                | "orgSz" | "curSz" | "flip" | "rotationInfo" | "renderingInfo" | "transMatrix" | "scaMatrix" | "rotMatrix"
                | "img" | "imgRect" | "pt0" | "pt1" | "pt2" | "pt3" | "imgClip" | "imgDim" | "effects" | "shapeComment"
                | "parameters" | "integerParam" | "stringParam" => {}
                "secPr" => controls.push(tags::CTRL_SECTION_DEF),
                "tbl" => controls.push(tags::CTRL_TABLE),
                "pic" => controls.push(tags::CTRL_GEN_SHAPE),
                "bookmark" => controls.push(tags::CTRL_BOOKMARK),
                "footNote" => controls.push(tags::CTRL_FOOTNOTE),
                "endNote" => controls.push(tags::CTRL_ENDNOTE),
                "colPr" if attr("colLayout").is_none() && matches!(attr("layout"), None | Some("LEFT" | "RIGHT" | "MIRROR"))
                    && matches!(attr("sameSz"), None | Some("0" | "1"))
                    && matches!(attr("type"), None | Some("NEWSPAPER" | "BalancedNewspaper" | "Parallel")) => controls.push(tags::CTRL_COLUMN_DEF),
                "header" | "footer" if matches!(attr("applyPageType"), Some("BOTH" | "EVEN" | "ODD")) =>
                    controls.push(if name == "header" { tags::CTRL_HEADER } else { tags::CTRL_FOOTER }),
                "pageNum" if matches!(attr("pos"), Some("TOP_LEFT" | "TOP_CENTER" | "TOP_RIGHT" | "BOTTOM_LEFT" | "BOTTOM_CENTER"
                    | "BOTTOM_RIGHT" | "OUTSIDE_TOP" | "OUTSIDE_BOTTOM" | "INSIDE_TOP" | "INSIDE_BOTTOM"))
                    && matches!(attr("formatType"), Some("DIGIT" | "ROMAN_CAPITAL" | "ROMAN_SMALL")) => controls.push(tags::CTRL_PAGE_NUM_POS),
                "newNum" if attr("numType") == Some("PAGE") && attr("num").is_some_and(|n| n.parse::<u16>().is_ok()) => controls.push(tags::CTRL_NEW_NUMBER),
                "autoNum" if matches!(attr("numType"), Some("PAGE" | "TOTAL_PAGE" | "FOOTNOTE" | "ENDNOTE")) => controls.push(tags::CTRL_AUTO_NUMBER),
                "pageHiding" if ["hideHeader", "hideFooter", "hideMasterPage", "hideBorder", "hideFill", "hidePageNum"].iter()
                    .all(|k| matches!(attr(k), Some("0" | "1"))) => controls.push(tags::CTRL_PAGE_HIDE),
                "equation" if attr("lineMode") == Some("CHAR") => controls.push(tags::CTRL_EQUATION),
                "script" => scripts += 1,
                "fieldBegin" => {
                    let kind = match attr("type") {
                        Some("CLICK_HERE" | "CLICKHERE") => tags::FIELD_CLICKHERE,
                        Some("HYPERLINK") => tags::FIELD_HYPERLINK,
                        Some("BOOKMARK") => tags::FIELD_BOOKMARK,
                        _ => return Err(refused_as_hwp("unverified field type")),
                    };
                    fields.push(attr("id").ok_or_else(|| refused_as_hwp("missing field id"))?);
                    controls.push(kind);
                }
                "fieldEnd" if !fields.is_empty() && fields.pop() == attr("beginIDRef") => {}
                _ => return Err(refused_as_hwp(&format!("unverified section element {name}"))),
            }
        }
        if !fields.is_empty() || scripts != controls.iter().filter(|&&id| id == tags::CTRL_EQUATION).count() {
            return Err(refused_as_hwp("unmatched field or equation script"));
        }
        if sections.insert(path, controls).is_some() { return Err(refused_as_hwp("duplicate section")); }
    }
    Ok(sections)
}

enum Place { Body, Cell, NestedCell, Note, HeaderFooter }

// Hangul writes these four parameters as one command and the extra property byte.
// rhwp's HWP -> HWPX writer emits just the command. CTRL_DATA carries the name.
fn verified_click_here(f: &Field) -> bool {
    let (Some(guide), Some(help)) = (f.guide_text(), f.memo_text()) else { return false };
    if f.properties != 0x8001 || f.extra_properties != 9 || f.memo_index != 0 || !f.memo_paragraphs.is_empty()
        || f.ctrl_data_name.as_deref().unwrap_or_default().is_empty() || f.field_id == 0
        || f.instance_id.is_some_and(|id| id != f.ctrl_id) || f.command != Field::build_clickhere_command(guide, help)
        || !f.parameters.name.as_deref().unwrap_or_default().is_empty() {
        return false;
    }
    let string = |p: &Parameter, key: &str, expected: &str| {
        matches!(p, Parameter::String { name, value, .. } if name.as_deref() == Some(key) && value == expected)
    };
    match f.parameters.items.as_slice() {
        [cmd] => string(cmd, "Command", &f.command),
        [Parameter::Integer { name, value: 9 }, cmd, direction, state] => name.as_deref() == Some("Prop")
            && string(cmd, "Command", &f.command) && string(direction, "Direction", guide) && string(state, "HelpState", help),
        _ => false,
    }
}

fn check_paragraphs(doc: &Document, paras: &[Paragraph], place: Place) -> DltResult<()> {
    for p in paras {
        if p.style_id as usize >= doc.doc_info.styles.len() || p.para_shape_id as usize >= doc.doc_info.para_shapes.len()
            || p.char_shapes.iter().any(|s| s.char_shape_id as usize >= doc.doc_info.char_shapes.len())
        {
            return Err(refused_as_hwp("a paragraph refers to a missing style or shape"));
        }
        for c in &p.controls {
            match c {
                Control::AutoNumber(_) if matches!(place, Place::Note) => {}
                Control::AutoNumber(n) if matches!(place, Place::HeaderFooter)
                    && matches!(n.number_type, AutoNumberType::Page | AutoNumberType::TotalPage) => {}
                Control::Table(t) if matches!(place, Place::Body | Place::Cell) && t.caption.is_none()
                    && usize::from(t.row_count) * usize::from(t.col_count) <= 65_536 => {
                    crate::table_structure::grid_of(t).map_err(|e| refused_as_hwp(&e.message))?;
                    for cell in &t.cells {
                        check_paragraphs(doc, &cell.paragraphs, if matches!(place, Place::Body) { Place::Cell } else { Place::NestedCell })?;
                    }
                }
                _ if !matches!(place, Place::Body) => return Err(refused_as_hwp("unverified nested control in a cell, note, header or footer")),
                Control::SectionDef(s) if s.master_pages.is_empty() && s.text_direction == 0 => {}
                Control::ColumnDef(d) if d.column_count == 1 || ((2..=255).contains(&d.column_count)
                    && d.same_width && d.spacing >= 0 && d.direction == ColumnDirection::LeftToRight
                    && d.column_type == ColumnType::Normal && d.separator_type == 0) => {}
                Control::Header(h) => check_paragraphs(doc, &h.paragraphs, Place::HeaderFooter)?,
                Control::Footer(f) => check_paragraphs(doc, &f.paragraphs, Place::HeaderFooter)?,
                Control::PageNumberPos(n) if (1..=10).contains(&n.position) => {}
                Control::NewNumber(n) if n.number_type == AutoNumberType::Page => {}
                Control::PageHide(_) => {}
                Control::Equation(e) if e.common.treat_as_char && !e.common.locked && e.attr == 0 && e.eqedit == 0
                    && !e.script.trim().is_empty() && e.font_name == "HancomEQN" && e.version_info == "Equation Version 60" => {}
                Control::Picture(pic) if pic.image_attr.external_path.is_some() => return Err(refused_as_hwp("a picture links to an external file")),
                Control::Picture(pic) if pic.shape_attr.rotation_angle.rem_euclid(360) != 0 || pic.shape_attr.horz_flip || pic.shape_attr.vert_flip => {
                    return Err(refused_as_hwp("rotated or flipped pictures have not been verified"));
                }
                Control::Picture(pic) if pic.caption.is_none() && pic.effects.shadow.is_none() && !pic.reverse && !pic.lock
                    && pic.href.as_deref().unwrap_or_default().is_empty()
                    && (1..=doc.bin_data_content.len()).contains(&usize::from(pic.image_attr.bin_data_id)) => {}
                Control::Bookmark(b) if !b.name.is_empty() => {}
                Control::Field(f) if f.field_type == FieldType::Bookmark && f.parameters.is_empty()
                    && f.ctrl_data_name.as_ref().is_some_and(|name| !name.is_empty()) => {}
                Control::Field(f) if f.field_type == FieldType::ClickHere && verified_click_here(f) => {}
                Control::Field(f) if f.field_type == FieldType::Hyperlink => {
                    // Hangul regenerates these exact defaults from the HWP command. Other named
                    // parameters have no verified HWP representation.
                    let uri = rhwp::model::hyperlink::command_uri(&f.command);
                    if rhwp::model::hyperlink::web_command(&uri).is_err() || !f.parameters.items.iter().all(|param| match param {
                        Parameter::Integer { name, value } => name.as_deref() == Some("Prop") && *value == 0,
                        Parameter::String { name, value, .. } => match name.as_deref() {
                            Some("Command") => value == &f.command,
                            Some("Path") => value == &uri,
                            Some("Category") => value == "HWPHYPERLINK_TYPE_HWP",
                            Some("TargetType") => value == "HWPHYPERLINK_TARGET_BOOKMARK",
                            Some("DocOpenType") => value == "HWPHYPERLINK_JUMP_CURRENTTAB",
                            _ => false,
                        },
                        _ => false,
                    }) {
                        return Err(refused_as_hwp("the hyperlink target or parameters cannot be preserved"));
                    }
                }
                Control::Field(f) => return Err(refused_as_hwp(&format!("unverified {:?} field", f.field_type))),
                Control::Footnote(n) => check_paragraphs(doc, &n.paragraphs, Place::Note)?,
                Control::Endnote(n) => check_paragraphs(doc, &n.paragraphs, Place::Note)?,
                _ => return Err(refused_as_hwp(&format!("unverified {} control or options", view::control_id(c).unwrap_or("unknown")))),
            }
        }
    }
    Ok(())
}

// DocView compares picture IDs and geometry, but not image bytes, bookmark names or note bodies.
fn check_objects(source: &Document, back: &Document, records: &inspect::Hwp5) -> DltResult<()> {
    let mut budget = crate::bin_data::Budget::new();
    let entries = records.bin_data_entries();
    if source.bin_data_content.len() != entries.len() {
        return Err(refused_as_hwp("the embedded image count changed"));
    }
    for (i, (item, entry)) in source.bin_data_content.iter().zip(entries).enumerate() {
        let entry = entry.ok_or_else(|| refused_as_hwp("the saved image is missing or linked"))?;
        let bytes = budget.load(item).ok_or_else(|| refused_as_hwp("an embedded image cannot be read within the size limit"))?;
        if bytes.is_empty() || records.embedded_payload(i + 1, &entry).map_err(|e| refused_as_hwp(&e))? != bytes {
            return Err(refused_as_hwp("an embedded image is empty or changed"));
        }
    }
    if let Some(problem) = object_difference(source, back) {
        return Err(refused_as_hwp(&problem));
    }
    // rhwp assigns page counters while reading. Check the actual stored numbers before assignment.
    for (section, path) in source.sections.iter().zip(records.section_paths()) {
        let expected = section.paragraphs.iter().flat_map(|p| &p.controls).filter_map(story)
            .flatten().flat_map(|p| &p.controls).filter_map(|c| match c {
                Control::AutoNumber(n) => Some(n.number),
                _ => None,
            });
        let actual = records.records[&path].iter().filter_map(stored_number);
        if !expected.eq(actual) { return Err(refused_as_hwp("a stored automatic number changed")); }
    }
    Ok(())
}

fn record_control(r: &inspect::Record) -> Option<u32> {
    if r.tag != inspect::TAG_CTRL_HEADER { return None; }
    Some(u32::from_le_bytes(r.payload.get(..4)?.try_into().ok()?))
}

fn stored_number(r: &inspect::Record) -> Option<u16> {
    if record_control(r)? != tags::CTRL_AUTO_NUMBER { return None; }
    Some(u16::from_le_bytes(r.payload.get(8..10)?.try_into().ok()?))
}

fn story(c: &Control) -> Option<&[Paragraph]> {
    match c {
        Control::Header(h) => Some(&h.paragraphs),
        Control::Footer(f) => Some(&f.paragraphs),
        Control::Footnote(n) => Some(&n.paragraphs),
        Control::Endnote(n) => Some(&n.paragraphs),
        _ => None,
    }
}

// Both conversion directions use this comparison in addition to DocView's text, styles,
// control positions, page geometry, tables and pictures.
fn object_difference(source: &Document, back: &Document) -> Option<String> {
    for (si, (a, b)) in source.sections.iter().zip(&back.sections).enumerate() {
        for (pi, (p, q)) in a.paragraphs.iter().zip(&b.paragraphs).enumerate() {
            let problem = |what: &str| Some(format!("section {si} paragraph {pi}: {what} changed"));
            let column_break = |p: &Paragraph| matches!(p.column_type, ColumnBreakType::Column | ColumnBreakType::MultiColumn);
            if (column_break(p) || column_break(q)) && p.column_type != q.column_type {
                return problem("column break");
            }
            let range = |r: &rhwp::model::paragraph::FieldRange| (r.control_idx, r.start_char_idx, r.end_char_idx, r.inner_slot_count);
            let end = |r: &rhwp::model::paragraph::OrphanFieldEnd| (r.char_idx, r.begin_id_ref, r.begin_ctrl_id, r.memo_index);
            if !p.field_ranges.iter().map(range).eq(q.field_ranges.iter().map(range))
                || !p.orphan_field_ends.iter().map(end).eq(q.orphan_field_ends.iter().map(end)) {
                return problem("field extent");
            }
            let added_column = pi == 0 && q.controls.len() == p.controls.len() + 1
                && !p.controls.iter().any(|c| matches!(c, Control::ColumnDef(_)));
            let mut written = q.controls.iter().filter(|c| !added_column || !matches!(c, Control::ColumnDef(d)
                if d.column_count == 1 && d.same_width && d.spacing == 0 && d.separator_type == 0 && d.widths.is_empty()
                    && d.gaps.is_empty() && d.direction == ColumnDirection::LeftToRight && d.column_type == ColumnType::Normal));
            for x in &p.controls {
                let Some(y) = written.next() else { return problem("control count") };
                if !same_options(x, y) { return problem(view::control_id(x).unwrap_or("field")); }
                if let (Some(left), Some(right)) = (story(x), story(y)) {
                    if view::rhwp_paras(source, left) != view::rhwp_paras(back, right)
                        || left.iter().zip(right).any(|(l, r)| l.controls.iter().zip(&r.controls).any(|(x, y)| !same_options(x, y))) {
                        return problem("header, footer or note content");
                    }
                }
            }
            if written.next().is_some() { return problem("control count"); }
        }
    }
    None
}

fn same_options(x: &Control, y: &Control) -> bool {
    match (x, y) {
        (Control::ColumnDef(x), Control::ColumnDef(y)) => x.column_count == y.column_count && x.column_type == y.column_type
            && x.direction == y.direction && x.same_width == y.same_width && x.spacing == y.spacing
            && x.widths == y.widths && x.gaps == y.gaps && x.proportional_widths == y.proportional_widths
            && x.separator_type == y.separator_type && x.separator_color == y.separator_color && x.separator_width == y.separator_width,
        (Control::Bookmark(x), Control::Bookmark(y)) => x.name == y.name,
        (Control::Field(x), Control::Field(y)) => x.ctrl_data_name.as_deref().unwrap_or_default() == y.ctrl_data_name.as_deref().unwrap_or_default()
            && x.field_type == y.field_type && x.command == y.command && x.field_id == y.field_id
            && x.properties == y.properties && x.extra_properties == y.extra_properties && x.memo_index == y.memo_index,
        (Control::Header(x), Control::Header(y)) => x.apply_to == y.apply_to && x.list_attr == y.list_attr
            && x.text_width == y.text_width && x.text_height == y.text_height && x.text_ref == y.text_ref && x.num_ref == y.num_ref,
        (Control::Footer(x), Control::Footer(y)) => x.apply_to == y.apply_to && x.list_attr == y.list_attr
            && x.text_width == y.text_width && x.text_height == y.text_height && x.text_ref == y.text_ref && x.num_ref == y.num_ref,
        (Control::Footnote(x), Control::Footnote(y)) => x.number == y.number && x.number_shape == y.number_shape
            && x.before_decoration_letter == y.before_decoration_letter && x.after_decoration_letter == y.after_decoration_letter,
        (Control::Endnote(x), Control::Endnote(y)) => x.number == y.number && x.number_shape == y.number_shape
            && x.before_decoration_letter == y.before_decoration_letter && x.after_decoration_letter == y.after_decoration_letter,
        (Control::AutoNumber(x), Control::AutoNumber(y)) => x.number_type == y.number_type && x.format == y.format
            && x.superscript == y.superscript && x.user_symbol == y.user_symbol && x.prefix_char == y.prefix_char && x.suffix_char == y.suffix_char,
        (Control::NewNumber(x), Control::NewNumber(y)) => x.number_type == y.number_type && x.number == y.number,
        (Control::PageNumberPos(x), Control::PageNumberPos(y)) => x.position == y.position && x.format == y.format
            && x.user_symbol == y.user_symbol && x.prefix_char == y.prefix_char && x.suffix_char == y.suffix_char && x.dash_char == y.dash_char,
        (Control::PageHide(x), Control::PageHide(y)) => x.hide_header == y.hide_header && x.hide_footer == y.hide_footer
            && x.hide_master_page == y.hide_master_page && x.hide_border == y.hide_border && x.hide_fill == y.hide_fill && x.hide_page_num == y.hide_page_num,
        (Control::Equation(x), Control::Equation(y)) => {
            let (a, b) = (&x.common, &y.common);
            x.script == y.script && x.font_size == y.font_size && x.font_name == y.font_name && x.color == y.color
                && x.version_info == y.version_info && x.baseline == y.baseline && x.attr == y.attr && x.eqedit == y.eqedit && x.unknown == y.unknown
                && a.width == b.width && a.height == b.height && a.treat_as_char == b.treat_as_char && a.description == b.description
                && a.horizontal_offset == b.horizontal_offset && a.vertical_offset == b.vertical_offset && a.z_order == b.z_order
                && a.margin.left == b.margin.left && a.margin.right == b.margin.right && a.margin.top == b.margin.top && a.margin.bottom == b.margin.bottom
        }
        _ => std::mem::discriminant(x) == std::mem::discriminant(y),
    }
}

fn refused_as_hwp(reason: &str) -> DltError {
    DltError::new(ErrorCode::UnsupportedOperation, format!("this HWPX cannot be saved as HWP: {reason}. Save it as .hwpx instead."))
}

/// The document of an HWPX file, as rhwp reads it.
pub fn read_hwpx(hwpx: &[u8]) -> DltResult<Document> {
    let mut doc = rhwp::parser::hwpx::parse_hwpx(hwpx).map_err(|e| DltError::invalid(format!("the HWPX file cannot be read: {e}")))?;
    // Prop=0 maps to 0x2800 in HWP. The dirty flag (bit 15) is independent.
    for c in doc.sections.iter_mut().flat_map(|s| &mut s.paragraphs).flat_map(|p| &mut p.controls) {
        if let Control::Field(f) = c {
            if f.field_type == FieldType::Hyperlink && matches!(f.properties, 0 | 0x8000) { f.properties |= 0x2800; }
        }
    }
    Ok(doc)
}

/// rhwp can insert a default column definition. Compare column settings separately.
pub fn difference(a: &Document, b: &Document) -> Option<String> {
    view::first_difference(&without_column_definitions(a), &without_column_definitions(b))
        .or_else(|| object_difference(a, b))
}

fn without_column_definitions(doc: &Document) -> view::DocView {
    let mut document = view::rhwp_view(doc);
    for section in &mut document.sections {
        for para in &mut section.paras {
            para.ctrls.retain(|ctrl| ctrl.id != "cold");
        }
    }
    document
}

/// Whether `bytes` is an HWPX file (a ZIP container).
pub fn is_hwpx(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

fn writer_error(format: &str, e: impl std::fmt::Display) -> DltError {
    DltError::new(ErrorCode::UnsupportedOperation, format!("the {format} writer refused the document: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_document_is_written_as_hwpx_with_the_same_text_and_table() {
        let (bytes, _) = crate::table_structure::tests::fixture(3, 3, Some((0, 0, 1, 1)));
        let hwpx = hwp_to_hwpx(&bytes).unwrap();
        assert!(is_hwpx(&hwpx));
        let source = edit::open_core(&bytes).unwrap();
        assert_eq!(difference(source.document(), &read_hwpx(&hwpx).unwrap()), None);
    }

    fn converted(input: &[u8]) -> inspect::Hwp5 {
        let hwpx = if is_hwpx(input) { input.to_vec() } else { hwp_to_hwpx(input).unwrap() };
        let out = hwpx_to_hwp(&hwpx).unwrap();
        let source = read_hwpx(&hwpx).unwrap();
        assert_eq!(difference(&source, edit::open_core(&out).unwrap().document()), None);
        let file = inspect::open(&out).unwrap();
        assert!(file.header.compressed());
        assert_eq!(file.declared_section_count().map(usize::from), Some(source.sections.len()));
        assert_eq!(file.section_paths().len(), source.sections.len());
        assert!(file.doc_info_consistency().is_empty());
        for i in 0..source.sections.len() {
            assert!(inspect::section_consistency(&file.records[&format!("/BodyText/Section{i}")]).is_empty());
        }
        file
    }

    #[test]
    fn gate_text_and_nested_table_survive_both_conversion_paths() {
        for source in [
            include_bytes!("../tests/fixtures/g01-text.hwpx").as_slice(), include_bytes!("../tests/fixtures/g01-text.hwp"),
            include_bytes!("../tests/fixtures/g02-table.hwpx"), include_bytes!("../tests/fixtures/g02-table.hwp"),
        ] {
            let saved = converted(source);
            let independent = view::inspect_view(&saved).unwrap();
            let paras = &independent.sections[0].paras;
            if paras[0].text.starts_with("DesignLLMTool") {
                assert_eq!(paras.len(), 18);
                assert!(paras.iter().any(|p| p.styles.len() >= 7));
            } else {
                let outer = paras.iter().flat_map(|p| &p.tables).next().unwrap();
                assert_eq!((outer.rows, outer.cols, outer.cells.len()), (4, 3, 12));
                let inner = outer.cells[11].paras.iter().flat_map(|p| &p.tables).next().unwrap();
                assert_eq!((inner.rows, inner.cols, inner.cells.len()), (2, 3, 5));
                assert!(inner.cells.iter().any(|c| c.col_span == 2));
                assert!(inner.cells.iter().any(|c| c.paras[0].text == "T2 r1c1"));
            }
        }
    }

    #[test]
    fn compressed_scripts_match_the_file_header_on_the_return_trip() {
        let h = converted(include_bytes!("../tests/fixtures/hello_world.hwp"));
        let version = crate::compressed::split(&h.streams["/Scripts/JScriptVersion"].raw).unwrap().0;
        assert_eq!(version, 1_u64.to_le_bytes());
        for path in ["/DocInfo", "/BodyText/Section0"] {
            let (plain, trailer) = crate::compressed::split(&h.streams[path].raw).unwrap();
            assert_eq!(trailer, crate::compressed::trailer(&plain));
        }
        assert_eq!(view::inspect_view(&h).unwrap().sections[0].paras[0].text, "Hello World!");
    }

    #[test]
    fn formatted_text_survives_both_readers() {
        let h = converted(include_bytes!("../../../../tests/hangul-oracle/shape/char_all.hwpx"));
        let doc = view::inspect_view(&h).unwrap();
        assert_eq!(doc.sections[0].paras.len(), 9);
        assert!(doc.sections[0].paras.iter().flat_map(|p| &p.styles).any(|(_, s)| s.bold));
    }

    #[test]
    fn a_table_in_the_first_paragraph_stays_in_one_section() {
        for merge in [None, Some((0, 0, 1, 1))] {
            let (bytes, _) = crate::table_structure::tests::fixture(2, 3, merge);
            let h = converted(&bytes);
            let doc = view::inspect_view(&h).unwrap();
            let table = &doc.sections[0].paras[0].tables[0];
            assert_eq!((table.rows, table.cols), (2, 3));
            assert_eq!(table.cells.len(), if merge.is_some() { 3 } else { 6 });
            assert_eq!(table.cells.last().unwrap().paras[0].text, "r1c2");
        }
    }

    #[test]
    fn pictures_keep_the_embedded_bytes_and_all_references() {
        let hwpx = include_bytes!("../../../../fixtures/_sources/rhwp/test-image.hwpx");
        let h = converted(hwpx);
        assert_eq!(h.ctrl_inventory()["gso "], 5);
        assert_eq!(h.bin_data_entries().len(), 1);
        assert_eq!(h.bin_data_payload(1).unwrap(), crate::bin_data::picture_bytes(&read_hwpx(hwpx).unwrap(), 1).unwrap());
    }

    #[test]
    fn a_cached_image_does_not_make_a_link_or_transform_safe() {
        let mut doc = read_hwpx(include_bytes!("../../../../fixtures/_sources/rhwp/test-image.hwpx")).unwrap();
        for linked in [true, false] {
            let p = &mut doc.sections[0].paragraphs[0];
            let Control::Picture(pic) = p.controls.last_mut().unwrap() else { panic!("expected a picture") };
            pic.image_attr.external_path = linked.then(|| "other.bmp".into());
            pic.shape_attr.horz_flip = !linked;
            let err = check_paragraphs(&doc, &doc.sections[0].paragraphs, Place::Body).unwrap_err();
            assert!(err.message.contains(if linked { "external" } else { "flipped" }));
        }
    }

    #[test]
    fn bookmarks_and_hyperlink_targets_survive_the_return_trip() {
        let bookmark = converted(include_bytes!("../tests/fixtures/bookmark.hwp"));
        assert_eq!(bookmark.ctrl_inventory()["bokm"], 1);
        let links = converted(include_bytes!("../tests/fixtures/hangul_links_long_table.hwp"));
        let view = view::inspect_view(&links).unwrap();
        let field = view.sections[0].paras.iter().flat_map(|p| &p.ctrls).find_map(|c| c.field.as_ref()).unwrap();
        assert_eq!((field.command.as_str(), field.properties), ("https://example.com/", 0x2800));
    }

    #[test]
    fn an_extra_field_parameter_cannot_disappear_during_conversion() {
        let input = hwp_to_hwpx(include_bytes!("../tests/fixtures/hangul_links_long_table.hwp")).unwrap();
        let mut doc = read_hwpx(&input).unwrap();
        let paras = &mut doc.sections[0].paragraphs;
        let field = paras.iter_mut().flat_map(|p| &mut p.controls).find_map(|c| match c {
            Control::Field(f) if f.field_type == FieldType::Hyperlink => Some(f),
            _ => None,
        }).unwrap();
        field.parameters.items.push(Parameter::Integer { name: Some("Custom".into()), value: 17 });
        assert!(check_paragraphs(&doc, &doc.sections[0].paragraphs, Place::Body).unwrap_err().message.contains("parameters"));
    }

    #[test]
    fn a_note_keeps_its_body_and_automatic_number() {
        let h = converted(include_bytes!("../../hwpx/tests/fixtures/page_stories/fn_one.hwpx"));
        assert_eq!(h.ctrl_inventory()["fn  "], 1);
        assert_eq!(h.ctrl_inventory()["atno"], 1);
    }

    #[test]
    fn gate_headers_page_number_and_notes_survive_both_paths() {
        for bytes in [include_bytes!("../tests/fixtures/g03-headfoot-notes.hwpx").as_slice(), include_bytes!("../tests/fixtures/g03-headfoot-notes.hwp")] {
            let h = converted(bytes);
            let counts = h.ctrl_inventory();
            assert_eq!((counts["head"], counts["pgnp"], counts["fn  "], counts["en  "], counts["atno"]), (2, 1, 1, 1, 2));
            assert!(!counts.contains_key("foot"));
            let records = &h.records["/BodyText/Section0"];
            let headers: Vec<_> = records.iter().filter(|r| r.tag == inspect::TAG_CTRL_HEADER && r.payload.starts_with(b"daeh"))
                .map(|r| r.payload[4]).collect();
            assert_eq!(headers, [0, 1]);
            assert!(records.iter().any(|r| r.tag == inspect::TAG_CTRL_HEADER && r.payload == b"pngp\0\x05\0\0\0\0\0\0\0\0-\0"));
            let text: String = records.iter().filter(|r| r.tag == inspect::TAG_PARA_TEXT).flat_map(|r| inspect::text_units(&r.payload))
                .filter_map(|u| match u { inspect::TextUnit::Char(c) => Some(c), _ => None }).collect();
            for part in ["머리말 - DesignLLMTool 샘플", "꼬리말 - 하단 문구", "각주 내용 텍스트", "미주 내용 텍스트"] {
                assert!(text.contains(part));
            }
        }
    }

    #[test]
    fn header_and_footer_counters_hiding_and_restart_are_preserved() {
        for bytes in [include_bytes!("../../hwpx/tests/fixtures/page_stories/hf_fields.hwpx").as_slice(),
            include_bytes!("../../hwpx/tests/fixtures/page_stories/hf_fields.hwp")] {
            let h = converted(bytes);
            let fields = h.ctrl_inventory();
            assert_eq!((fields["head"], fields["foot"], fields["atno"]), (1, 1, 3));
            assert_eq!(h.records["/BodyText/Section0"].iter().filter_map(stored_number).collect::<Vec<_>>(), [1, 1, 1]);
        }
        let hidden = converted(include_bytes!("../../hwpx/tests/fixtures/page_stories/hf_hiding.hwpx"));
        assert_eq!(hidden.ctrl_inventory()["pghd"], 2);
        let restart = converted(include_bytes!("../../hwpx/tests/fixtures/page_stories/pn_new-num-mid.hwpx"));
        assert_eq!(restart.ctrl_inventory()["nwno"], 1);
        let notes = converted(include_bytes!("../../hwpx/tests/fixtures/page_stories/en_sections_section.hwpx"));
        assert_eq!((notes.section_paths().len(), notes.ctrl_inventory()["en  "]), (2, 2));
    }

    #[test]
    fn gate_layout_preserves_both_sections_and_the_column_break() {
        for bytes in [include_bytes!("../tests/fixtures/g05-layout.hwpx").as_slice(), include_bytes!("../tests/fixtures/g05-layout.hwp")] {
            let h = converted(bytes);
            let doc = view::inspect_view(&h).unwrap();
            assert_eq!(doc.sections.len(), 2);
            for (i, s) in doc.sections.iter().enumerate() {
                let page = s.page.as_ref().unwrap();
                assert_eq!((page.landscape, page.width, page.height), (true, 84188, 59528));
                assert_eq!((page.margin_left, page.margin_right, page.margin_top, page.margin_bottom), (5669, 5669, 5669, 5669));
                assert_eq!((page.margin_header, page.margin_footer, page.margin_gutter), (4252, 4252, 0));
                assert_eq!(s.paras.len(), [1, 8][i]);
                let records = &h.records[&format!("/BodyText/Section{i}")];
                assert!(records.iter().any(|r| r.tag == inspect::TAG_CTRL_HEADER && r.payload.starts_with(b"dloc\x04\x10")));
            }
            assert_eq!(doc.sections[1].paras[6].text, "단 나누기 뒤 문단");
            let p = h.records["/BodyText/Section1"].iter().filter(|r| r.tag == inspect::TAG_PARA_HEADER).nth(6).unwrap();
            assert_eq!(inspect::para_header(&p.payload).unwrap().break_type, 8);
        }
    }

    #[test]
    fn a_second_section_keeps_its_own_orientation_and_two_columns() {
        let h = converted(include_bytes!("../tests/fixtures/g05-two-columns.hwpx"));
        let doc = view::inspect_view(&h).unwrap();
        assert!(doc.sections[0].page.as_ref().unwrap().landscape);
        let page = doc.sections[1].page.as_ref().unwrap();
        assert_eq!((page.landscape, page.width, page.height, page.margin_left), (false, 59528, 84188, 6100));
        assert!(h.records["/BodyText/Section1"].iter().any(|r| r.tag == inspect::TAG_CTRL_HEADER && r.payload.starts_with(b"dloc\x08\x10\x6e\x04")));
    }

    #[test]
    fn a_change_to_a_note_in_the_last_section_is_detected() {
        let source = read_hwpx(include_bytes!("../../hwpx/tests/fixtures/page_stories/en_sections_section.hwpx")).unwrap();
        let mut changed = source.clone();
        let note = changed.sections[1].paragraphs.iter_mut().flat_map(|p| &mut p.controls)
            .find_map(|c| if let Control::Endnote(n) = c { Some(n) } else { None }).unwrap();
        note.paragraphs[0].text.clear();
        assert!(difference(&source, &changed).unwrap().contains("section 1"));
    }

    #[test]
    fn gate_filled_click_here_spans_the_link_and_preserves_its_name() {
        for bytes in [include_bytes!("../tests/fixtures/g06-fields-review.hwpx").as_slice(), include_bytes!("../tests/fixtures/g06-fields-review.hwp")] {
            let h = converted(bytes);
            let counts = h.ctrl_inventory();
            assert_eq!((counts["%clk"], counts["%hlk"], counts.len()), (1, 1, 4));
            let records = &h.records["/BodyText/Section0"];
            let click = records.iter().find(|r| r.tag == inspect::TAG_CTRL_HEADER && r.payload.starts_with(b"klc%")).unwrap();
            assert_eq!(&click.payload[4..9], &[1, 128, 0, 0, 9]);
            assert_eq!(inspect::utf16_at(&click.payload, 9).unwrap(), Field::build_clickhere_command("이름을 입력하세요", "메모"));
            let data = records.iter().find(|r| r.tag == tags::HWPTAG_CTRL_DATA).unwrap();
            assert_eq!(inspect::utf16_at(&data.payload, 10).unwrap(), "fld_name");
            let doc = view::inspect_view(&h).unwrap();
            let p = &doc.sections[0].paras[2];
            assert_eq!(p.text, "링크: 예제 링크홍길동");
            assert_eq!((p.ctrls[0].pos, &p.marks[..]), (4, &[(4, 9), (4, 12)][..]));
            let link = p.ctrls[0].field.as_ref().unwrap();
            assert_eq!((link.command.as_str(), link.properties), ("https://example.com/", 0xa800));
        }
    }

    #[test]
    fn verified_inline_equation_and_embedded_png_survive() {
        let bytes = include_bytes!("../tests/fixtures/g04-png-equation.hwpx");
        let native = hwpx_to_hwp(bytes).unwrap();
        for h in [converted(bytes), converted(&native)] {
            assert_eq!((h.ctrl_inventory()["eqed"], h.ctrl_inventory()["gso "]), (1, 1));
            assert_eq!(h.bin_data_payload(1).unwrap().len(), 405);
            let eq = h.records["/BodyText/Section0"].iter().find(|r| r.tag == tags::HWPTAG_EQEDIT).unwrap();
            assert_eq!(inspect::utf16_at(&eq.payload, 4).unwrap(), "E = mc^2 + {alpha} over {beta}");
        }
    }

    #[test]
    fn unverified_drawings_are_refused() {
        let core = edit::open_core(include_bytes!("../tests/fixtures/draw_text.hwp")).unwrap();
        let hwpx = rhwp::serializer::serialize_hwpx_with_report(core.document()).unwrap().into_bytes();
        let error = hwpx_to_hwp(&hwpx).unwrap_err();
        assert_eq!(error.code, ErrorCode::UnsupportedOperation);
        assert!(error.message.contains("unverified section element"), "{error}");
    }

    #[test]
    fn a_click_here_cannot_lose_its_parameters_or_end_marker() {
        let mut doc = read_hwpx(include_bytes!("../tests/fixtures/g06-fields-review.hwpx")).unwrap();
        doc.sections[0].paragraphs[2].orphan_field_ends.clear();
        let open = rhwp::serializer::serialize_hwpx_with_report(&doc).unwrap().into_bytes();
        assert!(hwpx_to_hwp(&open).unwrap_err().message.contains("unmatched field"));
        let mut doc = read_hwpx(include_bytes!("../tests/fixtures/g06-fields-review.hwpx")).unwrap();
        let Control::Field(f) = &mut doc.sections[0].paragraphs[1].controls[0] else { panic!() };
        f.parameters.items.push(Parameter::Integer { name: Some("Custom".into()), value: 9 });
        assert!(check_paragraphs(&doc, &doc.sections[0].paragraphs, Place::Body).unwrap_err().message.contains("ClickHere"));
    }
}
