use super::*;
use designllm_package::xml::{self, Splice};
use roxmltree::{Document, Node};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const STYLES: &str = "xl/styles.xml";
const ORDER: &[&str] = &["numFmts", "fonts", "fills", "borders", "cellStyleXfs", "cellXfs", "cellStyles", "dxfs", "tableStyles", "colors", "extLst"];

fn doc(bytes: &[u8]) -> DltResult<Document<'_>> {
    Document::parse(std::str::from_utf8(bytes).map_err(invalid)?).map_err(invalid)
}
fn child<'a>(node: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    node.children().find(|n| n.has_tag_name((NS, name)))
}
fn record<'a>(root: Node<'a, 'a>, group: &str, index: usize) -> DltResult<Node<'a, 'a>> {
    child(root, group).and_then(|n| n.children().filter(Node::is_element).nth(index))
        .ok_or_else(|| invalid(format!("missing {group} record {index}")))
}
fn attr_index(node: Node<'_, '_>, name: &str) -> DltResult<usize> {
    node.attribute(name).unwrap_or("0").parse().map_err(invalid)
}

pub(super) type Bounds = ((i32, i32), (i32, i32));

pub(super) fn target(id: &str) -> DltResult<(usize, Bounds)> {
    let (sheet, range) = id.split_once('!').ok_or_else(|| invalid("use a cell or range such as 1!A1:B2"))?;
    let sheet = sheet.parse::<usize>().ok().and_then(|s| s.checked_sub(1)).ok_or_else(|| invalid("invalid sheet number"))?;
    let (a, b) = range.split_once(':').unwrap_or((range, range));
    let (a, b) = (sheet::coordinate(a)?, sheet::coordinate(b)?);
    if a.0 > b.0 || a.1 > b.1 { return Err(invalid("range endpoints are reversed")); }
    if i64::from(b.0 - a.0 + 1) * i64::from(b.1 - a.1 + 1) > 100_000 {
        return Err(invalid("style range exceeds 100000 cells"));
    }
    Ok((sheet, (a, b)))
}

fn ensure_collections(bytes: &mut Vec<u8>) -> DltResult<()> {
    for (name, item) in [
        ("fonts", "<font><sz val=\"11\"/><name val=\"Calibri\"/></font>"),
        ("fills", "<fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill>"),
        ("borders", "<border/>"),
        ("cellStyleXfs", "<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/>"),
        ("cellXfs", "<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>"),
    ] {
        let d = doc(bytes)?;
        let root = d.root_element();
        if child(root, name).is_some() { continue; }
        let rank = ORDER.iter().position(|v| *v == name).ok_or_else(|| invalid("unknown stylesheet collection"))?;
        let before = root.children().filter(Node::is_element).find(|n| ORDER.iter().position(|v| *v == n.tag_name().name()).is_some_and(|i| i > rank)).map(|n| n.range().start);
        let count = if name == "fills" { 2 } else { 1 };
        let insert = xml::insert_child(bytes, &root.range(), before, &format!("<{name} xmlns=\"{NS}\" count=\"{count}\">{item}</{name}>"))?;
        *bytes = xml::apply_checked(bytes, vec![insert])?;
    }
    Ok(())
}

// Work on a temporary copy of the stylesheet, then append the resulting record if needed.
fn change_child(bytes: &mut Vec<u8>, group: &str, index: usize, name: &str, replacement: Option<&str>) -> DltResult<()> {
    let d = doc(bytes)?;
    let parent = record(d.root_element(), group, index)?;
    let mut edits: Vec<Splice> = parent.children().filter(|n| n.has_tag_name((NS, name))).map(|n| xml::remove_element(&n.range())).collect();
    if let Some(fragment) = replacement {
        let order: &[&str] = match group {
            "borders" => &["start", "end", "left", "right", "top", "bottom", "diagonal", "vertical", "horizontal", "extLst"],
            "cellXfs" => &["alignment", "protection", "extLst"],
            _ => &["extLst"],
        };
        let rank = order.iter().position(|v| *v == name).unwrap_or(0);
        let before = parent.children().filter(Node::is_element).find(|n| n.tag_name().name() != name && order.iter().position(|v| *v == n.tag_name().name()).is_some_and(|i| i > rank)).map(|n| n.range().start);
        edits.push(xml::insert_child(bytes, &parent.range(), before, fragment)?);
    }
    *bytes = xml::apply(bytes, edits)?;
    Ok(())
}
fn set_attr(bytes: &mut Vec<u8>, group: &str, index: usize, name: &str, value: &str) -> DltResult<()> {
    let d = doc(bytes)?;
    let node = record(d.root_element(), group, index)?;
    let edit = xml::set_attribute(bytes, &node.range(), name, value)?;
    *bytes = xml::apply(bytes, vec![edit])?;
    Ok(())
}
fn append_record(original: &mut Vec<u8>, modified: &[u8], group: &str, index: usize) -> DltResult<usize> {
    let md = doc(modified)?;
    let item = record(md.root_element(), group, index)?;
    let fragment = std::str::from_utf8(&modified[item.range()]).map_err(invalid)?;
    let d = doc(original)?;
    let parent = child(d.root_element(), group).ok_or_else(|| invalid("missing style collection"))?;
    let records: Vec<_> = parent.children().filter(Node::is_element).collect();
    if let Some(i) = records.iter().position(|n| &original[n.range()] == fragment.as_bytes()) { return Ok(i); }
    let count = records.len();
    let insert = xml::insert_child(original, &parent.range(), None, fragment)?;
    let update = xml::set_attribute(original, &parent.range(), "count", &(count + 1).to_string())?;
    *original = xml::apply_checked(original, vec![insert, update])?;
    Ok(count)
}
fn color(value: &str) -> DltResult<String> {
    let c = designllm_contracts::color::parse_css(value).ok_or_else(|| invalid("color must be #RRGGBB or #RRGGBBAA"))?;
    Ok(format!("{:02X}{:02X}{:02X}{:02X}", c.a, c.r, c.g, c.b))
}
fn leaf(name: &str, attr: &str, value: &str) -> DltResult<String> {
    Ok(format!("<{name} xmlns=\"{NS}\" {attr}=\"{}\"/>", xml::escape_attr(value)?))
}
/// The attributes of a colour element: `rgb` for `#RRGGBB`, `theme` and `tint` for `theme:<index>:<tint>` (the tint as Excel
/// writes it, and no attribute when it is `0`), and `indexed` for `indexed:<index>`.
fn colour_attrs(value: &str) -> DltResult<String> {
    if let Some(rest) = value.strip_prefix("theme:") {
        let (index, tint) = rest.split_once(':').ok_or_else(|| invalid("a theme colour is theme:<index>:<tint>"))?;
        let index: u8 = index.parse().ok().filter(|i| *i <= 9).ok_or_else(|| invalid("theme index must be 0 to 9"))?;
        let number: f64 = tint.parse().map_err(|_| invalid("theme tint must be a number"))?;
        if !number.is_finite() || !(-1.0..=1.0).contains(&number) {
            return Err(invalid("theme tint must be between -1 and 1"));
        }
        return Ok(if tint == "0" { format!("theme=\"{index}\"") } else { format!("theme=\"{index}\" tint=\"{}\"", xml::escape_attr(tint)?) });
    }
    if let Some(index) = value.strip_prefix("indexed:") {
        let index: u32 = index.parse().map_err(|_| invalid("indexed colour must be a number"))?;
        return Ok(format!("indexed=\"{index}\""));
    }
    Ok(format!("rgb=\"{}\"", xml::escape_attr(&color(value)?)?))
}

fn styled_xf(styles: &mut Vec<u8>, xf_index: usize, patch: &StylePatch) -> DltResult<usize> {
    use StyleField as F;
    let supported = [F::Bold, F::Italic, F::Underline, F::Strikethrough, F::FontFamily, F::FontSize, F::Color, F::Fill, F::Align, F::VerticalAlign, F::Stroke, F::StrokeWidth];
    if let Some(field) = patch.fields().iter().find(|f| !supported.contains(f)) {
        return Err(DltError::unsupported(format!("workbook style field {}", field.name())));
    }
    let defaults = Style::default();
    let touched = |f| patch.fields().contains(&f);
    let d = doc(styles)?;
    let xf = record(d.root_element(), "cellXfs", xf_index)?;
    let (font_id, fill_id, border_id) = (attr_index(xf, "fontId")?, attr_index(xf, "fillId")?, attr_index(xf, "borderId")?);
    let mut work = styles.clone();
    let mut ids = Vec::new();
    if [F::Bold, F::Italic, F::Underline, F::Strikethrough, F::FontFamily, F::FontSize, F::Color].into_iter().any(touched) {
        for (field, name, value) in [(F::Bold, "b", patch.bold.unwrap_or(false)), (F::Italic, "i", patch.italic.unwrap_or(false)), (F::Underline, "u", patch.underline.unwrap_or(false)), (F::Strikethrough, "strike", patch.strikethrough.unwrap_or(false))] {
            if touched(field) { change_child(&mut work, "fonts", font_id, name, value.then(|| format!("<{name} xmlns=\"{NS}\"/>")).as_deref())?; }
        }
        if touched(F::FontFamily) {
            change_child(&mut work, "fonts", font_id, "name", Some(&leaf("name", "val", patch.font_family.as_deref().unwrap_or(&defaults.font_family))?))?;
            change_child(&mut work, "fonts", font_id, "scheme", None)?;
        }
        if touched(F::FontSize) {
            let size = patch.font_size.unwrap_or(defaults.font_size);
            if size <= 0 || size > 409 * EMU_PER_PT { return Err(invalid("font size must be greater than zero and at most 409 points")); }
            change_child(&mut work, "fonts", font_id, "sz", Some(&leaf("sz", "val", &(size as f64 / EMU_PER_PT as f64).to_string())?))?;
        }
        if touched(F::Color) { change_child(&mut work, "fonts", font_id, "color", Some(&format!("<color xmlns=\"{NS}\" {}/>", colour_attrs(patch.color.as_deref().unwrap_or(&defaults.color))?)))?; }
        ids.push(("fontId", append_record(styles, &work, "fonts", font_id)?));
    }
    if touched(F::Fill) {
        work = styles.clone();
        let value = patch.fill.as_deref().unwrap_or(&defaults.fill);
        let fill = if value == "none" { "<patternFill patternType=\"none\"/>".to_string() } else { format!("<patternFill patternType=\"solid\"><fgColor {}/><bgColor indexed=\"64\"/></patternFill>", colour_attrs(value)?) };
        change_child(&mut work, "fills", fill_id, "gradientFill", None)?;
        change_child(&mut work, "fills", fill_id, "patternFill", Some(&format!("<patternFill xmlns=\"{NS}\"{}", fill.trim_start_matches("<patternFill"))))?;
        ids.push(("fillId", append_record(styles, &work, "fills", fill_id)?));
    }
    if touched(F::Stroke) || touched(F::StrokeWidth) {
        work = styles.clone();
        let width = patch.stroke_width.unwrap_or(defaults.stroke_width);
        if touched(F::StrokeWidth) && width < 0 { return Err(invalid("stroke_width cannot be negative")); }
        for side in ["left", "right", "top", "bottom"] {
            let d = doc(&work)?;
            let border = record(d.root_element(), "borders", border_id)?;
            let old_side = child(border, side);
            let old_style = old_side.and_then(|n| n.attribute("style")).unwrap_or("thin").to_owned();
            let old_color = old_side.and_then(|n| child(n, "color")).map(|n| std::str::from_utf8(&work[n.range()]).map(str::to_owned)).transpose().map_err(invalid)?;
            let stroke = patch.stroke.as_deref().unwrap_or(&defaults.stroke);
            let line = if touched(F::StrokeWidth) { if width == 0 { "none" } else if width > EMU_PER_PT { "medium" } else { "thin" } } else { &old_style };
            let color_xml = if touched(F::Stroke) { if stroke == "none" { String::new() } else { format!("<color rgb=\"{}\"/>", color(stroke)?) } } else { old_color.unwrap_or_default() };
            let fragment = if line == "none" || (touched(F::Stroke) && stroke == "none") { format!("<{side} xmlns=\"{NS}\"/>") } else { format!("<{side} xmlns=\"{NS}\" style=\"{line}\">{color_xml}</{side}>") };
            change_child(&mut work, "borders", border_id, side, Some(&fragment))?;
        }
        ids.push(("borderId", append_record(styles, &work, "borders", border_id)?));
    }
    work = styles.clone();
    for (name, id) in ids { set_attr(&mut work, "cellXfs", xf_index, name, &id.to_string())?; set_attr(&mut work, "cellXfs", xf_index, match name { "fontId" => "applyFont", "fillId" => "applyFill", _ => "applyBorder" }, "1")?; }
    if touched(F::Align) || touched(F::VerticalAlign) {
        let d = doc(&work)?;
        let xf = record(d.root_element(), "cellXfs", xf_index)?;
        if child(xf, "alignment").is_none() { change_child(&mut work, "cellXfs", xf_index, "alignment", Some(&format!("<alignment xmlns=\"{NS}\"/>")))?; }
        for (field, name, val) in [
            (F::Align, "horizontal", patch.align.as_deref().unwrap_or(&defaults.align)),
            (F::VerticalAlign, "vertical", match patch.vertical_align { Some(VerticalAlign::Top) => "top", Some(VerticalAlign::Middle) => "center", _ => "bottom" }),
        ] {
            if touched(field) {
                if field == F::Align && !matches!(val, "left" | "center" | "right" | "justify") { return Err(invalid("invalid horizontal alignment")); }
                let d = doc(&work)?;
                let xf = record(d.root_element(), "cellXfs", xf_index)?;
                let alignment = child(xf, "alignment").ok_or_else(|| invalid("missing cell alignment element"))?;
                let edit = xml::set_attribute(&work, &alignment.range(), name, val)?;
                work = xml::apply(&work, vec![edit])?;
            }
        }
        set_attr(&mut work, "cellXfs", xf_index, "applyAlignment", "1")?;
    }
    append_record(styles, &work, "cellXfs", xf_index)
}

pub(super) fn apply(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32)), patch: &StylePatch) -> DltResult<()> {
    apply_with(pkg, part, range, |styles, old| styled_xf(styles, old, patch))
}

pub(super) fn set_index(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32)), index: usize) -> DltResult<()> {
    apply_with(pkg, part, range, |styles, _| {
        record(doc(styles)?.root_element(), "cellXfs", index)?;
        Ok(index)
    })
}

/// Inherited format for a newly inserted, still-empty cell; the structural edit already checked its permission.
pub(super) fn set_index_for_insert(pkg: &mut Package, part: &str, pos: (i32, i32), index: usize) -> DltResult<()> {
    let document = sheet::document(pkg.part(part)?)?;
    let address = format!("{}{}", number_to_column(pos.1).ok_or_else(|| invalid("invalid column"))?, pos.0);
    if document.descendants().any(|node| node.has_tag_name((NS, "c")) && node.attribute("r") == Some(address.as_str())) {
        return Err(invalid("inserted formatting would overwrite an existing cell"));
    }
    apply_with_inner(pkg, part, (pos, pos), true, |styles, _| {
        record(doc(styles)?.root_element(), "cellXfs", index)?;
        Ok(index)
    })
}

/// Keeps a cell's previous protection while retaining the format written by a permitted pivot edit.
pub(super) fn restore_pivot_protection(pkg: &mut Package, part: &str, pos: (i32, i32), previous: usize) -> DltResult<()> {
    apply_with(pkg, part, (pos, pos), |styles, current| {
        let (xf_id, applied, protection) = {
            let d = doc(styles)?;
            let old = record(d.root_element(), "cellXfs", previous)?;
            let protection = child(old, "protection").map(|n| std::str::from_utf8(&styles[n.range()]).map(str::to_owned).map_err(invalid)).transpose()?;
            (old.attribute("xfId").unwrap_or("0").to_owned(), old.attribute("applyProtection").map(str::to_owned), protection)
        };
        let mut work = styles.clone();
        set_attr(&mut work, "cellXfs", current, "xfId", &xf_id)?;
        if let Some(applied) = applied { set_attr(&mut work, "cellXfs", current, "applyProtection", &applied)?; }
        else {
            let range = record(doc(&work)?.root_element(), "cellXfs", current)?.range();
            if let Some(edit) = crate::filter::remove_attribute(&work, &range, "applyProtection")? { work = xml::apply(&work, vec![edit])?; }
        }
        change_child(&mut work, "cellXfs", current, "protection", protection.as_deref())?;
        let restored = append_record(styles, &work, "cellXfs", current)?;
        if !crate::protect::same_style_protection(styles, previous, restored)? { return Err(invalid("could not preserve pivot cell protection")); }
        Ok(restored)
    })
}

/// Line styles Excel treats as heavier than thin.
fn heavy(style: &str) -> bool {
    matches!(style, "medium" | "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" | "thick" | "double")
}

fn edge_style(styles: &[u8], border_id: usize, side: &str) -> DltResult<String> {
    let d = doc(styles)?;
    let border = record(d.root_element(), "borders", border_id)?;
    Ok(child(border, side).and_then(|n| n.attribute("style")).unwrap_or("none").to_owned())
}

/// Excel stores a literal ₩ in a number format as `"₩"`; an unquoted ₩ reads back as `!₩`.
fn quote_won(code: &str) -> String {
    let mut out = String::with_capacity(code.len() + 2);
    let (mut quoted, mut escaped, mut bracketed) = (false, false, false);
    for ch in code.chars() {
        if escaped { escaped = false; out.push(ch); continue; }
        match ch {
            '"' => { quoted = !quoted; out.push(ch); }
            '\\' if !quoted => { escaped = true; out.push(ch); }
            '[' if !quoted => { bracketed = true; out.push(ch); }
            ']' if !quoted => { bracketed = false; out.push(ch); }
            '₩' if !quoted && !bracketed => out.push_str("\"₩\""),
            _ => out.push(ch),
        }
    }
    out
}

/// `(thickTop, thickBot)` of a cell style: a thick or double top line, and a medium or heavier bottom line.
fn xf_edges(styles: &Document<'_>, index: usize) -> DltResult<(bool, bool)> {
    let border = attr_index(record(styles.root_element(), "cellXfs", index)?, "borderId")?;
    let border = record(styles.root_element(), "borders", border)?;
    let top = child(border, "top").and_then(|n| n.attribute("style")).unwrap_or("none");
    let bottom = child(border, "bottom").and_then(|n| n.attribute("style")).unwrap_or("none");
    Ok((matches!(top, "thick" | "double"), heavy(bottom)))
}

/// Excel's row marks for medium, thick and double lines (base workbook, 17 pt default row): the row above a medium
/// or heavier bottom line gets `thickBot`, the row below a thick or double top line gets `thickTop`, and a row
/// with either flag gets an automatic height of the default plus 0.5 pt unless its height is custom.
pub(super) fn border_rows(pkg: &mut Package, part: &str, rows: (i32, i32)) -> DltResult<()> {
    if !pkg.has_part(STYLES) { return Ok(()); }
    let styles = pkg.part(STYLES)?.to_vec();
    let sheet = pkg.part(part)?.to_vec();
    let sheet_doc = doc(&sheet)?;
    let root = sheet_doc.root_element();
    let default_height = child(root, "sheetFormatPr").and_then(|n| n.attribute("defaultRowHeight")).and_then(|v| v.parse::<f64>().ok()).unwrap_or(15.0);
    let auto_height = default_height + 0.5;
    let style_doc = doc(&styles)?;
    let data = child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
    let mut edits = Vec::new();
    // Only rows that exist can hold a bordered cell, so the rows outside the sheet's data are never visited.
    for row in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let index: i32 = row.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
        if index < rows.0 || index > rows.1 { continue; }
        let (mut thick_top, mut thick_bot) = (false, false);
        for cell in row.children().filter(|c| c.has_tag_name((NS, "c"))) {
            let xf: usize = cell.attribute("s").unwrap_or("0").parse().map_err(invalid)?;
            let (top, bottom) = xf_edges(&style_doc, xf)?;
            thick_top |= top;
            thick_bot |= bottom;
        }
        if !thick_top && !thick_bot { continue; }
        let mut attrs: Vec<(&str, String)> = Vec::new();
        if thick_top { attrs.push(("thickTop", "1".to_owned())); }
        if thick_bot { attrs.push(("thickBot", "1".to_owned())); }
        if !matches!(row.attribute("customHeight"), Some("1" | "true")) {
            let height = row.attribute("ht").and_then(|v| v.parse::<f64>().ok()).unwrap_or(default_height).max(auto_height);
            attrs.push(("ht", height.to_string()));
        }
        // The row's start tag is edited on a copy of the row, which is then spliced back over the original row.
        let mut updated = sheet[row.range()].to_vec();
        for (name, value) in attrs {
            let edit = xml::set_attribute(&updated, &(0..updated.len()), name, &value)?;
            updated = xml::apply(&updated, vec![edit])?;
        }
        edits.push(Splice { range: row.range(), replacement: updated });
    }
    if edits.is_empty() { return Ok(()); }
    pkg.set_part(part, xml::apply_checked(&sheet, edits)?)
}

pub(super) fn borders(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32)), preset: BorderPreset, colour: Option<&str>) -> DltResult<()> {
    let colour = colour.map(color).transpose()?;
    let ((top, left), (bottom, right)) = range;
    // Excel's range presets (all, outside, none) keep a shared medium or thick line and only replace thin or no line.
    // Thick outside and the single-side presets replace it.
    let keeps_heavy = matches!(preset, BorderPreset::All | BorderPreset::Outside | BorderPreset::None);
    let line = if preset == BorderPreset::ThickOutside { "thick" } else { "thin" };
    let color_xml = colour.as_ref().map_or_else(|| "<color auto=\"1\"/>".to_owned(), |c| format!("<color rgb=\"{c}\"/>"));
    // Both cells of a shared edge get the same line, as Excel writes it.
    let edge = |name: &str| if preset == BorderPreset::None { format!("<{name} xmlns=\"{NS}\"/>") } else { format!("<{name} xmlns=\"{NS}\" style=\"{line}\">{color_xml}</{name}>") };
    for side in ["left", "right", "top", "bottom"] {
        let target = match (preset, side) {
            (BorderPreset::All | BorderPreset::None, _) => Some(range),
            (BorderPreset::Outside | BorderPreset::ThickOutside | BorderPreset::Left, "left") => Some(((top, left), (bottom, left))),
            (BorderPreset::Outside | BorderPreset::ThickOutside | BorderPreset::Right, "right") => Some(((top, right), (bottom, right))),
            (BorderPreset::Outside | BorderPreset::ThickOutside | BorderPreset::Top, "top") => Some(((top, left), (top, right))),
            (BorderPreset::Outside | BorderPreset::ThickOutside | BorderPreset::Bottom, "bottom") => Some(((bottom, left), (bottom, right))),
            _ => None,
        };
        let Some(target) = target else { continue };
        apply_with(pkg, part, target, |styles, old| {
            let d = doc(styles)?;
            let border_id = attr_index(record(d.root_element(), "cellXfs", old)?, "borderId")?;
            if keeps_heavy && heavy(&edge_style(styles.as_slice(), border_id, side)?) { return Ok(old); }
            let mut work = styles.clone();
            change_child(&mut work, "borders", border_id, side, Some(&edge(side)))?;
            let new_border = append_record(styles, &work, "borders", border_id)?;
            work = styles.clone();
            set_attr(&mut work, "cellXfs", old, "borderId", &new_border.to_string())?;
            set_attr(&mut work, "cellXfs", old, "applyBorder", "1")?;
            append_record(styles, &work, "cellXfs", old)
        })?;
        let neighbour = match side {
            "left" if left > 1 => Some((((top, left - 1), (bottom, left - 1)), "right")),
            "right" if right < 16_384 => Some((((top, right + 1), (bottom, right + 1)), "left")),
            "top" if top > 1 => Some((((top - 1, left), (top - 1, right)), "bottom")),
            "bottom" if bottom < 1_048_576 => Some((((bottom + 1, left), (bottom + 1, right)), "top")),
            _ => None,
        };
        if let Some((neighbour, opposite)) = neighbour {
            apply_with(pkg, part, neighbour, |styles, old| {
                let d = doc(styles)?;
                let border_id = attr_index(record(d.root_element(), "cellXfs", old)?, "borderId")?;
                // A thick outside border keeps a medium or thick line the neighbouring cell already has (Excel does, as in BD08).
                let keep = keeps_heavy || preset == BorderPreset::ThickOutside;
                if keep && heavy(&edge_style(styles.as_slice(), border_id, opposite)?) { return Ok(old); }
                let mut work = styles.clone();
                change_child(&mut work, "borders", border_id, opposite, Some(&edge(opposite)))?;
                let new_border = append_record(styles, &work, "borders", border_id)?;
                work = styles.clone();
                set_attr(&mut work, "cellXfs", old, "borderId", &new_border.to_string())?;
                set_attr(&mut work, "cellXfs", old, "applyBorder", "1")?;
                append_record(styles, &work, "cellXfs", old)
            })?;
        }
    }
    border_rows(pkg, part, ((top - 1).max(1), (bottom + 1).min(1_048_576)))
}

pub(super) fn clear_formats(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32))) -> DltResult<()> {
    apply_with(pkg, part, range, |styles, old| {
        let d = doc(styles)?;
        let root = d.root_element();
        let normal = child(root, "cellStyles").and_then(|n| n.children().find(|n| n.attribute("builtinId") == Some("0") || n.attribute("name") == Some("Normal")));
        let normal_id = normal.map(|n| attr_index(n, "xfId")).transpose()?.unwrap_or(0);
        let fragment = styles[record(root, "cellStyleXfs", normal_id)?.range()].to_vec();
        let xf = record(root, "cellXfs", old)?;
        let mut work = xml::apply(styles, vec![Splice { range: xf.range(), replacement: fragment }])?;
        set_attr(&mut work, "cellXfs", old, "xfId", &normal_id.to_string())?;
        append_record(styles, &work, "cellXfs", old)
    })
}

pub(super) fn format(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32)), number_format: Option<&str>, wrap: Option<bool>) -> DltResult<()> {
    if number_format.is_none() && wrap.is_none() { return Err(invalid("cell_format needs number_format or wrap_text")); }
    apply_with(pkg, part, range, |styles, old| {
        let format_id = number_format.map(|code| number_format_id(styles, code)).transpose()?;
        let mut work = styles.clone();
        if let Some(id) = format_id {
            set_attr(&mut work, "cellXfs", old, "numFmtId", &id.to_string())?;
            set_attr(&mut work, "cellXfs", old, "applyNumberFormat", "1")?;
        }
        if let Some(wrap) = wrap {
            let d = doc(&work)?;
            if child(record(d.root_element(), "cellXfs", old)?, "alignment").is_none() {
                change_child(&mut work, "cellXfs", old, "alignment", Some(&format!("<alignment xmlns=\"{NS}\"/>")))?;
            }
            let d = doc(&work)?;
            let align = child(record(d.root_element(), "cellXfs", old)?, "alignment")
                .ok_or_else(|| invalid("missing cell alignment element"))?;
            let edit = xml::set_attribute(&work, &align.range(), "wrapText", if wrap { "1" } else { "0" })?;
            work = xml::apply(&work, vec![edit])?;
            set_attr(&mut work, "cellXfs", old, "applyAlignment", "1")?;
        }
        append_record(styles, &work, "cellXfs", old)
    })
}

fn number_format_id(styles: &mut Vec<u8>, code: &str) -> DltResult<i32> {
    let quoted = quote_won(code);
    let code = quoted.as_str();
    if code.is_empty() || code.encode_utf16().count() > 255 { return Err(invalid("number format must contain 1 to 255 characters")); }
    let d = doc(styles)?;
    let root = d.root_element();
    let fmts = child(root, "numFmts");
    let records: Vec<_> = fmts.into_iter().flat_map(|n| n.children().filter(Node::is_element)).collect();
    if let Some(id) = records.iter().find(|n| n.attribute("formatCode") == Some(code)).and_then(|n| n.attribute("numFmtId")) {
        return id.parse().map_err(invalid);
    }
    let builtin = if code.eq_ignore_ascii_case("general") { Some(0) } else { ironcalc::base::number_format::get_default_num_fmt_id(code) };
    if let Some(id) = builtin {
        if !records.iter().any(|n| n.attribute("numFmtId").and_then(|s| s.parse::<i32>().ok()) == Some(id)) { return Ok(id); }
    }
    let used: BTreeSet<i32> = records.iter().filter_map(|n| n.attribute("numFmtId").and_then(|s| s.parse().ok())).collect();
    let id = (164..=65535).find(|id| !used.contains(id)).ok_or_else(|| invalid("number format limit reached"))?;
    let fragment = format!("<numFmt xmlns=\"{NS}\" numFmtId=\"{id}\" formatCode=\"{}\"/>", xml::escape_attr(code)?);
    let edits = if let Some(parent) = fmts {
        vec![xml::insert_child(styles, &parent.range(), None, &fragment)?, xml::set_attribute(styles, &parent.range(), "count", &(records.len() + 1).to_string())?]
    } else {
        let before = root.children().find(Node::is_element).map(|n| n.range().start);
        vec![xml::insert_child(styles, &root.range(), before, &format!("<numFmts xmlns=\"{NS}\" count=\"1\">{fragment}</numFmts>"))?]
    };
    *styles = xml::apply_checked(styles, edits)?;
    Ok(id)
}

pub(super) fn ensure_number_format(pkg: &mut Package, code: &str) -> DltResult<i32> {
    let mut styles = pkg.part(STYLES)?.to_vec();
    let id = number_format_id(&mut styles, code)?;
    pkg.set_part(STYLES, styles)?;
    Ok(id)
}

pub(super) fn number_format_code(styles: &[u8], id: i32) -> DltResult<String> {
    if !styles.is_empty() {
        let d = doc(styles)?;
        if let Some(code) = d.descendants().find(|n| n.has_tag_name((NS, "numFmt")) && n.attribute("numFmtId").and_then(|v| v.parse::<i32>().ok()) == Some(id)).and_then(|n| n.attribute("formatCode")) {
            return Ok(code.to_owned());
        }
    }
    if !(0..164).contains(&id) { return Err(invalid(format!("missing pivot number format {id}"))); }
    if let Some(code) = crate::builtin_formats::builtin_code(id as u32) { return Ok(code.to_owned()); }
    let code = ironcalc::base::number_format::get_num_fmt(id, &[]);
    if id != 0 && code.eq_ignore_ascii_case("general") { return Err(invalid(format!("unsupported pivot number format {id}"))); }
    Ok(code)
}

/// Removes the merges that lie inside `range`: Excel's Clear All unmerges the cells it clears.
pub(super) fn unmerge_inside(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32))) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let document = sheet::document(&bytes)?;
    let Some(list) = sheet::child(document.root_element(), "mergeCells") else { return Ok(()) };
    let merges: Vec<Node> = list.children().filter(|n| n.has_tag_name((NS, "mergeCell"))).collect();
    let mut inside = Vec::new();
    for merge in &merges {
        let bounds = sheet::bounds(merge.attribute("ref").ok_or_else(|| invalid("missing merge ref"))?)?;
        if bounds.0 .0 >= range.0 .0 && bounds.1 .0 <= range.1 .0 && bounds.0 .1 >= range.0 .1 && bounds.1 .1 <= range.1 .1 {
            inside.push(merge.range());
        }
    }
    if inside.is_empty() {
        return Ok(());
    }
    let mut edits = Vec::new();
    if inside.len() == merges.len() {
        edits.push(xml::remove_element(&list.range()));
    } else {
        for span in &inside {
            edits.push(xml::remove_element(span));
        }
        edits.push(xml::set_attribute(&bytes, &list.range(), "count", &(merges.len() - inside.len()).to_string())?);
    }
    pkg.set_part(part, xml::apply_checked(&bytes, edits)?)
}

pub(super) fn apply_with(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32)), make_xf: impl FnMut(&mut Vec<u8>, usize) -> DltResult<usize>) -> DltResult<()> {
    apply_with_inner(pkg, part, range, false, make_xf)
}

fn apply_with_inner(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32)), inserted: bool, mut make_xf: impl FnMut(&mut Vec<u8>, usize) -> DltResult<usize>) -> DltResult<()> {
    if !pkg.has_part(STYLES) {
        let rels_part = opc::rels_part_for("xl/workbook.xml");
        let rels = opc::parse_rels(pkg.part(&rels_part)?)?;
        if rels.iter().any(|r| r.rel_type.ends_with("/styles")) {
            return Err(DltError::unsupported("workbook uses a nonstandard styles part"));
        }
        let id = opc::next_rel_id(&rels);
        let bytes = pkg.part(&rels_part)?;
        let d = doc(bytes)?;
        let fragment = format!("<Relationship xmlns=\"{}\" Id=\"{id}\" Type=\"{}/styles\" Target=\"styles.xml\"/>", opc::NS_PACKAGE_RELATIONSHIPS, opc::NS_OFFICE_RELATIONSHIPS);
        let edit = xml::insert_child(bytes, &d.root_element().range(), None, &fragment)?;
        let rels_xml = xml::apply_checked(bytes, vec![edit])?;
        let bytes = pkg.part(opc::CONTENT_TYPES_PART)?;
        let types = opc::ContentTypes::parse(bytes)?;
        let mime = "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml";
        let types_xml = if let Some((_, existing)) = types.overrides.iter().find(|(name, _)| name.eq_ignore_ascii_case(STYLES)) {
            if existing != mime { return Err(invalid("incorrect styles content type")); }
            bytes.to_vec()
        } else {
            let d = doc(bytes)?;
            let fragment = format!("<Override xmlns=\"{}\" PartName=\"/xl/styles.xml\" ContentType=\"{mime}\"/>", opc::NS_CONTENT_TYPES);
            let edit = xml::insert_child(bytes, &d.root_element().range(), None, &fragment)?;
            xml::apply_checked(bytes, vec![edit])?
        };
        pkg.set_part(&rels_part, rels_xml)?;
        pkg.set_part(opc::CONTENT_TYPES_PART, types_xml)?;
        pkg.set_part(STYLES, format!("<styleSheet xmlns=\"{NS}\"/>").into_bytes())?;
    }
    let mut styles = pkg.part(STYLES)?.to_vec();
    ensure_collections(&mut styles)?;
    let mut sheet = pkg.part(part)?.to_vec();
    let mut cache = BTreeMap::new();
    let mut checked_protection = BTreeSet::new();
    for row in range.0.0..=range.1.0 {
        for col in range.0.1..=range.1.1 {
            let address = format!("{}{row}", number_to_column(col).ok_or_else(|| invalid("invalid column"))?);
            let d = doc(&sheet)?; let root = d.root_element();
            let protected = child(root, "sheetProtection").is_some();
            if !inserted && !crate::protect::allows(root, "formatCells") { return Err(DltError::unsupported("worksheet is protected")); }
            let data = child(root, "sheetData").ok_or_else(|| invalid("missing sheetData"))?;
            let mut found_row = None; let mut next_row = None;
            for n in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
                let r: i32 = n.attribute("r").ok_or_else(|| invalid("implicit row references are not editable"))?.parse().map_err(invalid)?;
                if r == row { found_row = Some(n); break; }
                if r > row { next_row = Some(n.range().start); break; }
            }
            let mut found = None; let mut next = None;
            if let Some(r) = found_row {
                for n in r.children().filter(Node::is_element) {
                    if !n.has_tag_name((NS, "c")) { next = Some(n.range().start); break; }
                    let reference = n.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?;
                    let (_, c) = sheet::coordinate(reference)?;
                    if c == col { found = Some(n); break; }
                    if c > col { next = Some(n.range().start); break; }
                }
            }
            let old = crate::protect::effective_style(root, found_row, found, col)?;
            let new = if let Some(id) = cache.get(&old) { *id } else { let id = make_xf(&mut styles, old)?; cache.insert(old, id); id };
            if protected && !inserted && checked_protection.insert(old) && !crate::protect::same_style_protection(&styles, old, new)? { return Err(DltError::unsupported("cell protection cannot be changed on a protected worksheet")); }
            let edit = if let Some(cell) = found { xml::set_attribute(&sheet, &cell.range(), "s", &new.to_string())? }
            else if let Some(r) = found_row { xml::insert_child(&sheet, &r.range(), next, &format!("<c xmlns=\"{NS}\" r=\"{address}\" s=\"{new}\"/>"))? }
            else { xml::insert_child(&sheet, &data.range(), next_row, &format!("<row xmlns=\"{NS}\" r=\"{row}\"><c r=\"{address}\" s=\"{new}\"/></row>"))? };
            sheet = xml::apply_checked(&sheet, vec![edit])?;
        }
    }
    let d = doc(&sheet)?;
    if let Some(dim) = child(d.root_element(), "dimension") {
        let reference = dim.attribute("ref").ok_or_else(|| invalid("missing dimension"))?;
        let (first, last) = reference.split_once(':').unwrap_or((reference, reference));
        let (first, last) = (sheet::coordinate(first)?, sheet::coordinate(last)?);
        let (r1, c1) = (first.0.min(range.0.0), first.1.min(range.0.1));
        let (r2, c2) = (last.0.max(range.1.0), last.1.max(range.1.1));
        let value = format!("{}{r1}:{}{r2}", number_to_column(c1).ok_or_else(|| invalid("invalid dimension"))?, number_to_column(c2).ok_or_else(|| invalid("invalid dimension"))?);
        let edit = xml::set_attribute(&sheet, &dim.range(), "ref", &value)?;
        sheet = xml::apply_checked(&sheet, vec![edit])?;
    }
    pkg.set_part(STYLES, styles)?;
    pkg.set_part(part, sheet)
}

/// Adds `delta` indent levels to each cell of the range, clamped to Excel's 0..=250. An increase on a
/// cell whose horizontal alignment is general, centred, filled, justified, or distributed makes it left-aligned.
pub(super) fn indent(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32)), delta: i32) -> DltResult<()> {
    apply_with(pkg, part, range, |styles, old| {
        let (horizontal, level) = {
            let d = doc(styles)?;
            let xf = record(d.root_element(), "cellXfs", old)?;
            match child(xf, "alignment") {
                Some(a) => (
                    a.attribute("horizontal").unwrap_or("general").to_owned(),
                    a.attribute("indent").map(|v| v.parse::<i64>()).transpose().map_err(invalid)?.unwrap_or(0),
                ),
                None => ("general".to_owned(), 0),
            }
        };
        let next = (level + i64::from(delta)).clamp(0, 250);
        let mut work = styles.clone();
        if child(record(doc(&work)?.root_element(), "cellXfs", old)?, "alignment").is_none() {
            change_child(&mut work, "cellXfs", old, "alignment", Some(&format!("<alignment xmlns=\"{NS}\"/>")))?;
        }
        if delta > 0 && matches!(horizontal.as_str(), "general" | "center" | "fill" | "justify" | "distributed") {
            set_alignment(&mut work, old, "horizontal", "left")?;
        }
        set_alignment(&mut work, old, "indent", &next.to_string())?;
        set_attr(&mut work, "cellXfs", old, "applyAlignment", "1")?;
        append_record(styles, &work, "cellXfs", old)
    })
}

fn set_alignment(work: &mut Vec<u8>, xf_index: usize, name: &str, value: &str) -> DltResult<()> {
    let edit = {
        let d = doc(work)?;
        let xf = record(d.root_element(), "cellXfs", xf_index)?;
        let alignment = child(xf, "alignment").ok_or_else(|| invalid("missing alignment"))?;
        xml::set_attribute(work.as_slice(), &alignment.range(), name, value)?
    };
    let updated = xml::apply(work.as_slice(), vec![edit])?;
    *work = updated;
    Ok(())
}

/// Sets the underline of each cell of the range to none, single, or double.
pub(super) fn underline(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32)), kind: UnderlineKind) -> DltResult<()> {
    apply_with(pkg, part, range, |styles, old| {
        let font_id = {
            let d = doc(styles)?;
            attr_index(record(d.root_element(), "cellXfs", old)?, "fontId")?
        };
        let fragment = match kind {
            UnderlineKind::None => None,
            UnderlineKind::Single => Some(format!("<u xmlns=\"{NS}\"/>")),
            UnderlineKind::Double => Some(format!("<u xmlns=\"{NS}\" val=\"double\"/>")),
        };
        let mut work = styles.clone();
        change_child(&mut work, "fonts", font_id, "u", fragment.as_deref())?;
        let font = append_record(styles, &work, "fonts", font_id)?;
        let mut work = styles.clone();
        set_attr(&mut work, "cellXfs", old, "fontId", &font.to_string())?;
        set_attr(&mut work, "cellXfs", old, "applyFont", "1")?;
        append_record(styles, &work, "cellXfs", old)
    })
}

/// Index of the cell format `xf_index` with no border. Excel gives inserted cells the font, fill, alignment and
/// number format of their neighbour, but not its border.
/// Sets one edge (`side`: left, right, top or bottom) of the single cell `range` to a `line` (thin, medium, ...) in
/// `colour` (#RRGGBB, theme:<index>:<tint> or indexed:<index>). The other edges keep their lines. A table style baked into direct
/// formats uses this per cell.
pub(super) fn set_edge(pkg: &mut Package, part: &str, range: ((i32, i32), (i32, i32)), side: &str, line: &str, colour: &str) -> DltResult<()> {
    let colour = colour_attrs(colour)?;
    let element = format!("<{side} xmlns=\"{NS}\" style=\"{line}\"><color {colour}/></{side}>");
    apply_with(pkg, part, range, |styles, old| {
        let d = doc(styles)?;
        let border_id = attr_index(record(d.root_element(), "cellXfs", old)?, "borderId")?;
        let mut work = styles.clone();
        change_child(&mut work, "borders", border_id, side, Some(&element))?;
        let new_border = append_record(styles, &work, "borders", border_id)?;
        let mut work = styles.clone();
        set_attr(&mut work, "cellXfs", old, "borderId", &new_border.to_string())?;
        set_attr(&mut work, "cellXfs", old, "applyBorder", "1")?;
        append_record(styles, &work, "cellXfs", old)
    })
}

pub(super) fn without_borders(pkg: &mut Package, xf_index: usize) -> DltResult<usize> {
    if !pkg.has_part("xl/styles.xml") { return Ok(xf_index); }
    let original = pkg.part("xl/styles.xml")?.to_vec();
    let mut modified = original.clone();
    set_attr(&mut modified, "cellXfs", xf_index, "borderId", "0")?;
    let mut updated = original;
    let index = append_record(&mut updated, &modified, "cellXfs", xf_index)?;
    pkg.set_part("xl/styles.xml", updated)?;
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::{number_format_id, quote_won};

    #[test]
    fn won_currency_directives_are_preserved_when_saving_formats() {
        for (input, expected) in [
            ("[$₩-412]#,##0", "[$₩-412]#,##0"),
            ("[Red][$₩-412]#,##0;₩0", "[Red][$₩-412]#,##0;\"₩\"0"),
            ("\"₩\"0;\\₩0;₩0", "\"₩\"0;\\₩0;\"₩\"0"),
            ("\"[\"₩0", "\"[\"\"₩\"0"),
        ] {
            assert_eq!(quote_won(input), expected);
            let mut styles = br#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#.to_vec();
            let id = number_format_id(&mut styles, input).unwrap();
            assert_eq!(super::number_format_code(&styles, id).unwrap(), expected);
        }
    }
}
