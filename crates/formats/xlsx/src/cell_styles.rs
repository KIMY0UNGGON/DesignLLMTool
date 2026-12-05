//! Cell styles (X5-G, 홈 > 스타일 > 셀 스타일) in xl/styles.xml, written the way Excel 16 writes them. Measured with
//! target/agile/x5/g/probe_cellstyles2.py:
//! - applying a style gives the cell a cellXfs record that copies the style's numFmt, font, fill and border ids, with
//!   `xfId` set to the style, and its alignment; the record has no apply flags;
//! - cellStyleXfs keeps Normal first, then the built-ins in Excel's canonical order, then the custom styles; cellStyles is
//!   sorted by name; cellXfs is appended in use order;
//! - deleting a built-in hides it (`hidden="1"`); deleting a custom style removes its records and renumbers `xfId`; the cells
//!   that used it take the Normal record; modifying a built-in marks it `customBuiltin="1"`.
use crate::cell_styles_builtin::{BuiltinStyle, BUILTIN_STYLES};
use crate::{invalid, style};
use designllm_contracts::{DltResult, WorkbookCellStyle, WorkbookStyleIncludes, WorkbookStylePatch};
use designllm_package::{xml, Package};
use roxmltree::{Document, Node};
use std::ops::Range;

type Bounds = ((i32, i32), (i32, i32));

const STYLES: &str = "xl/styles.xml";
const THEME: &str = "xl/theme/theme1.xml";
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
/// Order of the stylesheet collections (CT_Stylesheet), used to place a collection that the file lacks.
const GROUPS: [&str; 9] = ["numFmts", "fonts", "fills", "borders", "cellStyleXfs", "cellXfs", "cellStyles", "dxfs", "tableStyles"];
/// Office theme colours in clrScheme order: dk1, lt1, dk2, lt2, accent1-6, hlink, folHlink.
const THEME_DEFAULT: [&str; 12] = ["000000", "FFFFFF", "44546A", "E7E6E6", "4472C4", "ED7D31", "A5A5A5", "FFC000", "5B9BD5", "70AD47", "0563C1", "954F72"];

fn doc(bytes: &[u8]) -> DltResult<Document<'_>> {
    Document::parse(std::str::from_utf8(bytes).map_err(invalid)?).map_err(invalid)
}

fn child<'a>(root: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    root.children().find(|n| n.is_element() && n.has_tag_name((NS, name)))
}

fn records<'a>(root: Node<'a, 'a>, group: &str) -> Vec<Node<'a, 'a>> {
    child(root, group).map(|g| g.children().filter(Node::is_element).collect()).unwrap_or_default()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn attr_list(node: Node) -> Vec<(String, String)> {
    node.attributes().map(|a| (a.name().to_string(), a.value().to_string())).collect()
}

/// Sets the attribute `name` in place, appends it when absent, and removes it when `value` is None.
fn set_attr(list: &mut Vec<(String, String)>, name: &str, value: Option<String>) {
    let position = list.iter().position(|(k, _)| k == name);
    match (position, value) {
        (Some(i), Some(v)) => list[i].1 = v,
        (Some(i), None) => {
            list.remove(i);
        }
        (None, Some(v)) => list.push((name.to_string(), v)),
        (None, None) => {}
    }
}

fn ids_of(node: Node) -> [u32; 4] {
    let get = |name: &str| node.attribute(name).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    [get("numFmtId"), get("fontId"), get("fillId"), get("borderId")]
}

fn children_of(styles: &[u8], node: Node) -> String {
    node.children().filter(Node::is_element).map(|c| String::from_utf8_lossy(&styles[c.range()]).into_owned()).collect()
}

fn xf_element(attrs: &[(String, String)], children: &str) -> String {
    let attrs: String = attrs.iter().map(|(k, v)| format!(" {k}=\"{}\"", escape(v))).collect();
    if children.is_empty() {
        format!("<xf{attrs}/>")
    } else {
        format!("<xf{attrs}>{children}</xf>")
    }
}

/// The border record of a cell with no border.
const EMPTY_BORDER: &str = "<border><left/><right/><top/><bottom/><diagonal/></border>";

/// The 스타일 포함 flags of a cell style record. An apply flag that is absent counts as on, as the contract default does.
fn includes_of(attrs: &[(String, String)]) -> WorkbookStyleIncludes {
    let flag = |name: &str| !matches!(attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()), Some("0" | "false"));
    WorkbookStyleIncludes {
        number: flag("applyNumberFormat"),
        font: flag("applyFont"),
        alignment: flag("applyAlignment"),
        border: flag("applyBorder"),
        fill: flag("applyFill"),
        protection: flag("applyProtection"),
    }
}

/// The (locked, hidden) pair of the protection child of an xf. A missing child is locked and visible, as Excel writes it.
fn protection_of(children: &str) -> DltResult<(bool, bool)> {
    let wrapped = format!("<x>{children}</x>");
    let d = Document::parse(&wrapped).map_err(invalid)?;
    let Some(p) = d.root_element().children().find(|n| n.is_element() && n.tag_name().name() == "protection") else {
        return Ok((true, false));
    };
    Ok((!matches!(p.attribute("locked"), Some("0" | "false")), matches!(p.attribute("hidden"), Some("1" | "true"))))
}

/// The children of an xf without its protection child.
fn without_protection(children: &str) -> DltResult<String> {
    let wrapped = format!("<x>{children}</x>");
    let d = Document::parse(&wrapped).map_err(invalid)?;
    let Some(p) = d.root_element().children().find(|n| n.is_element() && n.tag_name().name() == "protection") else {
        return Ok(children.to_string());
    };
    // `wrapped` is `<x>` followed by the children, so the child's offsets move back by the wrapper's length.
    let (start, end) = (p.range().start - "<x>".len(), p.range().end - "<x>".len());
    Ok(format!("{}{}", &children[..start], &children[end..]))
}

/// The protection child for the flags: nothing for the default (locked and visible).
fn protection_element(locked: bool, hidden: bool) -> String {
    match (locked, hidden) {
        (true, false) => String::new(),
        (true, true) => "<protection hidden=\"1\"/>".to_string(),
        (false, false) => "<protection locked=\"0\"/>".to_string(),
        (false, true) => "<protection locked=\"0\" hidden=\"1\"/>".to_string(),
    }
}

/// A border of thin lines in `hex` (six digits) on all four sides.
fn box_border(hex: &str) -> String {
    let side = |name: &str| format!("<{name} style=\"thin\"><color rgb=\"FF{hex}\"/></{name}>");
    format!("<border>{}{}{}{}<diagonal/></border>", side("left"), side("right"), side("top"), side("bottom"))
}

/// Splits the children of an xf into its alignment attributes and the other children (protection and so on).
fn split_alignment(children: &str) -> DltResult<(Vec<(String, String)>, String)> {
    if children.is_empty() {
        return Ok((Vec::new(), String::new()));
    }
    let wrapped = format!("<x>{children}</x>");
    let d = Document::parse(&wrapped).map_err(invalid)?;
    let mut attrs = Vec::new();
    let mut other = String::new();
    for c in d.root_element().children().filter(Node::is_element) {
        if c.tag_name().name() == "alignment" {
            attrs = attr_list(c);
        } else {
            other.push_str(&wrapped[c.range()]);
        }
    }
    Ok((attrs, other))
}

fn alignment_element(attrs: &[(String, String)]) -> String {
    if attrs.is_empty() {
        return String::new();
    }
    let attrs: String = attrs.iter().map(|(k, v)| format!(" {k}=\"{}\"", escape(v))).collect();
    format!("<alignment{attrs}/>")
}

fn hex6(value: &str) -> DltResult<String> {
    let v = value.trim_start_matches('#');
    if v.len() != 6 || !v.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(invalid("colour must be #RRGGBB"));
    }
    Ok(v.to_uppercase())
}

fn checked_name(name: &str) -> DltResult<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 255 {
        return Err(invalid("cell style name must be 1 to 255 characters"));
    }
    Ok(name)
}

fn builtin_named(name: &str) -> Option<&'static BuiltinStyle> {
    BUILTIN_STYLES.iter().find(|b| b.name == name)
}

/// Number format codes of the built-in ids that the gallery shows; ids 164 and up come from numFmts. The app names the General
/// format in lower case (IronCalc's code), so it is matched without regard to case: a custom numFmt `general` would be wrong.
fn builtin_format_id(code: &str) -> Option<u32> {
    if code.eq_ignore_ascii_case("general") {
        return Some(0);
    }
    Some(match code {
        "0" => 1,
        "0.00" => 2,
        "#,##0" => 3,
        "#,##0.00" => 4,
        "0%" => 9,
        "0.00%" => 10,
        "0.00E+00" => 11,
        "@" => 49,
        _ => return None,
    })
}

fn builtin_format_code(id: u32) -> &'static str {
    match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        49 => "@",
        _ => "General",
    }
}

/// Runs the splices against `styles`; `styles` is replaced by the result.
fn commit(styles: &mut Vec<u8>, splices: Vec<xml::Splice>) -> DltResult<()> {
    if !splices.is_empty() {
        *styles = xml::apply_checked(styles, splices)?;
    }
    Ok(())
}

/// Adds `fragment` as a child of the collection `group`, before the child that starts at byte `before` (at the end when
/// `before` is None), and raises the collection's count by one.
///
/// The child and the count are edited in one commit, so they must not touch the same bytes. An empty collection written
/// as `<group count="0"/>` is a single element: expanding it for the child replaces its start tag, where the count sits.
/// So the count is set in a commit of its own, and the child then expands the element alone.
fn add_child(styles: &mut Vec<u8>, group: &str, before: Option<usize>, fragment: &str) -> DltResult<()> {
    let (parent, count, empty) = {
        let d = doc(styles)?;
        let parent = child(d.root_element(), group).ok_or_else(|| invalid(format!("styles.xml has no {group}")))?;
        let range = parent.range();
        (range.clone(), parent.children().filter(Node::is_element).count(), xml::is_self_closing(styles, &range)?)
    };
    let count = (count + 1).to_string();
    if empty {
        let update = xml::set_attribute(styles, &parent, "count", &count)?;
        commit(styles, vec![update])?;
        let parent = {
            let d = doc(styles)?;
            child(d.root_element(), group).ok_or_else(|| invalid(format!("styles.xml has no {group}")))?.range()
        };
        let insert = xml::insert_child(styles, &parent, None, fragment)?;
        return commit(styles, vec![insert]);
    }
    let insert = xml::insert_child(styles, &parent, before, fragment)?;
    let update = xml::set_attribute(styles, &parent, "count", &count)?;
    commit(styles, vec![insert, update])
}

/// Appends `fragment` to the collection `group`, updating its count. Returns the index of the new record.
fn append(styles: &mut Vec<u8>, group: &str, fragment: &str) -> DltResult<usize> {
    let count = records(doc(styles)?.root_element(), group).len();
    add_child(styles, group, None, fragment)?;
    Ok(count)
}

/// Index of the record equal to `fragment` in `group`, appended when absent.
fn intern(styles: &mut Vec<u8>, group: &str, fragment: &str) -> DltResult<usize> {
    let found = {
        let d = doc(styles)?;
        let parent = child(d.root_element(), group).ok_or_else(|| invalid(format!("styles.xml has no {group}")))?;
        parent.children().filter(Node::is_element).position(|n| &styles[n.range()] == fragment.as_bytes())
    };
    match found {
        Some(i) => Ok(i),
        None => append(styles, group, fragment),
    }
}

/// Inserts `fragment` as record `at` of `group` (before the record now at `at`, or at the end).
fn insert_at(styles: &mut Vec<u8>, group: &str, at: usize, fragment: &str) -> DltResult<()> {
    let before = {
        let d = doc(styles)?;
        let parent = child(d.root_element(), group).ok_or_else(|| invalid(format!("styles.xml has no {group}")))?;
        parent.children().filter(Node::is_element).nth(at).map(|n| n.range().start)
    };
    add_child(styles, group, before, fragment)
}

/// Makes sure the collection `group` exists; a missing one is added before the collections that follow it.
fn ensure_group(styles: &mut Vec<u8>, group: &str) -> DltResult<()> {
    let (exists, root, before) = {
        let d = doc(styles)?;
        let root = d.root_element();
        let rank = GROUPS.iter().position(|g| *g == group).unwrap_or(0);
        let before = root
            .children()
            .filter(Node::is_element)
            .find(|n| GROUPS.iter().position(|g| *g == n.tag_name().name()).is_some_and(|i| i > rank))
            .map(|n| n.range().start);
        (child(root, group).is_some(), root.range(), before)
    };
    if exists {
        return Ok(());
    }
    let insert = xml::insert_child(styles, &root, before, &format!("<{group} count=\"0\"/>"))?;
    commit(styles, vec![insert])
}

/// The numFmt id of a custom format code: the existing record, or a new one from 164 up.
fn num_fmt(styles: &mut Vec<u8>, id: u32, code: Option<&str>) -> DltResult<u32> {
    let Some(code) = code else { return Ok(id) };
    let (found, next) = {
        let d = doc(styles)?;
        let items = records(d.root_element(), "numFmts");
        let found = items
            .iter()
            .find(|n| n.attribute("formatCode") == Some(code))
            .and_then(|n| n.attribute("numFmtId"))
            .and_then(|v| v.parse::<u32>().ok());
        let next = items.iter().filter_map(|n| n.attribute("numFmtId")?.parse::<u32>().ok()).max().unwrap_or(163).max(163) + 1;
        (found, next)
    };
    if let Some(found) = found {
        return Ok(found);
    }
    ensure_group(styles, "numFmts")?;
    append(styles, "numFmts", &format!("<numFmt numFmtId=\"{next}\" formatCode=\"{}\"/>", escape(code)))?;
    Ok(next)
}

/// The formatting code of a numFmt id (built-in or workbook).
fn format_code(styles: &[u8], id: u32) -> String {
    if id < 164 {
        return builtin_format_code(id).to_string();
    }
    let Ok(d) = doc(styles) else { return "General".to_string() };
    records(d.root_element(), "numFmts")
        .iter()
        .find(|n| n.attribute("numFmtId").and_then(|v| v.parse::<u32>().ok()) == Some(id))
        .and_then(|n| n.attribute("formatCode"))
        .unwrap_or("General")
        .to_string()
}

/// Where a cellStyleXfs record of a built-in with `rank` goes: before the first record of a higher rank. Customs rank last.
fn insert_position(styles: &[u8], rank: u32) -> DltResult<usize> {
    let d = doc(styles)?;
    let root = d.root_element();
    let count = records(root, "cellStyleXfs").len();
    let mut rank_of = vec![u32::MAX; count];
    for entry in records(root, "cellStyles") {
        let id = entry.attribute("xfId").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
        if let (Some(name), true) = (entry.attribute("name"), id < count) {
            rank_of[id] = builtin_named(name).map_or(u32::MAX, |b| b.xf_id);
        }
    }
    Ok((1..count).find(|&i| rank_of[i] > rank).unwrap_or(count))
}

/// Renumbers every cellXfs and cellStyles `xfId` through `map`.
fn renumber(styles: &mut Vec<u8>, map: impl Fn(usize) -> usize) -> DltResult<()> {
    let mut splices = Vec::new();
    {
        let d = doc(styles)?;
        let root = d.root_element();
        for group in ["cellXfs", "cellStyles"] {
            for n in records(root, group) {
                let Some(id) = n.attribute("xfId").and_then(|v| v.parse::<usize>().ok()) else { continue };
                let new = map(id);
                if new != id {
                    splices.push(xml::set_attribute(styles, &n.range(), "xfId", &new.to_string())?);
                }
            }
        }
    }
    commit(styles, splices)
}

/// Inserts a cellStyles entry in name order.
fn insert_cell_style(styles: &mut Vec<u8>, name: &str, xf: usize, builtin: Option<u32>) -> DltResult<()> {
    let before = {
        let d = doc(styles)?;
        let parent = child(d.root_element(), "cellStyles").ok_or_else(|| invalid("styles.xml has no cellStyles"))?;
        parent.children().filter(Node::is_element).find(|n| n.attribute("name").unwrap_or("") > name).map(|n| n.range().start)
    };
    let builtin = builtin.map(|id| format!(" builtinId=\"{id}\"")).unwrap_or_default();
    let entry = format!("<cellStyle name=\"{}\" xfId=\"{xf}\"{builtin}/>", escape(name));
    add_child(styles, "cellStyles", before, &entry)
}

/// A cellStyles entry: its xf, built-in id, hidden flag and element range.
struct Entry {
    xf: usize,
    builtin: Option<u32>,
    range: Range<usize>,
}

fn find_style(styles: &[u8], name: &str) -> DltResult<Option<Entry>> {
    let d = doc(styles)?;
    Ok(records(d.root_element(), "cellStyles").into_iter().find(|n| n.attribute("name") == Some(name)).map(|n| Entry {
        xf: n.attribute("xfId").and_then(|v| v.parse().ok()).unwrap_or(0),
        builtin: n.attribute("builtinId").and_then(|v| v.parse().ok()),
        range: n.range(),
    }))
}

/// Writes a built-in style into the workbook: its font, fill, border and number format records, its cellStyleXfs record at
/// Excel's position, and its cellStyles entry. Returns the xf index.
fn materialize(styles: &mut Vec<u8>, b: &BuiltinStyle) -> DltResult<usize> {
    let num = num_fmt(styles, b.num_fmt_id, b.num_fmt_code)?;
    let font = intern(styles, "fonts", b.font)?;
    let fill = intern(styles, "fills", b.fill)?;
    let border = intern(styles, "borders", b.border)?;
    let at = insert_position(styles, b.xf_id)?;
    renumber(styles, |id| if id >= at { id + 1 } else { id })?;
    let flags = if b.flags.is_empty() { String::new() } else { format!(" {}", b.flags) };
    let xf = if b.alignment.is_empty() {
        format!("<xf numFmtId=\"{num}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"{border}\"{flags}/>")
    } else {
        format!("<xf numFmtId=\"{num}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"{border}\"{flags}>{}</xf>", b.alignment)
    };
    insert_at(styles, "cellStyleXfs", at, &xf)?;
    insert_cell_style(styles, b.name, at, Some(b.builtin_id))?;
    Ok(at)
}

/// The xf of the style `name`; a built-in that the workbook lacks is written first.
fn ensure_style(styles: &mut Vec<u8>, name: &str) -> DltResult<usize> {
    if let Some(entry) = find_style(styles, name)? {
        return Ok(entry.xf);
    }
    let b = builtin_named(name).ok_or_else(|| invalid(format!("cell style not found: {name}")))?;
    materialize(styles, b)
}


/// The cellXfs record of a cell that has the format `old` and takes the style record `style_xf`: the groups the style includes
/// come from the style, and the other groups stay as the cell has them.
fn combine_xf(styles: &mut Vec<u8>, old: usize, style_xf: usize) -> DltResult<usize> {
    let fragment = {
        let d = doc(styles)?;
        let root = d.root_element();
        let style = records(root, "cellStyleXfs").get(style_xf).copied().ok_or_else(|| invalid("missing cell style record"))?;
        let cell = records(root, "cellXfs").get(old).copied().ok_or_else(|| invalid("missing cell format record"))?;
        let inc = includes_of(&attr_list(style));
        let (from_style, from_cell) = (ids_of(style), ids_of(cell));
        let pick = |on: bool, i: usize| if on { from_style[i] } else { from_cell[i] };
        let ids = [pick(inc.number, 0), pick(inc.font, 1), pick(inc.fill, 2), pick(inc.border, 3)];
        let (style_align, style_other) = split_alignment(&children_of(styles, style))?;
        let (cell_align, cell_other) = split_alignment(&children_of(styles, cell))?;
        let align = if inc.alignment { style_align } else { cell_align };
        let other = if inc.protection { style_other } else { cell_other };
        let attrs = vec![
            ("numFmtId".to_string(), ids[0].to_string()),
            ("fontId".to_string(), ids[1].to_string()),
            ("fillId".to_string(), ids[2].to_string()),
            ("borderId".to_string(), ids[3].to_string()),
            ("xfId".to_string(), style_xf.to_string()),
        ];
        xf_element(&attrs, &format!("{}{}", alignment_element(&align), other))
    };
    intern(styles, "cellXfs", &fragment)
}

/// Changes the style record `xf` by `patch` and carries the change to the cellXfs records that inherit it.
fn patch_style(styles: &mut Vec<u8>, xf: usize, patch: &WorkbookStylePatch) -> DltResult<()> {
    let (mut ids, old_attrs, old_children, font_text) = {
        let d = doc(styles)?;
        let root = d.root_element();
        let record = records(root, "cellStyleXfs").get(xf).copied().ok_or_else(|| invalid("missing cell style record"))?;
        let ids = ids_of(record);
        let font_text = records(root, "fonts").get(ids[1] as usize).map(|n| String::from_utf8_lossy(&styles[n.range()]).into_owned());
        (ids, attr_list(record), children_of(styles, record), font_text)
    };
    let old = ids;
    let (mut align, mut other) = split_alignment(&old_children)?;
    let (old_align, old_other) = (align.clone(), other.clone());

    if patch.font_name.is_some() || patch.font_size.is_some() || patch.bold.is_some() || patch.italic.is_some() || patch.font_color.is_some() {
        let current = font_text.ok_or_else(|| invalid("missing font record"))?;
        let font = font_fields(&current, patch)?;
        ids[1] = intern(styles, "fonts", &font)? as u32;
    }
    if let Some(fill) = &patch.fill {
        ids[2] = if fill == "none" {
            0
        } else {
            let fragment = format!("<fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF{}\"/><bgColor indexed=\"64\"/></patternFill></fill>", hex6(fill)?);
            intern(styles, "fills", &fragment)? as u32
        };
    }
    if let Some(code) = &patch.number_format {
        ids[0] = match builtin_format_id(code) {
            Some(id) => id,
            None => num_fmt(styles, 0, Some(code.as_str()))?,
        };
    }
    if let Some(h) = &patch.halign {
        let value = if h == "general" { None } else { Some(h.clone()) };
        set_attr(&mut align, "horizontal", value);
    }
    if let Some(wrap) = patch.wrap {
        set_attr(&mut align, "wrapText", if wrap { Some("1".to_string()) } else { None });
    }
    if let Some(colour) = &patch.border_color {
        let fragment = if colour == "none" { EMPTY_BORDER.to_string() } else { box_border(&hex6(colour)?) };
        ids[3] = intern(styles, "borders", &fragment)? as u32;
    }
    if patch.locked.is_some() || patch.hidden.is_some() {
        let (locked, hidden) = protection_of(&other)?;
        other = format!("{}{}", without_protection(&other)?, protection_element(patch.locked.unwrap_or(locked), patch.hidden.unwrap_or(hidden)));
    }
    let new_children = format!("{}{}", alignment_element(&align), other);

    let mut attrs = old_attrs;
    for (name, value) in ["numFmtId", "fontId", "fillId", "borderId"].into_iter().zip(ids) {
        set_attr(&mut attrs, name, Some(value.to_string()));
    }
    let includes = match patch.includes {
        Some(inc) => {
            for (name, on) in [("applyNumberFormat", inc.number), ("applyFont", inc.font), ("applyAlignment", inc.alignment), ("applyBorder", inc.border), ("applyFill", inc.fill), ("applyProtection", inc.protection)] {
                set_attr(&mut attrs, name, Some(if on { "1" } else { "0" }.to_string()));
            }
            inc
        }
        None => includes_of(&attrs),
    };
    // Read the range after the interns above: they insert into styles.xml and shift every later offset.
    let record_range = {
        let d = doc(styles)?;
        records(d.root_element(), "cellStyleXfs").get(xf).map(|n| n.range()).ok_or_else(|| invalid("missing cell style record"))?
    };
    let mut splices = vec![xml::Splice { range: record_range, replacement: xf_element(&attrs, &new_children).into_bytes() }];
    {
        let d = doc(styles)?;
        for cell in records(d.root_element(), "cellXfs") {
            if cell.attribute("xfId").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0) != xf {
                continue;
            }
            // A group reaches a cell only while the style includes it and the cell still holds the style's old value of it.
            let cell_ids = ids_of(cell);
            let groups = [includes.number, includes.font, includes.fill, includes.border];
            let mut new_ids = cell_ids;
            for i in 0..4 {
                if groups[i] && cell_ids[i] == old[i] {
                    new_ids[i] = ids[i];
                }
            }
            let cell_children = children_of(styles, cell);
            let (cell_align, cell_other) = split_alignment(&cell_children)?;
            let new_align = if includes.alignment && cell_align == old_align { align.clone() } else { cell_align.clone() };
            let new_other = if includes.protection && cell_other == old_other { other.clone() } else { cell_other.clone() };
            if new_ids == cell_ids && new_align == cell_align && new_other == cell_other {
                continue;
            }
            let mut cell_attrs = attr_list(cell);
            for (name, value) in ["numFmtId", "fontId", "fillId", "borderId"].into_iter().zip(new_ids) {
                set_attr(&mut cell_attrs, name, Some(value.to_string()));
            }
            let children = format!("{}{}", alignment_element(&new_align), new_other);
            splices.push(xml::Splice { range: cell.range(), replacement: xf_element(&cell_attrs, &children).into_bytes() });
        }
    }
    commit(styles, splices)
}

/// The font record after `patch`: bold, italic, size, colour and name changed; other children are kept.
fn font_fields(current: &str, patch: &WorkbookStylePatch) -> DltResult<String> {
    let d = Document::parse(current).map_err(invalid)?;
    let mut bold = false;
    let mut italic = false;
    let mut size = "11".to_string();
    let mut color = String::new();
    let mut name = String::new();
    let mut extra = String::new();
    for c in d.root_element().children().filter(Node::is_element) {
        match c.tag_name().name() {
            "b" => bold = c.attribute("val").is_none_or(|v| v != "0" && v != "false"),
            "i" => italic = c.attribute("val").is_none_or(|v| v != "0" && v != "false"),
            "sz" => size = c.attribute("val").unwrap_or("11").to_string(),
            "color" => color = current[c.range()].to_string(),
            "name" => name = c.attribute("val").unwrap_or("").to_string(),
            _ => extra.push_str(&current[c.range()]),
        }
    }
    if let Some(v) = patch.bold {
        bold = v;
    }
    if let Some(v) = patch.italic {
        italic = v;
    }
    if let Some(v) = patch.font_size {
        size = if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v}") };
    }
    if let Some(v) = &patch.font_name {
        name = v.clone();
    }
    if let Some(v) = &patch.font_color {
        color = if v == "automatic" { "<color theme=\"1\"/>".to_string() } else { format!("<color rgb=\"FF{}\"/>", hex6(v)?) };
    }
    if color.is_empty() {
        color = "<color theme=\"1\"/>".to_string();
    }
    Ok(format!(
        "<font>{}{}<sz val=\"{size}\"/>{color}<name val=\"{}\"/>{extra}</font>",
        if bold { "<b/>" } else { "" },
        if italic { "<i/>" } else { "" },
        escape(&name)
    ))
}

/// Creates a custom style `name` from Normal with the patch applied (스타일 이름 + 서식).
pub(crate) fn add(pkg: &mut Package, name: &str, patch: &WorkbookStylePatch) -> DltResult<()> {
    let name = checked_name(name)?;
    if !pkg.has_part(STYLES) {
        return Err(invalid("workbook has no cell styles"));
    }
    let mut styles = pkg.part(STYLES)?.to_vec();
    if find_style(&styles, name)?.is_some() || builtin_named(name).is_some() {
        return Err(invalid(format!("cell style already exists: {name}")));
    }
    let normal = {
        let d = doc(&styles)?;
        let record = records(d.root_element(), "cellStyleXfs").first().copied().ok_or_else(|| invalid("missing Normal style"))?;
        let [num, font, fill, border] = ids_of(record);
        let attrs = vec![
            ("numFmtId".to_string(), num.to_string()),
            ("fontId".to_string(), font.to_string()),
            ("fillId".to_string(), fill.to_string()),
            ("borderId".to_string(), border.to_string()),
        ];
        xf_element(&attrs, &children_of(&styles, record))
    };
    let xf = append(&mut styles, "cellStyleXfs", &normal)?;
    insert_cell_style(&mut styles, name, xf, None)?;
    patch_style(&mut styles, xf, patch)?;
    pkg.set_part(STYLES, styles)
}

/// Applies the style `name` to the cells of `bounds` on the sheet part `part` (셀 스타일 적용).
pub(crate) fn apply(pkg: &mut Package, part: &str, bounds: Bounds, name: &str) -> DltResult<()> {
    if !pkg.has_part(STYLES) {
        // Writes the default stylesheet; the cells are given their index below.
        style::set_index(pkg, part, bounds, 0)?;
    }
    let mut styles = pkg.part(STYLES)?.to_vec();
    let xf = ensure_style(&mut styles, name)?;
    pkg.set_part(STYLES, styles)?;
    // The cells take the groups the style includes (스타일 포함); the other groups stay as each cell has them.
    style::apply_with(pkg, part, bounds, |styles, old| combine_xf(styles, old, xf))
}

/// Changes the style `name` (스타일 수정). Cells that inherit it change with it.
pub(crate) fn edit(pkg: &mut Package, name: &str, patch: &WorkbookStylePatch) -> DltResult<()> {
    if !pkg.has_part(STYLES) {
        return Err(invalid("workbook has no cell styles"));
    }
    let mut styles = pkg.part(STYLES)?.to_vec();
    let xf = ensure_style(&mut styles, name)?;
    patch_style(&mut styles, xf, patch)?;
    if let Some(entry) = find_style(&styles, name)?.filter(|e| e.builtin.is_some()) {
        let mark = xml::set_attribute(&styles, &entry.range, "customBuiltin", "1")?;
        commit(&mut styles, vec![mark])?;
    }
    pkg.set_part(STYLES, styles)
}

/// Deletes the style `name` (스타일 삭제). A built-in style is hidden, as Excel does; a custom style is removed.
pub(crate) fn delete(pkg: &mut Package, name: &str) -> DltResult<()> {
    if !pkg.has_part(STYLES) {
        return Err(invalid("workbook has no cell styles"));
    }
    let mut styles = pkg.part(STYLES)?.to_vec();
    let xf = ensure_style(&mut styles, name)?;
    let entry = find_style(&styles, name)?.ok_or_else(|| invalid(format!("cell style not found: {name}")))?;
    if entry.builtin.is_some() {
        let hide = xml::set_attribute(&styles, &entry.range, "hidden", "1")?;
        commit(&mut styles, vec![hide])?;
        return pkg.set_part(STYLES, styles);
    }
    if xf == 0 {
        return Err(invalid("the Normal cell style cannot be deleted"));
    }
    let (record_range, cell_splices, count_splice) = {
        let d = doc(&styles)?;
        let root = d.root_element();
        let xfs = records(root, "cellStyleXfs");
        let normal_record = xfs[0];
        let [num, font, fill, border] = ids_of(normal_record);
        // The cells that used the style take the Normal record.
        let normal = xf_element(
            &[
                ("numFmtId".to_string(), num.to_string()),
                ("fontId".to_string(), font.to_string()),
                ("fillId".to_string(), fill.to_string()),
                ("borderId".to_string(), border.to_string()),
                ("xfId".to_string(), "0".to_string()),
            ],
            &children_of(&styles, normal_record),
        );
        let mut cell_splices = Vec::new();
        for cell in records(root, "cellXfs") {
            if cell.attribute("xfId").and_then(|v| v.parse::<usize>().ok()) == Some(xf) {
                cell_splices.push(xml::Splice { range: cell.range(), replacement: normal.clone().into_bytes() });
            }
        }
        let collection = child(root, "cellStyleXfs").ok_or_else(|| invalid("styles.xml has no cellStyleXfs"))?;
        let count = xfs.len();
        let count_splice = xml::set_attribute(&styles, &collection.range(), "count", &(count - 1).to_string())?;
        (xfs[xf].range(), cell_splices, count_splice)
    };
    let mut splices = cell_splices;
    splices.push(xml::remove_element(&entry.range));
    splices.push(xml::remove_element(&record_range));
    splices.push(count_splice);
    // The cellStyles count drops by one.
    let cell_count = {
        let d = doc(&styles)?;
        child(d.root_element(), "cellStyles").map(|c| (c.range(), c.children().filter(Node::is_element).count()))
    };
    if let Some((range, count)) = cell_count {
        splices.push(xml::set_attribute(&styles, &range, "count", &(count - 1).to_string())?);
    }
    commit(&mut styles, splices)?;
    renumber(&mut styles, |id| if id > xf { id - 1 } else { id })?;
    pkg.set_part(STYLES, styles)
}

/// Renames a custom style (no built-in can be renamed).
pub(crate) fn rename(pkg: &mut Package, name: &str, new_name: &str) -> DltResult<()> {
    let new_name = checked_name(new_name)?;
    if !pkg.has_part(STYLES) {
        return Err(invalid("workbook has no cell styles"));
    }
    let mut styles = pkg.part(STYLES)?.to_vec();
    let entry = find_style(&styles, name)?.ok_or_else(|| invalid(format!("cell style not found: {name}")))?;
    if entry.builtin.is_some() {
        return Err(invalid("built-in cell styles cannot be renamed"));
    }
    if find_style(&styles, new_name)?.is_some() || builtin_named(new_name).is_some() {
        return Err(invalid(format!("cell style already exists: {new_name}")));
    }
    let edit = xml::set_attribute(&styles, &entry.range, "name", &escape(new_name))?;
    commit(&mut styles, vec![edit])?;
    pkg.set_part(STYLES, styles)
}

/// The theme colours of the workbook (clrScheme), with the Excel theme index mapping (0 lt1, 1 dk1, 2 lt2, 3 dk2, 4..9 accents).
struct Theme {
    colors: Vec<String>,
}

impl Theme {
    fn load(pkg: &Package) -> Theme {
        let mut colors: Vec<String> = THEME_DEFAULT.iter().map(|c| c.to_string()).collect();
        if let Ok(bytes) = pkg.part(THEME) {
            if let Ok(d) = doc(bytes) {
                if let Some(scheme) = d.descendants().find(|n| n.is_element() && n.tag_name().name() == "clrScheme") {
                    let parsed: Vec<String> = scheme
                        .children()
                        .filter(Node::is_element)
                        .filter_map(|slot| {
                            let value = slot.children().find(Node::is_element)?;
                            value.attribute("lastClr").or_else(|| value.attribute("val")).map(str::to_string)
                        })
                        .collect();
                    if parsed.len() == 12 {
                        colors = parsed;
                    }
                }
            }
        }
        Theme { colors }
    }

    fn resolve(&self, index: usize, tint: f64) -> Option<String> {
        const SLOT: [usize; 12] = [1, 0, 3, 2, 4, 5, 6, 7, 8, 9, 10, 11];
        let hex = self.colors.get(*SLOT.get(index)?)?;
        Some(tint_colour(hex, tint))
    }
}

/// Applies Excel's tint to an `RRGGBB` colour (HLS luminance change) and returns `#RRGGBB`.
fn tint_colour(hex: &str, tint: f64) -> String {
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0) as f64 / 255.0;
    let (r, g, b) = (channel(0), channel(2), channel(4));
    if tint == 0.0 {
        return format!("#{}", hex.to_uppercase());
    }
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    let (h, s) = if d.abs() < 1e-12 {
        (0.0, 0.0)
    } else {
        let s = if l <= 0.5 { d / (max + min) } else { d / (2.0 - max - min) };
        let h = if max == r {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h / 6.0, s)
    };
    let l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint }.clamp(0.0, 1.0);
    let (r, g, b) = if s == 0.0 {
        (l, l, l)
    } else {
        let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
        let p = 2.0 * l - q;
        let f = |t: f64| {
            let t = if t < 0.0 { t + 1.0 } else if t > 1.0 { t - 1.0 } else { t };
            if t < 1.0 / 6.0 {
                p + (q - p) * 6.0 * t
            } else if t < 0.5 {
                q
            } else if t < 2.0 / 3.0 {
                p + (q - p) * (2.0 / 3.0 - t) * 6.0
            } else {
                p
            }
        };
        (f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0))
    };
    let to = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    format!("#{:02X}{:02X}{:02X}", to(r), to(g), to(b))
}

/// `#RRGGBB` of a colour element (`rgb`, or `theme` with `tint`). Automatic colours and indexed colours give None.
fn color_of(node: Node, theme: &Theme) -> Option<String> {
    if let Some(rgb) = node.attribute("rgb") {
        return rgb.get(rgb.len().checked_sub(6)?..).map(|h| format!("#{}", h.to_uppercase()));
    }
    let index: usize = node.attribute("theme")?.parse().ok()?;
    let tint = node.attribute("tint").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    theme.resolve(index, tint)
}

/// The describe a gallery entry needs, from the XML fragments of its font, fill, border and alignment.
fn describe(name: &str, builtin: Option<u32>, font: &str, fill: &str, border: &str, number_format: &str, alignment: &str, theme: &Theme) -> WorkbookCellStyle {
    let mut out = WorkbookCellStyle {
        name: name.to_string(),
        builtin_id: builtin,
        font_name: String::new(),
        font_size: 11.0,
        bold: false,
        italic: false,
        font_color: None,
        fill: None,
        border_color: None,
        number_format: number_format.to_string(),
        halign: "general".to_string(),
        includes: WorkbookStyleIncludes::default(),
        locked: true,
        hidden: false,
    };
    if let Ok(d) = Document::parse(font) {
        for c in d.root_element().children().filter(Node::is_element) {
            match c.tag_name().name() {
                "name" => out.font_name = c.attribute("val").unwrap_or("").to_string(),
                "sz" => out.font_size = c.attribute("val").and_then(|v| v.parse().ok()).unwrap_or(11.0),
                "b" => out.bold = c.attribute("val").is_none_or(|v| v != "0" && v != "false"),
                "i" => out.italic = c.attribute("val").is_none_or(|v| v != "0" && v != "false"),
                // Theme colour 1 (dk1) with no tint is the automatic text colour.
                "color" if !(c.attribute("theme") == Some("1") && c.attribute("tint").is_none()) => out.font_color = color_of(c, theme),
                _ => {}
            }
        }
    }
    if let Ok(d) = Document::parse(fill) {
        if let Some(p) = d.root_element().children().find(|n| n.is_element() && n.tag_name().name() == "patternFill") {
            if p.attribute("patternType") == Some("solid") {
                out.fill = p.children().find(|n| n.is_element() && n.tag_name().name() == "fgColor").and_then(|c| color_of(c, theme));
            }
        }
    }
    if let Ok(d) = Document::parse(border) {
        out.border_color = d
            .root_element()
            .children()
            .filter(|n| n.is_element() && n.attribute("style").is_some_and(|v| v != "none"))
            .find_map(|side| side.children().find(|c| c.is_element() && c.tag_name().name() == "color").and_then(|c| color_of(c, theme)));
    }
    if let Ok((attrs, _)) = split_alignment(alignment) {
        if let Some((_, h)) = attrs.iter().find(|(k, _)| k == "horizontal") {
            out.halign = h.clone();
        }
    }
    out
}

/// The gallery of the workbook: every built-in style that is not hidden, then the custom styles (スタイル一覧).
pub(crate) fn list(pkg: &Package) -> Vec<WorkbookCellStyle> {
    let theme = Theme::load(pkg);
    let bytes = pkg.part(STYLES).ok().map(|b| b.to_vec());
    let Some(bytes) = bytes else {
        return BUILTIN_STYLES
            .iter()
            .map(|b| describe(b.name, Some(b.builtin_id), b.font, b.fill, b.border, &format_text(b.num_fmt_id, b.num_fmt_code), b.alignment, &theme))
            .collect();
    };
    let Ok(d) = doc(&bytes) else { return Vec::new() };
    let root = d.root_element();
    let entries = records(root, "cellStyles");
    let fonts = records(root, "fonts");
    let fills = records(root, "fills");
    let borders = records(root, "borders");
    let xfs = records(root, "cellStyleXfs");
    let text = |n: Option<&Node>| n.map(|n| String::from_utf8_lossy(&bytes[n.range()]).into_owned()).unwrap_or_default();
    let describe_xf = |name: &str, builtin: Option<u32>, xf: usize| -> Option<WorkbookCellStyle> {
        let record = *xfs.get(xf)?;
        let [num, font, fill, border] = ids_of(record);
        let font_text = text(fonts.get(font as usize));
        let fill_text = text(fills.get(fill as usize));
        let border_text = text(borders.get(border as usize));
        let code = format_code(&bytes, num);
        let children = children_of(&bytes, record);
        let mut style = describe(name, builtin, &font_text, &fill_text, &border_text, &code, &children, &theme);
        style.includes = includes_of(&attr_list(record));
        (style.locked, style.hidden) = protection_of(&children).unwrap_or((true, false));
        Some(style)
    };
    let mut out = Vec::new();
    for b in BUILTIN_STYLES {
        match entries.iter().find(|n| n.attribute("name") == Some(b.name)) {
            Some(entry) if matches!(entry.attribute("hidden"), Some("1" | "true")) => {}
            Some(entry) => {
                let xf = entry.attribute("xfId").and_then(|v| v.parse().ok()).unwrap_or(0);
                if let Some(described) = describe_xf(b.name, Some(b.builtin_id), xf) {
                    out.push(described);
                }
            }
            None => out.push(describe(
                b.name,
                Some(b.builtin_id),
                b.font,
                b.fill,
                b.border,
                &format_text(b.num_fmt_id, b.num_fmt_code),
                b.alignment,
                &theme,
            )),
        }
    }
    for entry in &entries {
        let name = entry.attribute("name").unwrap_or("");
        if builtin_named(name).is_some() || matches!(entry.attribute("hidden"), Some("1" | "true")) {
            continue;
        }
        let xf = entry.attribute("xfId").and_then(|v| v.parse().ok()).unwrap_or(0);
        let builtin = entry.attribute("builtinId").and_then(|v| v.parse().ok());
        if let Some(described) = describe_xf(name, builtin, xf) {
            out.push(described);
        }
    }
    out
}

fn format_text(id: u32, code: Option<&str>) -> String {
    code.map(str::to_string).unwrap_or_else(|| builtin_format_code(id).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet;

    fn workbook() -> Package {
        let bytes = crate::blank().expect("blank workbook");
        Package::open(&bytes).expect("open")
    }

    fn first_sheet(pkg: &Package) -> String {
        sheet::parts(pkg).expect("parts")[0].clone()
    }

    fn styles_text(pkg: &Package) -> String {
        String::from_utf8(pkg.part(STYLES).expect("styles").to_vec()).expect("utf8")
    }

    /// The cellXfs record text (`<xf ...>`) that the cell at `address` has.
    fn cell_record(pkg: &Package, part: &str, address: &str) -> String {
        let sheet = String::from_utf8(pkg.part(part).expect("sheet").to_vec()).expect("utf8");
        let at = sheet.find(&format!(" r=\"{address}\"")).expect("cell");
        let tag = &sheet[at..at + sheet[at..].find('>').expect("tag end")];
        let index: usize = tag.split(" s=\"").nth(1).map_or(0, |v| v.split('"').next().unwrap_or("0").parse().expect("index"));
        let styles = styles_text(pkg);
        let d = Document::parse(&styles).expect("styles");
        let cell_xfs = d.root_element().children().find(|n| n.is_element() && n.tag_name().name() == "cellXfs").expect("cellXfs");
        let record = cell_xfs.children().filter(Node::is_element).nth(index).expect("record");
        styles[record.range()].to_string()
    }

    #[test]
    fn style_flags_and_protection_round_trip_through_the_stylesheet() {
        let mut pkg = workbook();
        let includes = WorkbookStyleIncludes { number: true, font: false, alignment: true, border: true, fill: false, protection: true };
        add(&mut pkg, "Probe", &WorkbookStylePatch { includes: Some(includes), locked: Some(false), hidden: Some(true), ..Default::default() }).expect("add");
        let style = list(&pkg).into_iter().find(|s| s.name == "Probe").expect("style");
        assert_eq!(style.includes, includes);
        assert!(!style.locked && style.hidden);
        let text = styles_text(&pkg);
        assert!(text.contains(r#"applyFont="0""#) && text.contains(r#"applyFill="0""#), "{text}");
        assert!(text.contains(r#"<protection locked="0" hidden="1"/>"#), "{text}");
    }

    #[test]
    fn border_colour_writes_a_box_border_and_reads_back() {
        let mut pkg = workbook();
        add(&mut pkg, "Boxed", &WorkbookStylePatch::default()).expect("add");
        edit(&mut pkg, "Boxed", &WorkbookStylePatch { border_color: Some("#FF0000".to_string()), ..Default::default() }).expect("edit");
        let style = list(&pkg).into_iter().find(|s| s.name == "Boxed").expect("style");
        assert_eq!(style.border_color.as_deref(), Some("#FF0000"));
        assert!(styles_text(&pkg).contains(r#"<left style="thin"><color rgb="FFFF0000"/></left>"#));
        edit(&mut pkg, "Boxed", &WorkbookStylePatch { border_color: Some("none".to_string()), ..Default::default() }).expect("clear");
        let style = list(&pkg).into_iter().find(|s| s.name == "Boxed").expect("style");
        assert_eq!(style.border_color, None);
    }

    #[test]
    fn applying_a_style_skips_the_groups_it_does_not_include() {
        let mut pkg = workbook();
        let part = first_sheet(&pkg);
        let font_off = WorkbookStyleIncludes { font: false, ..WorkbookStyleIncludes::default() };
        add(&mut pkg, "Bold only", &WorkbookStylePatch { bold: Some(true), includes: Some(font_off), ..Default::default() }).expect("add");
        apply(&mut pkg, &part, ((2, 2), (2, 2)), "Bold only").expect("apply");
        let record = cell_record(&pkg, &part, "B2");
        assert!(record.contains(r#"fontId="0""#), "{record}");
    }

    #[test]
    fn editing_a_group_the_style_does_not_include_leaves_styled_cells_alone() {
        let mut pkg = workbook();
        let part = first_sheet(&pkg);
        add(&mut pkg, "Tint", &WorkbookStylePatch { fill: Some("#FFFF00".to_string()), ..Default::default() }).expect("add");
        apply(&mut pkg, &part, ((1, 1), (1, 1)), "Tint").expect("apply");
        let before = cell_record(&pkg, &part, "A1");
        let fill_off = WorkbookStyleIncludes { fill: false, ..WorkbookStyleIncludes::default() };
        edit(&mut pkg, "Tint", &WorkbookStylePatch { includes: Some(fill_off), ..Default::default() }).expect("exclude fill");
        assert_eq!(cell_record(&pkg, &part, "A1"), before);
        edit(&mut pkg, "Tint", &WorkbookStylePatch { fill: Some("#FF0000".to_string()), ..Default::default() }).expect("edit fill");
        assert_eq!(cell_record(&pkg, &part, "A1"), before);
    }

    #[test]
    fn hidden_formulas_reach_styled_cells_while_protection_is_included() {
        let mut pkg = workbook();
        let part = first_sheet(&pkg);
        add(&mut pkg, "Hide", &WorkbookStylePatch { hidden: Some(true), ..Default::default() }).expect("add");
        apply(&mut pkg, &part, ((1, 1), (1, 1)), "Hide").expect("apply");
        assert!(cell_record(&pkg, &part, "A1").contains(r#"<protection hidden="1"/>"#));
        edit(&mut pkg, "Hide", &WorkbookStylePatch { hidden: Some(false), ..Default::default() }).expect("show");
        assert!(!cell_record(&pkg, &part, "A1").contains("hidden"));
    }

    #[test]
    fn applying_a_builtin_writes_its_cell_style_entry() {
        let mut pkg = workbook();
        let part = first_sheet(&pkg);
        apply(&mut pkg, &part, ((1, 1), (1, 1)), "제목 1").expect("apply");
        let text = styles_text(&pkg);
        assert!(text.contains(r#"<cellStyle name="제목 1" xfId="1" builtinId="16"/>"#), "{text}");
        assert!(text.contains(r#"applyNumberFormat="0" applyFill="0" applyAlignment="0" applyProtection="0""#), "{text}");
        let list = list(&pkg);
        let title = list.iter().find(|s| s.name == "제목 1").expect("title style");
        assert_eq!(title.font_size, 15.0);
        assert!(title.bold);
        let mut names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), list.len(), "the gallery lists a style twice");
        assert!(list.len() >= crate::cell_styles_builtin::BUILTIN_STYLES.len());
    }

    #[test]
    fn builtin_order_follows_excel_canonical_order() {
        let mut pkg = workbook();
        let part = first_sheet(&pkg);
        apply(&mut pkg, &part, ((1, 1), (1, 1)), "나쁨").expect("apply bad");
        apply(&mut pkg, &part, ((2, 1), (2, 1)), "제목 1").expect("apply title");
        let text = styles_text(&pkg);
        assert!(text.contains(r#"<cellStyle name="제목 1" xfId="1" builtinId="16"/>"#), "{text}");
        assert!(text.contains(r#"<cellStyle name="나쁨" xfId="2" builtinId="27"/>"#), "{text}");
    }

    #[test]
    fn edit_changes_the_style_and_marks_a_builtin_custom() {
        let mut pkg = workbook();
        let part = first_sheet(&pkg);
        apply(&mut pkg, &part, ((1, 1), (1, 1)), "제목 1").expect("apply");
        let patch = WorkbookStylePatch { font_size: Some(20.0), ..Default::default() };
        edit(&mut pkg, "제목 1", &patch).expect("edit");
        let text = styles_text(&pkg);
        assert!(text.contains(r#"customBuiltin="1""#), "{text}");
        let title = list(&pkg).into_iter().find(|s| s.name == "제목 1").expect("title");
        assert_eq!(title.font_size, 20.0);
    }

    #[test]
    fn deleting_a_builtin_hides_it_and_deleting_a_custom_style_resets_its_cells() {
        let mut pkg = workbook();
        let part = first_sheet(&pkg);
        apply(&mut pkg, &part, ((1, 1), (1, 1)), "제목 1").expect("apply");
        delete(&mut pkg, "제목 1").expect("hide");
        assert!(!list(&pkg).iter().any(|s| s.name == "제목 1"));
        add(&mut pkg, "사용자", &WorkbookStylePatch { bold: Some(true), ..Default::default() }).expect("add");
        apply(&mut pkg, &part, ((2, 1), (2, 1)), "사용자").expect("apply custom");
        assert!(list(&pkg).iter().any(|s| s.name == "사용자" && s.bold));
        delete(&mut pkg, "사용자").expect("delete custom");
        assert!(!list(&pkg).iter().any(|s| s.name == "사용자"));
        assert!(!styles_text(&pkg).contains("사용자"));
    }

    #[test]
    fn renaming_a_builtin_is_refused() {
        let mut pkg = workbook();
        let part = first_sheet(&pkg);
        apply(&mut pkg, &part, ((1, 1), (1, 1)), "제목 1").expect("apply");
        assert!(rename(&mut pkg, "제목 1", "다른").is_err());
    }

    /// The bytes of `pkg` written out and read back: the engine opens them, and the styles are read from them.
    fn reopened(pkg: &Package) -> Package {
        let bytes = pkg.encode().expect("encode");
        crate::read_model(&bytes).expect("the workbook opens in the engine");
        Package::open(&bytes).expect("reopen")
    }

    /// The blank stylesheet text after one new style `강조` with numFmt `num_fmt_id` (0 is General). Only the three
    /// collections that a new style writes change; every other byte stays as it was.
    fn with_new_style(before: &str, num_fmt_id: u32) -> String {
        before
            .replacen("<cellStyleXfs count=\"1\">", "<cellStyleXfs count=\"2\">", 1)
            .replacen("</cellStyleXfs>", &format!("<xf numFmtId=\"{num_fmt_id}\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>"), 1)
            .replacen("<cellStyles count=\"1\">", "<cellStyles count=\"2\">", 1)
            .replacen("</cellStyles>", "<cellStyle name=\"강조\" xfId=\"1\"/></cellStyles>", 1)
    }

    /// The blank stylesheet with a numFmts element for `0.0` (id 164) written before the fonts.
    fn with_numfmt_0_0(before: &str) -> String {
        with_new_style(before, 164).replacen(
            "<fonts count=\"1\">",
            "<numFmts count=\"1\"><numFmt numFmtId=\"164\" formatCode=\"0.0\"/></numFmts><fonts count=\"1\">",
            1,
        )
    }

    #[test]
    fn a_new_style_from_a_general_cell_keeps_the_builtin_format() {
        // The app sends the format of the active cell as IronCalc names it: `general` in lower case.
        let mut pkg = workbook();
        let before = styles_text(&pkg);
        let patch = WorkbookStylePatch { number_format: Some("general".to_string()), ..Default::default() };
        add(&mut pkg, "강조", &patch).expect("add");
        assert_eq!(styles_text(&pkg), with_new_style(&before, 0));
        let style = list(&reopened(&pkg)).into_iter().find(|s| s.name == "강조").expect("style");
        assert_eq!(style.number_format, "General");
    }

    #[test]
    fn a_custom_number_format_adds_its_numfmt_to_a_stylesheet_without_one() {
        // The blank workbook has no numFmts element; a new style with a custom format writes one.
        let mut pkg = workbook();
        let before = styles_text(&pkg);
        let patch = WorkbookStylePatch { number_format: Some("0.0".to_string()), ..Default::default() };
        add(&mut pkg, "강조", &patch).expect("add");
        assert_eq!(styles_text(&pkg), with_numfmt_0_0(&before));
        let style = list(&reopened(&pkg)).into_iter().find(|s| s.name == "강조").expect("style");
        assert_eq!(style.number_format, "0.0");
    }

    #[test]
    fn an_empty_numfmts_element_from_another_program_takes_the_format() {
        // A self-closing numFmts (`<numFmts count="0"/>`) is one element: the new format must not overlap its count.
        let mut pkg = workbook();
        let before = styles_text(&pkg);
        let empty = before.replacen("<fonts count=\"1\">", "<numFmts count=\"0\"/><fonts count=\"1\">", 1);
        pkg.set_part(STYLES, empty.into_bytes()).expect("set the stylesheet");
        let patch = WorkbookStylePatch { number_format: Some("0.0".to_string()), ..Default::default() };
        add(&mut pkg, "강조", &patch).expect("add");
        assert_eq!(styles_text(&pkg), with_numfmt_0_0(&before));
    }

    #[test]
    fn editing_a_style_to_a_custom_number_format_adds_its_numfmt() {
        let mut pkg = workbook();
        add(&mut pkg, "Boxed", &WorkbookStylePatch::default()).expect("add");
        let patch = WorkbookStylePatch { number_format: Some("0.0".to_string()), ..Default::default() };
        edit(&mut pkg, "Boxed", &patch).expect("edit");
        let style = list(&reopened(&pkg)).into_iter().find(|s| s.name == "Boxed").expect("style");
        assert_eq!(style.number_format, "0.0");
    }

    #[test]
    fn applying_an_accounting_style_writes_its_custom_format() {
        // 쉼표 has a custom format code (numFmt 164 and up), so applying it writes a numFmts element.
        let mut pkg = workbook();
        let part = first_sheet(&pkg);
        apply(&mut pkg, &part, ((1, 1), (1, 1)), "쉼표").expect("apply");
        let code = builtin_named("쉼표").and_then(|b| b.num_fmt_code).expect("the format code");
        let style = list(&reopened(&pkg)).into_iter().find(|s| s.name == "쉼표").expect("style");
        assert_eq!(style.number_format, code);
    }
}
