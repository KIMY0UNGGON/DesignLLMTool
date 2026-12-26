//! Word's Home > Borders and Home > Shading (테두리 및 음영) and Insert > Link (records 358–360): edits of properties the model
//! does not hold, written into the package. The engine marks the places in the text with private-use characters, writes the
//! package, and this module finds the marks in the document part, takes them out and writes the properties there; the engine
//! then reads the document back (`DocxEngine::rebuild`).
//!
//! The markup is Word 16's (Korean Word 16.0.10417, measured 2026-12-19 with tests/word-oracle at the ribbon's controls):
//! - 아래쪽/위쪽/왼쪽/오른쪽/바깥쪽 테두리 on whole paragraphs: `w:pBdr` sides `w:val="single" w:sz="4" w:color="auto"`,
//!   `w:space="1"` above and below and `w:space="4"` beside the text; the same button again takes the side away; 테두리 없음
//!   takes `w:pBdr` away. Two paragraphs with the same sides share one box (no `w:between`).
//! - A border on characters inside a paragraph: the box `w:bdr w:val="single" w:sz="4" w:space="0" w:color="auto"` in the run
//!   properties, whichever side was chosen.
//! - 음영 on whole paragraphs: `w:pPr/w:shd w:val="clear" w:color="auto" w:fill="RRGGBB"`; on characters the same `w:shd` in
//!   the run properties.
//! - On table cells (their ids in `paragraph_ids`): `w:tcPr/w:tcBorders` and `w:tcPr/w:shd` (`table_structure/cell_format.rs`).
//! - 링크: `w:hyperlink r:id w:history="1"` (and `w:tooltip` for a ScreenTip) around the runs, an external hyperlink
//!   relationship, and the character style "Hyperlink" on each run.

use designllm_contracts::{Artifact, BorderMode, BorderSide, Diagnostic, DltError, DltResult, EngineContext, Id, Operation, TextRange};
use designllm_package::opc::{self, Relationship};
use designllm_package::xml as bx;
use roxmltree::Node;

use crate::engine::{self, DocxEngine, Original};
use crate::footnote;
use crate::guard;
use crate::ops;
use crate::props;
use crate::review::{refuse_marker_text, replace_text_marks, RANGE_END, RANGE_START};
use crate::styles::StyleTable;
use crate::table_structure::cell_format;
use crate::tree::{self as tree, is_w, Tree, NS_W};
use crate::write;

/// The mark at the start of each paragraph whose properties change.
const PARAGRAPH_MARK: char = '\u{E003}';
const REL_HYPERLINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// Temporary elements that stand where a range starts and ends while the part is rewritten; none is left in the result.
const START_TAG: &str = "<w:dltRangeStart/>";
const END_TAG: &str = "<w:dltRangeEnd/>";

/// What one edit writes: on paragraphs, or on the characters of a range.
struct Edit {
    borders: Option<Vec<BorderSide>>,
    mode: BorderMode,
    /// `Some(None)`: the fill goes; `Some(Some(hex))`: an `RRGGBB` fill.
    shading: Option<Option<String>>,
}

pub(crate) fn apply(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    operation: &Operation,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let native = engine::native_of(artifact)?;
    if native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true) {
        return Err(DltError::unsupported(format!(
            "{} is not applied while Track Changes is on: Word records it as a formatting change, which is not measured",
            operation.name()
        )));
    }
    let state = engine::load_state(artifact)?;
    refuse_marker_text(&state.document)?;
    let range_marks = |range: &TextRange| {
        vec![
            Operation::ReplaceText { range: TextRange { paragraph_id: range.paragraph_id.clone(), start: range.end, end: range.end }, text: RANGE_END.to_string() },
            Operation::ReplaceText { range: TextRange { paragraph_id: range.paragraph_id.clone(), start: range.start, end: range.start }, text: RANGE_START.to_string() },
        ]
    };
    let (rewritten, changed, what) = match operation {
        Operation::SetBordersShading { paragraph_ids, range, borders, border_mode, shading } => {
            let edit = Edit { borders: borders.clone(), mode: *border_mode, shading: shading.as_deref().map(shading_fill).transpose()? };
            if edit.borders.is_none() && edit.shading.is_none() {
                return Err(DltError::invalid("set_borders_shading needs borders or shading"));
            }
            match (paragraph_ids.is_empty(), range) {
                (false, None) => {
                    let mut seen = std::collections::BTreeSet::new();
                    if paragraph_ids.iter().any(|id| !seen.insert(id)) {
                        return Err(DltError::invalid("set_borders_shading names a paragraph twice"));
                    }
                    if cell_format::names_a_cell(artifact, paragraph_ids)? {
                        let format = cell_format::CellFormat { ids: paragraph_ids, borders: edit.borders.as_deref(), mode: edit.mode, shading: edit.shading.clone() };
                        return cell_format::format_cells(engine, artifact, original, &format, context);
                    }
                    let marks = paragraph_ids
                        .iter()
                        .map(|id| Operation::ReplaceText { range: TextRange { paragraph_id: id.clone(), start: 0, end: 0 }, text: PARAGRAPH_MARK.to_string() })
                        .collect::<Vec<_>>();
                    let bytes = marked_bytes(engine, artifact, state, original, &marks, context)?;
                    (rewrite_paragraphs(&bytes, &edit, paragraph_ids.len())?, paragraph_ids.clone(), "border and shading")
                }
                (true, Some(range)) => {
                    if range.start >= range.end {
                        return Err(DltError::invalid("set_borders_shading needs characters in its range"));
                    }
                    if edit.borders.as_ref().is_some_and(|sides| !sides.is_empty()) && edit.mode == BorderMode::Toggle {
                        return Err(DltError::invalid("a border on characters is a box: give border_mode add or replace"));
                    }
                    let bytes = marked_bytes(engine, artifact, state, original, &range_marks(range), context)?;
                    (rewrite_range(&bytes, |xml| range_properties(xml, &edit))?, vec![range.paragraph_id.clone()], "border and shading")
                }
                _ => return Err(DltError::invalid("set_borders_shading takes paragraph_ids or a range, not both")),
            }
        }
        Operation::InsertHyperlink { range, url, tooltip } => {
            if range.start >= range.end {
                return Err(DltError::invalid("a link needs characters in its range"));
            }
            let url = url.trim();
            if url.is_empty() || url.chars().any(char::is_whitespace) {
                return Err(DltError::invalid("a link needs an address without spaces"));
            }
            bx::check_xml_chars(url)?;
            if let Some(tip) = tooltip {
                bx::check_xml_chars(tip)?;
            }
            let bytes = marked_bytes(engine, artifact, state, original, &range_marks(range), context)?;
            (insert_hyperlink(&bytes, url, tooltip.as_deref())?, vec![range.paragraph_id.clone()], "link")
        }
        other => return Err(DltError::invalid(format!("{} is not a border, shading or link edit", other.name()))),
    };
    let next = engine.rebuild(artifact, &rewritten, what, context)?;
    Ok((next, changed, Vec::new()))
}

/// `#RRGGBB` (or `RRGGBB`) as Word's fill, `none` as no fill.
fn shading_fill(value: &str) -> DltResult<Option<String>> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let hex = value.strip_prefix('#').unwrap_or(value);
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(DltError::invalid(format!("shading {value} is not #RRGGBB or none")));
    }
    Ok(Some(hex.to_ascii_uppercase()))
}

/// The package with the marks written into the text of the document.
pub(crate) fn marked_bytes(
    engine: &DocxEngine,
    artifact: &Artifact,
    mut state: ops::State,
    original: &Original,
    marks: &[Operation],
    context: &EngineContext<'_>,
) -> DltResult<Vec<u8>> {
    ops::apply_operations(&mut state, marks, &original.styles, context.assets)?;
    let mut marked = artifact.clone();
    engine::store_state(&mut marked, state)?;
    Ok(engine.encode_with_released(&marked, context)?.0.bytes)
}

/// The document part of `bytes` rewritten by `edit_part`.
pub(crate) fn with_document_part(bytes: &[u8], edit_part: impl FnOnce(&[u8]) -> DltResult<Vec<u8>>) -> DltResult<Vec<u8>> {
    let mut package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    let xml = package.part(&doc_part)?.to_vec();
    if Tree::parse(&xml)?.root().lookup_namespace_uri(Some("w")) != Some(NS_W) {
        return Err(DltError::unsupported("the document part does not use the w prefix for WordprocessingML"));
    }
    package.set_part(&doc_part, edit_part(&xml)?)?;
    package.encode()
}

/// The package with the range marks of the document part turned into the temporary elements, then rewritten by `edit_part`.
fn rewrite_range(bytes: &[u8], edit_part: impl FnOnce(&[u8]) -> DltResult<Vec<u8>>) -> DltResult<Vec<u8>> {
    with_document_part(bytes, |xml| {
        let placed = replace_text_marks(xml, &[(RANGE_START, START_TAG.to_string()), (RANGE_END, END_TAG.to_string())])?;
        edit_part(&placed)
    })
}

// ---------------------------------------------------------------- properties

/// The rank of a side in `w:pBdr` (CT_PBdr: top, left, bottom, right, between, bar).
fn side_rank(key: &str) -> Option<u32> {
    ["w:top", "w:left", "w:bottom", "w:right", "w:between", "w:bar"].iter().position(|k| *k == key).map(|i| i as u32)
}

fn side_key(side: BorderSide) -> &'static str {
    match side {
        BorderSide::Top => "w:top",
        BorderSide::Left => "w:left",
        BorderSide::Bottom => "w:bottom",
        BorderSide::Right => "w:right",
    }
}

/// Word's paragraph border line: single, 1/2 pt, automatic colour; 1 pt from the text above and below it, 4 pt beside it.
fn side_markup(side: BorderSide) -> String {
    let space = match side {
        BorderSide::Top | BorderSide::Bottom => 1,
        BorderSide::Left | BorderSide::Right => 4,
    };
    format!(r#"<{} w:val="single" w:sz="4" w:space="{space}" w:color="auto"/>"#, side_key(side))
}

fn shd_markup(fill: &str) -> String {
    format!(r#"<w:shd w:val="clear" w:color="auto" w:fill="{fill}"/>"#)
}

/// Whether a border element draws a line (`w:val` other than nil and none).
fn draws(node: Node<'_, '_>) -> bool {
    tree::w_attr(node, "val").is_some_and(|v| v != "nil" && v != "none")
}

/// The paragraph sides `node` (a `w:p`) draws.
fn sides_of(node: Node<'_, '_>) -> Vec<BorderSide> {
    let Some(pbdr) = tree::elements(node).into_iter().find(|c| is_w(*c, "pPr")).and_then(|ppr| tree::elements(ppr).into_iter().find(|c| is_w(*c, "pBdr"))) else {
        return Vec::new();
    };
    [BorderSide::Top, BorderSide::Left, BorderSide::Bottom, BorderSide::Right]
        .into_iter()
        .filter(|side| tree::elements(pbdr).into_iter().any(|c| tree::qkey(c) == side_key(*side) && draws(c)))
        .collect()
}

/// `element` (a property container such as `w:pPr`, `w:rPr` or `w:pBdr`) rebuilt with `edit` applied to its parts, or `None`
/// when it is left empty.
fn rebuilt(tree: &Tree<'_>, element: Node<'_, '_>, rank: fn(&str) -> Option<u32>, edit: impl FnOnce(&mut Vec<tree::Part>)) -> DltResult<Option<Vec<u8>>> {
    let span = tree.span(element);
    let start = tree.start_tag(&span)?;
    let mut parts = tree::parts_of(tree, element, rank);
    edit(&mut parts);
    if parts.is_empty() {
        return Ok(None);
    }
    // The part's own name, read from its start tag (`<w:pPr ...`).
    let raw = tree.raw(&start);
    let name: String = String::from_utf8_lossy(&raw[1..]).chars().take_while(|c| !c.is_whitespace() && *c != '>' && *c != '/').collect();
    Ok(Some(tree::assemble(raw, &parts, &name)))
}

/// A paragraph's `w:pPr` with the edit, as bytes; `None` when it is left empty.
fn paragraph_properties(tree: &Tree<'_>, paragraph: Node<'_, '_>, edit: &Edit, remove_sides: bool) -> DltResult<Option<Vec<u8>>> {
    let ppr = tree::elements(paragraph).into_iter().find(|c| is_w(*c, "pPr"));
    let pbdr = ppr.and_then(|ppr| tree::elements(ppr).into_iter().find(|c| is_w(*c, "pBdr")));
    // The new w:pBdr: None leaves it, Some(None) takes it away.
    let borders: Option<Option<Vec<u8>>> = match &edit.borders {
        None => None,
        Some(sides) => {
            let mut parts = pbdr.map(|b| tree::parts_of(tree, b, side_rank)).unwrap_or_default();
            if edit.mode == BorderMode::Replace {
                parts.clear();
            }
            for side in sides {
                if remove_sides {
                    tree::remove_part(&mut parts, side_key(*side));
                } else {
                    tree::set_part(&mut parts, side_key(*side), side_rank(side_key(*side)).unwrap_or(u32::MAX), side_markup(*side).into_bytes());
                }
            }
            Some((!parts.is_empty()).then(|| tree::assemble(b"<w:pBdr>", &parts, "w:pBdr")))
        }
    };
    let apply = |parts: &mut Vec<tree::Part>| {
        if let Some(pbdr) = &borders {
            match pbdr {
                Some(bytes) => tree::set_part(parts, "w:pBdr", props::ppr_rank("w:pBdr").unwrap_or(u32::MAX), bytes.clone()),
                None => tree::remove_part(parts, "w:pBdr"),
            }
        }
        if let Some(fill) = &edit.shading {
            match fill {
                Some(fill) => tree::set_part(parts, "w:shd", props::ppr_rank("w:shd").unwrap_or(u32::MAX), shd_markup(fill).into_bytes()),
                None => tree::remove_part(parts, "w:shd"),
            }
        }
    };
    match ppr {
        Some(ppr) => rebuilt(tree, ppr, props::ppr_rank, apply),
        None => {
            let mut parts = Vec::new();
            apply(&mut parts);
            Ok((!parts.is_empty()).then(|| tree::assemble(b"<w:pPr>", &parts, "w:pPr")))
        }
    }
}

/// The package whose document part holds [`PARAGRAPH_MARK`] once at the start of each of `count` paragraphs, with the edit on
/// those paragraphs and the marks taken out.
fn rewrite_paragraphs(bytes: &[u8], edit: &Edit, count: usize) -> DltResult<Vec<u8>> {
    with_document_part(bytes, |xml| {
        let tree = Tree::parse(xml)?;
        let mut paragraphs = Vec::new();
        let mut splices = Vec::new();
        for t in tree.root().descendants().filter(|n| is_w(*n, "t") && n.text().is_some_and(|t| t.contains(PARAGRAPH_MARK))) {
            let run = t.parent().filter(|p| is_w(*p, "r")).ok_or_else(|| DltError::unsupported("a paragraph mark is not in the text of a run"))?;
            let paragraph = run.ancestors().find(|a| is_w(*a, "p")).ok_or_else(|| DltError::invalid("a paragraph mark is outside a paragraph"))?;
            if paragraphs.iter().any(|p: &Node<'_, '_>| p.id() == paragraph.id()) {
                return Err(DltError::invalid("a paragraph holds two marks"));
            }
            paragraphs.push(paragraph);
            let text: String = t.text().unwrap_or_default().chars().filter(|c| *c != PARAGRAPH_MARK).collect();
            let only = tree::elements(run).into_iter().all(|c| c == t || is_w(c, "rPr"));
            if text.is_empty() && only {
                splices.push(bx::remove_element(&tree.span(run)));
            } else {
                let t_span = tree.span(t);
                let name = tree::qname_at(xml, t_span.start)?;
                splices.push(bx::replace_element(&t_span, &format!(r#"<{name} xml:space="preserve">{}</{name}>"#, bx::escape_text(&text)?)));
            }
        }
        if paragraphs.len() != count {
            return Err(DltError::invalid(format!("{} of {count} paragraph marks were written", paragraphs.len())));
        }
        // Word's buttons toggle: the sides go when every paragraph already draws all of them.
        let remove_sides = edit.mode == BorderMode::Toggle
            && edit.borders.as_ref().is_some_and(|sides| !sides.is_empty() && paragraphs.iter().all(|p| sides.iter().all(|s| sides_of(*p).contains(s))));
        for paragraph in &paragraphs {
            let ppr = tree::elements(*paragraph).into_iter().find(|c| is_w(*c, "pPr"));
            let markup = paragraph_properties(&tree, *paragraph, edit, remove_sides)?;
            match (ppr, markup) {
                (Some(ppr), Some(bytes)) => splices.push(bx::replace_element(&tree.span(ppr), std::str::from_utf8(&bytes).map_err(|e| DltError::invalid(e.to_string()))?)),
                (Some(ppr), None) => splices.push(bx::remove_element(&tree.span(ppr))),
                (None, Some(bytes)) => {
                    let span = tree.span(*paragraph);
                    if tree.is_self_closing(&span)? {
                        return Err(DltError::invalid("a marked paragraph has no content"));
                    }
                    let at = tree.start_tag(&span)?.end;
                    splices.push(bx::insert_at(at, std::str::from_utf8(&bytes).map_err(|e| DltError::invalid(e.to_string()))?));
                }
                (None, None) => {}
            }
        }
        bx::apply_checked(xml, splices)
    })
}

/// The temporary start and end elements of `tree` and the paragraph that holds both.
fn range_ends<'t>(tree: &'t Tree<'_>) -> DltResult<(Node<'t, 't>, Node<'t, 't>, Node<'t, 't>)> {
    let find = |local: &str| tree.root().descendants().find(|n| is_w(*n, local)).ok_or_else(|| DltError::invalid("a range mark was not written"));
    let (start, end) = (find("dltRangeStart")?, find("dltRangeEnd")?);
    let paragraph = |n: Node<'t, 't>| n.ancestors().find(|a| is_w(*a, "p"));
    match (paragraph(start), paragraph(end)) {
        (Some(a), Some(b)) if a == b => Ok((start, end, a)),
        _ => Err(DltError::unsupported("the range does not stay in one paragraph")),
    }
}

/// The document part with the run properties of the edit on every run between the range marks, and the marks taken out.
fn range_properties(xml: &[u8], edit: &Edit) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(xml)?;
    let (start, end, paragraph) = range_ends(&tree)?;
    let (from, to) = (tree.span(start).end, tree.span(end).start);
    let mut splices = vec![bx::remove_element(&tree.span(start)), bx::remove_element(&tree.span(end))];
    let runs: Vec<Node<'_, '_>> = paragraph
        .descendants()
        .filter(|n| is_w(*n, "r") && n.ancestors().find(|a| is_w(*a, "p")) == Some(paragraph))
        .filter(|n| {
            let span = tree.span(*n);
            span.start >= from && span.end <= to
        })
        .collect();
    if runs.is_empty() {
        return Err(DltError::invalid("the range holds no run"));
    }
    let apply = |parts: &mut Vec<tree::Part>| {
        if let Some(sides) = &edit.borders {
            if sides.is_empty() {
                tree::remove_part(parts, "w:bdr");
            } else {
                let bdr = r#"<w:bdr w:val="single" w:sz="4" w:space="0" w:color="auto"/>"#;
                tree::set_part(parts, "w:bdr", props::rpr_rank("w:bdr").unwrap_or(u32::MAX), bdr.as_bytes().to_vec());
            }
        }
        if let Some(fill) = &edit.shading {
            match fill {
                Some(fill) => tree::set_part(parts, "w:shd", props::rpr_rank("w:shd").unwrap_or(u32::MAX), shd_markup(fill).into_bytes()),
                None => tree::remove_part(parts, "w:shd"),
            }
        }
    };
    for run in runs {
        splices.extend(run_properties_splice(&tree, run, &apply)?);
    }
    bx::apply_checked(xml, splices)
}

/// The splice that gives `run` its run properties with `apply`, or `None` when nothing changes.
fn run_properties_splice(tree: &Tree<'_>, run: Node<'_, '_>, apply: &dyn Fn(&mut Vec<tree::Part>)) -> DltResult<Option<bx::Splice>> {
    let utf8 = |bytes: Vec<u8>| String::from_utf8(bytes).map_err(|e| DltError::invalid(e.to_string()));
    match tree::elements(run).into_iter().find(|c| is_w(*c, "rPr")) {
        Some(rpr) => Ok(Some(match rebuilt(tree, rpr, props::rpr_rank, apply)? {
            Some(bytes) => bx::replace_element(&tree.span(rpr), &utf8(bytes)?),
            None => bx::remove_element(&tree.span(rpr)),
        })),
        None => {
            let mut parts = Vec::new();
            apply(&mut parts);
            if parts.is_empty() {
                return Ok(None);
            }
            let span = tree.span(run);
            if tree.is_self_closing(&span)? {
                return Ok(None);
            }
            Ok(Some(bx::insert_at(tree.start_tag(&span)?.end, &utf8(tree::assemble(b"<w:rPr>", &parts, "w:rPr"))?)))
        }
    }
}

// ---------------------------------------------------------------- links

/// The elements a link may hold beside its runs: zero-width marks.
fn is_mark(node: Node<'_, '_>) -> bool {
    ["bookmarkStart", "bookmarkEnd", "commentRangeStart", "commentRangeEnd", "proofErr", "permStart", "permEnd"].iter().any(|n| is_w(node, n))
}

/// The id of the character style "Hyperlink", with Word's definition when the document lacks it.
fn hyperlink_style(styles: &StyleTable) -> (String, Option<String>) {
    match footnote::style_named(styles, "Hyperlink", "character") {
        Some(id) => (id, None),
        None => {
            let id = if styles.styles.contains_key("Hyperlink") { "Hyperlink1" } else { "Hyperlink" };
            let based = footnote::style_named(styles, "Default Paragraph Font", "character").map(|b| format!(r#"<w:basedOn w:val="{b}"/>"#)).unwrap_or_default();
            let markup = format!(
                r#"<w:style w:type="character" w:styleId="{id}"><w:name w:val="Hyperlink"/>{based}<w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>"#
            );
            (id.to_string(), Some(markup))
        }
    }
}

/// The package `bytes`, whose document text holds [`RANGE_START`] and [`RANGE_END`] once each in one paragraph, with the runs
/// between them in a link to `url`.
pub(crate) fn insert_hyperlink(bytes: &[u8], url: &str, tooltip: Option<&str>) -> DltResult<Vec<u8>> {
    let mut package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    let mut rels = write::read_rels(&package, &doc_part)?;
    let styles_name = write::styles_part(&rels, &doc_part);
    let styles_bytes = package.part(&styles_name).ok().map(<[u8]>::to_vec);
    let (style, missing) = hyperlink_style(&StyleTable::parse(styles_bytes.as_deref())?);
    let rel_id = opc::next_rel_id(&rels);

    let xml = replace_text_marks(package.part(&doc_part)?, &[(RANGE_START, START_TAG.to_string()), (RANGE_END, END_TAG.to_string())])?;
    let tree = Tree::parse(&xml)?;
    if tree.root().lookup_namespace_uri(Some("w")) != Some(NS_W) || tree.root().lookup_namespace_uri(Some("r")) != Some(NS_R) {
        return Err(DltError::unsupported("the document part does not use the w and r prefixes"));
    }
    let (start, end, _) = range_ends(&tree)?;
    let parent = start.parent().filter(|p| Some(*p) == end.parent() && is_w(*p, "p")).ok_or_else(|| {
        DltError::unsupported("a link is made of plain runs of one paragraph: the range starts or ends inside a link, field or content control")
    })?;
    let mut inside = Vec::new();
    let mut between = false;
    for child in tree::elements(parent) {
        if child == start {
            between = true;
            continue;
        }
        if child == end {
            break;
        }
        if !between {
            continue;
        }
        let plain_run = is_w(child, "r") && !child.descendants().any(|d| is_w(d, "fldChar") || is_w(d, "instrText"));
        if !plain_run && !is_mark(child) {
            return Err(DltError::unsupported(format!("a link is made of plain runs: the range holds {}", tree::qkey(child))));
        }
        inside.push(child);
    }
    if !inside.iter().any(|c| is_w(*c, "r")) {
        return Err(DltError::invalid("the range holds no run"));
    }
    let style_markup = format!(r#"<w:rStyle w:val="{}"/>"#, bx::escape_attr(&style)?);
    let with_style = |parts: &mut Vec<tree::Part>| tree::set_part(parts, "w:rStyle", props::rpr_rank("w:rStyle").unwrap_or(0), style_markup.clone().into_bytes());
    let mut body = Vec::new();
    for child in &inside {
        let span = tree.span(*child);
        if is_w(*child, "r") {
            let splice = run_properties_splice(&tree, *child, &with_style)?;
            let local = splice.map(|s| bx::Splice { range: s.range.start - span.start..s.range.end - span.start, replacement: s.replacement }).into_iter().collect();
            body.extend(bx::apply(tree.raw(&span), local)?);
        } else {
            body.extend_from_slice(tree.raw(&span));
        }
    }
    let tip = tooltip.map(str::trim).filter(|t| !t.is_empty()).map(|t| bx::escape_attr(t).map(|t| format!(r#" w:tooltip="{t}""#))).transpose()?.unwrap_or_default();
    let link = format!(r#"<w:hyperlink r:id="{rel_id}"{tip} w:history="1">{}</w:hyperlink>"#, String::from_utf8(body).map_err(|e| DltError::invalid(e.to_string()))?);
    let range = tree.span(start).start..tree.span(end).end;
    let rewritten = bx::apply_checked(&xml, vec![bx::Splice { range, replacement: link.into_bytes() }])?;
    package.set_part(&doc_part, rewritten)?;

    rels.push(Relationship { id: rel_id, rel_type: REL_HYPERLINK.to_string(), target: url.to_string(), external: true });
    package.set_part(&opc::rels_part_for(&doc_part), opc::rels_to_xml(&rels))?;
    if let (Some(bytes), Some(markup)) = (styles_bytes, missing) {
        package.set_part(&styles_name, footnote::append_to_root(&bytes, "styles", &markup)?)?;
    }
    package.encode()
}
