//! Word's References > Insert Caption (record 432), written into the package as the engine writes bookmarks
//! (`bookmark.rs`): the engine marks the caption's place with a private-use character (in the text at a caret, else in a new
//! paragraph below or above the table or picture), writes the package, turns the mark into Word's markup, reads the document
//! back and numbers the captions of the label again.
//!
//! Word 16 (Korean, measured 2026-12-20 with tests/word-oracle/caption_cases.py, analysis docs/office/word-caption-insert.md):
//! - a picture or table selected: a new paragraph of the caption style below it (above it with Position above); the paragraph
//!   before a caption below, or the caption above, takes `w:keepNext` (for a table below, the last paragraph of its last cell);
//! - a caret in text (no object selected): the caption goes in at the caret and the paragraph takes the caption style;
//! - the caption: the label and a space, the field `SEQ label \* ARABIC` with the result in a `w:noProof` run, then the title;
//!   with "exclude label", the field alone. Word writes the field as runs (`fldChar`) for the label 표 and as `w:fldSimple` for
//!   Figure; the runs are written here for every label, since the engine updates the result of a field of runs only;
//! - inserting a caption numbers the captions of its label again in document order;
//! - a document without the caption style takes Word's: `caption`, based on the default paragraph style, `uiPriority` 35,
//!   bold, 10 pt.
//!
//! Record 441 (tests/word-oracle/caption_more_cases.py, docs/office/word-caption-more.md): a picture or table in a table cell
//! takes its caption in its cell, below or above it, by the same rules; the label's number format is the `\*` switch
//! (`ARABIC`, `ROMAN`, `roman`, `ALPHABETIC`, `alphabetic`, `CIRCLENUM`, `GANADA`, `CHOSUNG`), and when it changes Word
//! rewrites the label's captions already in the document to it. Neither is measured with Track Changes on, where both are
//! refused.

use designllm_contracts::{Artifact, Diagnostic, DltError, DltResult, EngineContext, FlowBlock, Id, Operation, Paragraph, ParagraphFormat, TextRange, TextRun};
use designllm_package::xml as bx;
use roxmltree::Node;

/// The `\*` switches of Word's caption numbering formats (record 441).
const NUMBER_FORMATS: [&str; 8] = ["ARABIC", "ROMAN", "roman", "ALPHABETIC", "alphabetic", "CIRCLENUM", "GANADA", "CHOSUNG"];

use crate::engine::{self, DocxEngine, Original};
use crate::format_marks::marked_bytes;
use crate::guard;
use crate::props;
use crate::review::{highest_w_id, refuse_marker_text, replace_mark_tracked, replace_text_marks, story_parts, RANGE_START};
use crate::styles::StyleTable;
use crate::tree::{self, is_w, w_attr, Tree};
use crate::write;

/// Where the caption goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// At a caret in the text; the paragraph takes the caption style.
    Caret,
    /// A new paragraph below the block before it.
    Below,
    /// A new paragraph above the block after it.
    Above,
}

/// `label` as a `SEQ` identifier: one word without the characters a field instruction quotes or switches with.
fn caption_label(label: &str) -> DltResult<String> {
    let label = label.trim();
    if label.is_empty() || label.chars().any(|c| c.is_whitespace() || matches!(c, '\\' | '"')) {
        return Err(DltError::invalid(format!("caption label {label:?} must be one word (그림, 표, 수식)")));
    }
    Ok(label.to_string())
}

pub(crate) fn apply(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    operation: &Operation,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let Operation::InsertCaption { target_id, offset, label, title, above, exclude_label, number_format } = operation else {
        return Err(DltError::invalid(format!("{} is not a caption", operation.name())));
    };
    let native = engine::native_of(artifact)?;
    let tracking = native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true);
    let label = caption_label(label)?;
    if let Some(format) = number_format.as_deref().filter(|f| !NUMBER_FORMATS.contains(f)) {
        return Err(DltError::invalid(format!("caption number format {format:?} is not one of {}", NUMBER_FORMATS.join(", "))));
    }
    let mut state = engine::load_state(artifact)?;
    refuse_marker_text(&state.document)?;
    let mark = RANGE_START.to_string();
    let (marks, place, mut changed): (Vec<Operation>, Place, Vec<Id>) = if designllm_flow::tree::find_paragraph(&state.document, target_id).is_some() {
        let range = TextRange { paragraph_id: target_id.clone(), start: *offset, end: *offset };
        (vec![Operation::ReplaceText { range, text: mark }], Place::Caret, vec![target_id.clone()])
    } else {
        let id = designllm_contracts::new_id();
        let paragraph = Paragraph {
            id: id.clone(),
            runs: vec![TextRun { id: String::new(), text: mark, style: Default::default(), protected: false }],
            style_ref: None,
            format: ParagraphFormat::default(),
        };
        let place = if *above { Place::Above } else { Place::Below };
        let top = state.document.sections.iter().find_map(|section| section.blocks.iter().position(|block| is_target(block, target_id)).map(|i| (section.id.clone(), i)));
        if let Some((section_id, index)) = top {
            let at = if *above { index } else { index + 1 };
            let insert = Operation::InsertFlowBlock { section_id, index: at as u32, block: FlowBlock::Paragraph(paragraph) };
            (vec![insert], place, vec![id])
        } else {
            // A picture or table in a table cell: the caption paragraph goes in the same cell (record 441).
            if tracking {
                return Err(DltError::unsupported("a caption in a table cell is not inserted while Track Changes is on (not measured against Word)"));
            }
            // The paragraph gets its ids and records as `InsertFlowBlock` gives a new one.
            let (prepared, records) = crate::ops::prepare_block(&state, &FlowBlock::Paragraph(paragraph), &original.styles, context.assets)?;
            let FlowBlock::Paragraph(paragraph) = prepared else {
                return Err(DltError::invalid("the caption is not a paragraph"));
            };
            if !state.document.sections.iter_mut().any(|section| insert_in_cells(&mut section.blocks, target_id, &paragraph, *above)) {
                return Err(DltError::invalid(format!("{target_id} is not a paragraph, nor a table or picture of the body or of a table cell")));
            }
            state.records.extend(records);
            (Vec::new(), place, vec![id])
        }
    };
    // The mark is placed with tracking off (`load_state`): it is not text of the document. With Track Changes on the caption
    // is written as Word writes it (record 425, `Tracked`).
    let bytes = marked_bytes(engine, artifact, state, original, &marks, context)?;
    let tracked = if tracking {
        let package = guard::open_input_package(&bytes)?;
        let doc_part = write::main_document_part(&package)?;
        let next = highest_w_id(&package, &story_parts(&package, &doc_part)?)? + 1;
        let attrs = format!(r#" w:author="{}" w:date="{}""#, bx::escape_attr(crate::model::REVISION_AUTHOR)?, crate::model::now_utc());
        Some(Tracked { attrs, next })
    } else {
        None
    };
    let rewritten = write_caption(&bytes, &label, title, *exclude_label, place, number_format.as_deref(), tracked)?;
    let mut next = engine.rebuild(artifact, &rewritten, "caption", context)?;
    let mut state = engine::load_state(&next)?;
    // The captions after it take their new numbers as tracked changes too (Word: `<w:ins>2</w:ins><w:del>1</w:del>`).
    state.track_revisions = tracking;
    for id in crate::fields::update_sequence(&next, &mut state, context, &label)? {
        if !changed.contains(&id) {
            changed.push(id);
        }
    }
    engine::store_state(&mut next, state)?;
    Ok((next, changed, Vec::new()))
}

/// The revision marks of a caption inserted while Track Changes is on (record 425, tests/word-oracle/tracked_insert_cases.py
/// cap, captitle, cappic, cappicjc, capabove, captab, captababove; Word 16):
/// - the label, the field's begin and its code are one `w:ins`, the separator run is outside, the result, the end and the title
///   are the next `w:ins`;
/// - at a caret the paragraph takes the caption style with a `w:pPrChange` of its old properties; its mark is not tracked;
/// - below a picture the picture's paragraph is split after it: its mark is the inserted one, and it takes `w:keepNext` with a
///   `w:pPrChange`; the caption's paragraph keeps the old mark, so it keeps the old properties (a centred picture, a centred
///   caption) in the caption style, with a `w:pPrChange` of them;
/// - below a table the caption's paragraph mark is inserted, and the last paragraph of the table takes `w:keepNext` with a
///   `w:pPrChange`;
/// - above a table or a picture the caption's paragraph mark is inserted, the paragraph takes `w:keepNext`, and its
///   `w:pPrChange` holds no properties.
struct Tracked {
    /// ` w:author="…" w:date="…"`.
    attrs: String,
    /// The next `w:id`.
    next: i64,
}

impl Tracked {
    /// The start tag of a revision element `name` (`<w:ins …>`), `/>` closing it when `empty`.
    fn open(&mut self, name: &str, empty: bool) -> String {
        let id = self.next;
        self.next += 1;
        format!(r#"<w:{name} w:id="{id}"{}{}>"#, self.attrs, if empty { "/" } else { "" })
    }

    /// A `w:pPrChange` holding `old` (a `w:pPr`).
    fn properties_change(&mut self, old: &[u8]) -> DltResult<Vec<u8>> {
        let mut bytes = self.open("pPrChange", false).into_bytes();
        bytes.extend_from_slice(old);
        bytes.extend_from_slice(b"</w:pPrChange>");
        Ok(bytes)
    }
}

fn is_target(block: &FlowBlock, target_id: &str) -> bool {
    matches!(block, FlowBlock::Table(t) if t.id == target_id) || matches!(block, FlowBlock::Image(n) if n.id == target_id)
}

/// Puts `paragraph` above or below the table or picture `target_id` in the table cell (at any depth under `blocks`) that holds
/// it. False when no cell holds it.
fn insert_in_cells(blocks: &mut [FlowBlock], target_id: &str, paragraph: &Paragraph, above: bool) -> bool {
    for block in blocks.iter_mut() {
        let FlowBlock::Table(table) = block else { continue };
        for cell in table.rows.iter_mut().flatten() {
            if let Some(index) = cell.blocks.iter().position(|b| is_target(b, target_id)) {
                cell.blocks.insert(if above { index } else { index + 1 }, FlowBlock::Paragraph(paragraph.clone()));
                return true;
            }
            if insert_in_cells(&mut cell.blocks, target_id, paragraph, above) {
                return true;
            }
        }
    }
    false
}

/// The `\*` switch of a `SEQ` instruction, if it has one.
fn format_switch(instruction: &str) -> Option<&str> {
    let words: Vec<&str> = instruction.split_whitespace().collect();
    words.iter().position(|w| *w == "\\*").and_then(|i| words.get(i + 1).copied()).or_else(|| words.iter().find_map(|w| w.strip_prefix("\\*").filter(|f| !f.is_empty())))
}

/// `instruction` (a `SEQ` field of the label) with its `\*` switch set to `format`, added after the identifier when it has
/// none.
fn with_format(instruction: &str, format: &str) -> String {
    let words: Vec<&str> = instruction.split_whitespace().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    let mut set = false;
    while i < words.len() {
        if words[i] == "\\*" && i + 1 < words.len() && !set {
            out.push(format!("\\* {format}"));
            set = true;
            i += 2;
            continue;
        }
        if let Some(_old) = words[i].strip_prefix("\\*").filter(|f| !f.is_empty() && !set) {
            out.push(format!("\\* {format}"));
            set = true;
            i += 1;
            continue;
        }
        out.push(words[i].to_string());
        i += 1;
    }
    if !set {
        out.insert(2.min(out.len()), format!("\\* {format}"));
    }
    format!(" {} ", out.join(" "))
}

/// Whether `instruction` is a `SEQ` field of `label`.
fn sequence_of(instruction: &str, label: &str) -> bool {
    let mut words = instruction.split_whitespace();
    words.next().is_some_and(|w| w.eq_ignore_ascii_case("SEQ")) && words.next() == Some(label)
}

/// The document part `xml` with the `\*` switch of every `SEQ` field of `label` set to `format` (record 441: Word rewrites a
/// label's captions to its new numbering format). An instruction split over `w:instrText` elements whose first one holds no
/// more than `SEQ label` is left alone.
fn reformat_sequences(xml: &[u8], label: &str, format: &str) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(xml)?;
    let mut splices = Vec::new();
    for node in tree.root().descendants() {
        if is_w(node, "instrText") {
            let Some(text) = node.text() else { continue };
            if sequence_of(text, label) && format_switch(text) != Some(format) {
                splices.push(bx::set_text(xml, &tree.span(node), &with_format(text, format))?);
            }
        } else if is_w(node, "fldSimple") {
            let Some(instruction) = w_attr(node, "instr") else { continue };
            if sequence_of(instruction, label) && format_switch(instruction) != Some(format) {
                splices.push(bx::set_attribute(xml, &tree.span(node), "w:instr", &with_format(instruction, format))?);
            }
        }
    }
    if splices.is_empty() {
        return Ok(xml.to_vec());
    }
    bx::apply_checked(xml, splices)
}

/// The format of the first `SEQ` field of `label` in the document part `xml`, if it names one of Word's caption formats.
fn label_format(xml: &[u8], label: &str) -> DltResult<Option<String>> {
    let tree = Tree::parse(xml)?;
    Ok(tree
        .root()
        .descendants()
        .find_map(|node| {
            let instruction = if is_w(node, "instrText") { node.text() } else if is_w(node, "fldSimple") { w_attr(node, "instr") } else { None }?;
            sequence_of(instruction, label).then(|| format_switch(instruction).unwrap_or("ARABIC").to_string())
        })
        .filter(|format| NUMBER_FORMATS.contains(&format.as_str())))
}

/// The package `bytes` with the caption at the mark and the caption style defined, numbered in `number_format` (else in the
/// format of the label's captions, else `ARABIC`); the label's other captions take `number_format` too.
fn write_caption(
    bytes: &[u8],
    label: &str,
    title: &str,
    exclude_label: bool,
    place: Place,
    number_format: Option<&str>,
    mut tracked: Option<Tracked>,
) -> DltResult<Vec<u8>> {
    let mut package = guard::open_input_package(bytes)?;
    let doc_part = write::main_document_part(&package)?;
    let rels = write::read_rels(&package, &doc_part)?;
    let styles_name = write::styles_part(&rels, &doc_part);
    let styles_bytes = package.part(&styles_name).map_err(|_| DltError::unsupported("the document has no styles part for the caption style"))?.to_vec();
    let table = StyleTable::parse(Some(&styles_bytes))?;
    let style_id = match crate::footnote::style_named(&table, "caption", "paragraph") {
        Some(id) => id,
        None => {
            let mut id = "Caption".to_string();
            let mut n = 1;
            while table.styles.contains_key(&id) {
                id = format!("Caption{n}");
                n += 1;
            }
            let based = table.default_paragraph_style().map(|base| format!(r#"<w:basedOn w:val="{}"/><w:next w:val="{}"/>"#, bx::escape_attr(base).unwrap_or_default(), bx::escape_attr(base).unwrap_or_default())).unwrap_or_default();
            let definition = format!(
                r#"<w:style w:type="paragraph" w:styleId="{id}"><w:name w:val="caption"/>{based}<w:uiPriority w:val="35"/><w:unhideWhenUsed/><w:qFormat/><w:rPr><w:b/><w:bCs/><w:sz w:val="20"/></w:rPr></w:style>"#
            );
            package.set_part(&styles_name, crate::footnote::append_to_root(&styles_bytes, "styles", &definition)?)?;
            id
        }
    };
    let mut xml = package.part(&doc_part)?.to_vec();
    let format = match number_format {
        Some(format) => {
            let reformatted = reformat_sequences(&xml, label, format)?;
            if tracked.is_some() && reformatted != xml {
                return Err(DltError::unsupported("a new number format for the captions already in the document is not set while Track Changes is on (not measured against Word)"));
            }
            xml = reformatted;
            format.to_string()
        }
        None => label_format(&xml, label)?.unwrap_or_else(|| "ARABIC".to_string()),
    };
    let styled = match tracked.as_mut() {
        Some(tracked) => style_tracked(&xml, &style_id, place, tracked)?,
        None => style_paragraph(&xml, &style_id, place)?,
    };
    let instruction = bx::escape_text(&format!(" SEQ {label} \\* {format} "))?;
    let label_run = if exclude_label { String::new() } else { format!("<w:r>{}</w:r>", write::text_markup(&format!("{label} "))?) };
    let code = format!(r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve">{instruction}</w:instrText></w:r>"#);
    let separate = r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
    let result = r#"<w:r><w:rPr><w:noProof/></w:rPr><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
    let title_run = if title.is_empty() { String::new() } else { format!("<w:r>{}</w:r>", write::text_markup(title)?) };
    let placed = match tracked.as_mut() {
        Some(tracked) => {
            let first = tracked.open("ins", false);
            let second = tracked.open("ins", false);
            let markup = format!("{first}{label_run}{code}</w:ins>{separate}{second}{result}{title_run}</w:ins>");
            replace_mark_tracked(&styled, RANGE_START, &markup, &mut tracked.next)?
        }
        None => replace_text_marks(&styled, &[(RANGE_START, format!("{label_run}{code}{separate}{result}{title_run}"))])?,
    };
    package.set_part(&doc_part, placed)?;
    package.encode()
}

/// The paragraph holding the mark of `xml` in the caption style `style_id`, and `w:keepNext` on the caption above its block
/// or on the paragraph before a caption below its block.
fn style_paragraph(xml: &[u8], style_id: &str, place: Place) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(xml)?;
    let paragraph = tree
        .root()
        .descendants()
        .find(|n| is_w(*n, "t") && n.text().is_some_and(|t| t.contains(RANGE_START)))
        .and_then(|t| t.ancestors().find(|a| is_w(*a, "p")))
        .ok_or_else(|| DltError::invalid("the caption mark is not in a paragraph of the document part"))?;
    let style = format!(r#"<w:pStyle w:val="{}"/>"#, bx::escape_attr(style_id)?);
    let keep = if place == Place::Above { "<w:keepNext/>" } else { "" };
    let mut splices = vec![if place == Place::Caret {
        set_properties(xml, &tree, paragraph, Some(&style), keep)?
    } else {
        // The new paragraph takes Word's caption paragraph properties alone: the style, and keep with next above its block.
        match paragraph.children().find(|c| is_w(*c, "pPr")) {
            Some(ppr) => bx::replace_element(&tree.span(ppr), &format!("<w:pPr>{style}{keep}</w:pPr>")),
            None => set_properties(xml, &tree, paragraph, Some(&style), keep)?,
        }
    }];
    if place == Place::Below {
        let before = paragraph.prev_sibling_element();
        let held = match before {
            Some(node) if is_w(node, "p") => Some(node),
            Some(node) if is_w(node, "tbl") => node.descendants().filter(|n| is_w(*n, "p")).last(),
            _ => None,
        };
        if let Some(held) = held.filter(|p| !has_keep_next(*p)) {
            splices.push(set_properties(xml, &tree, held, None, "<w:keepNext/>")?);
        }
    }
    bx::apply_checked(xml, splices)
}

/// `style_paragraph` with Track Changes on (`Tracked`).
fn style_tracked(xml: &[u8], style_id: &str, place: Place, tracked: &mut Tracked) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(xml)?;
    let paragraph = tree
        .root()
        .descendants()
        .find(|n| is_w(*n, "t") && n.text().is_some_and(|t| t.contains(RANGE_START)))
        .and_then(|t| t.ancestors().find(|a| is_w(*a, "p")))
        .ok_or_else(|| DltError::invalid("the caption mark is not in a paragraph of the document part"))?;
    let style =format!(r#"<w:pStyle w:val="{}"/>"#, bx::escape_attr(style_id)?).into_bytes();
    let rank = |key: &str| props::ppr_rank(key).unwrap_or(u32::MAX);
    let keep = || b"<w:keepNext/>".to_vec();
    let mut splices = Vec::new();
    match place {
        Place::Caret => {
            let mut parts = ppr_parts(&tree, paragraph);
            let styled = ppr_child(paragraph, "pStyle").and_then(|s| w_attr(s, "val")) == Some(style_id);
            if !styled {
                if !tree::has_part(&parts, "w:pPrChange") {
                    let change = tracked.properties_change(&old_properties(&parts))?;
                    tree::set_part(&mut parts, "w:pPrChange", rank("w:pPrChange"), change);
                }
                tree::set_part(&mut parts, "w:pStyle", rank("w:pStyle"), style);
            }
            splices.push(put_ppr(xml, &tree, paragraph, &parts)?);
        }
        Place::Below => match paragraph.prev_sibling_element() {
            // The picture's paragraph is split after the picture: it ends with the inserted mark, and the caption keeps its old
            // mark and properties.
            Some(before) if is_w(before, "p") => {
                let mut held = ppr_parts(&tree, before);
                if tree::has_part(&held, "w:sectPr") {
                    return Err(DltError::unsupported("a caption is not inserted with Track Changes on below a picture that ends a section"));
                }
                let old = match ppr_child(before, "pPrChange") {
                    Some(change) => {
                        let old = change.children().find(|c| is_w(*c, "pPr")).ok_or_else(|| DltError::unsupported("a w:pPrChange without its old w:pPr"))?;
                        tree.raw(&tree.span(old)).to_vec()
                    }
                    None => old_properties(&held),
                };
                let mut caption: Vec<tree::Part> = held.iter().filter(|p| !matches!(p.key.as_str(), "w:pPrChange" | "w:sectPr")).cloned().collect();
                tree::set_part(&mut caption, "w:pStyle", rank("w:pStyle"), style);
                tree::set_part(&mut caption, "w:pPrChange", rank("w:pPrChange"), tracked.properties_change(&old)?);
                if !tree::has_part(&held, "w:keepNext") {
                    if !tree::has_part(&held, "w:pPrChange") {
                        let change = tracked.properties_change(&old)?;
                        tree::set_part(&mut held, "w:pPrChange", rank("w:pPrChange"), change);
                    }
                    tree::set_part(&mut held, "w:keepNext", rank("w:keepNext"), keep());
                }
                insert_mark(before, &mut held, tracked)?;
                splices.push(put_ppr(xml, &tree, before, &held)?);
                splices.push(put_ppr(xml, &tree, paragraph, &caption)?);
            }
            Some(before) if is_w(before, "tbl") => {
                if let Some(last) = before.descendants().filter(|n| is_w(*n, "p")).last().filter(|p| !has_keep_next(*p)) {
                    let mut parts = ppr_parts(&tree, last);
                    if !tree::has_part(&parts, "w:pPrChange") {
                        let change = tracked.properties_change(&old_properties(&parts))?;
                        tree::set_part(&mut parts, "w:pPrChange", rank("w:pPrChange"), change);
                    }
                    tree::set_part(&mut parts, "w:keepNext", rank("w:keepNext"), keep());
                    splices.push(put_ppr(xml, &tree, last, &parts)?);
                }
                let mut caption = vec![tree::Part { key: "w:pStyle".into(), rank: rank("w:pStyle"), bytes: style }];
                insert_mark(paragraph, &mut caption, tracked)?;
                splices.push(put_ppr(xml, &tree, paragraph, &caption)?);
            }
            _ => return Err(DltError::unsupported("a caption below this block is not inserted with Track Changes on")),
        },
        Place::Above => {
            let mut caption = vec![tree::Part { key: "w:pStyle".into(), rank: rank("w:pStyle"), bytes: style }];
            tree::set_part(&mut caption, "w:keepNext", rank("w:keepNext"), keep());
            insert_mark(paragraph, &mut caption, tracked)?;
            let change = tracked.properties_change(b"<w:pPr/>")?;
            tree::set_part(&mut caption, "w:pPrChange", rank("w:pPrChange"), change);
            splices.push(put_ppr(xml, &tree, paragraph, &caption)?);
        }
    }
    bx::apply_checked(xml, splices)
}

/// The children of the `w:pPr` of `paragraph` (none without one).
fn ppr_parts(tree: &Tree<'_>, paragraph: Node<'_, '_>) -> Vec<tree::Part> {
    paragraph.children().find(|c| is_w(*c, "pPr")).map(|ppr| tree::parts_of(tree, ppr, props::ppr_rank)).unwrap_or_default()
}

/// The `w:pPr` a `w:pPrChange` keeps of the properties `parts`: all but the mark, the section break and an earlier change.
fn old_properties(parts: &[tree::Part]) -> Vec<u8> {
    let kept: Vec<tree::Part> = parts.iter().filter(|p| !matches!(p.key.as_str(), "w:rPr" | "w:sectPr" | "w:pPrChange")).cloned().collect();
    if kept.is_empty() {
        b"<w:pPr/>".to_vec()
    } else {
        tree::assemble(b"<w:pPr>", &kept, "w:pPr")
    }
}

/// The child `name` of the `w:pPr` of `paragraph`.
fn ppr_child<'a, 'i>(paragraph: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    paragraph.children().find(|c| is_w(*c, "pPr")).and_then(|ppr| ppr.children().find(|c| is_w(*c, name)))
}

/// The paragraph mark of the properties `parts` (those of `paragraph`, or new ones) marked inserted: `w:ins` first in
/// its `w:rPr` (CT_ParaRPr). A mark that is a tracked change already is refused.
fn insert_mark(paragraph: Node<'_, '_>, parts: &mut Vec<tree::Part>, tracked: &mut Tracked) -> DltResult<()> {
    if ppr_child(paragraph, "rPr").is_some_and(|rpr| rpr.children().any(|c| ["ins", "del", "moveFrom", "moveTo"].iter().any(|name| is_w(c, name)))) {
        return Err(DltError::unsupported("a caption is not inserted with Track Changes on beside a paragraph mark that is a tracked change"));
    }
    let ins = tracked.open("ins", true);
    let rpr = match parts.iter().find(|p| p.key == "w:rPr") {
        Some(rpr) => {
            let end = tree::start_tag_len(&rpr.bytes)?;
            if rpr.bytes[..end].ends_with(b"/>") {
                format!("<w:rPr>{ins}</w:rPr>").into_bytes()
            } else {
                [&rpr.bytes[..end], ins.as_bytes(), &rpr.bytes[end..]].concat()
            }
        }
        None => format!("<w:rPr>{ins}</w:rPr>").into_bytes(),
    };
    tree::set_part(parts, "w:rPr", props::ppr_rank("w:rPr").unwrap_or(u32::MAX), rpr);
    Ok(())
}

/// One splice giving `paragraph` the `w:pPr` of `parts` in place of its own.
fn put_ppr(xml: &[u8], tree: &Tree<'_>, paragraph: Node<'_, '_>, parts: &[tree::Part]) -> DltResult<bx::Splice> {
    let ppr = String::from_utf8(tree::assemble(b"<w:pPr>", parts, "w:pPr")).map_err(|e| DltError::invalid(e.to_string()))?;
    match paragraph.children().find(|c| is_w(*c, "pPr")) {
        Some(old) => Ok(bx::replace_element(&tree.span(old), &ppr)),
        None => {
            let first = paragraph.children().find(|c| c.is_element()).map(|c| tree.span(c).start);
            bx::insert_child(xml, &tree.span(paragraph), first, &ppr)
        }
    }
}

fn has_keep_next(paragraph: Node<'_, '_>) -> bool {
    paragraph.children().find(|c| is_w(*c, "pPr")).is_some_and(|ppr| ppr.children().any(|c| is_w(c, "keepNext") && w_attr(c, "val").is_none_or(|v| !matches!(v, "0" | "false" | "off"))))
}

/// One splice giving `paragraph` the paragraph style `style` (in place of its own) and then `after_style` (`w:keepNext`), in the
/// order of CT_PPrBase (`w:pStyle`, `w:keepNext`, ...).
fn set_properties(xml: &[u8], tree: &Tree<'_>, paragraph: Node<'_, '_>, style: Option<&str>, after_style: &str) -> DltResult<bx::Splice> {
    let ppr = paragraph.children().find(|c| is_w(*c, "pPr"));
    let Some(ppr) = ppr else {
        let first = paragraph.children().find(|c| c.is_element()).map(|c| tree.span(c).start);
        return bx::insert_child(xml, &tree.span(paragraph), first, &format!("<w:pPr>{}{after_style}</w:pPr>", style.unwrap_or_default()));
    };
    let old_style = ppr.children().find(|c| is_w(*c, "pStyle"));
    let keep = if after_style.is_empty() || ppr.children().any(|c| is_w(c, "keepNext")) { "" } else { after_style };
    match (old_style, style) {
        (Some(old), Some(style)) => Ok(bx::replace_element(&tree.span(old), &format!("{style}{keep}"))),
        (Some(old), None) => Ok(bx::insert_at(tree.span(old).end, keep)),
        (None, style) => {
            let first = ppr.children().find(|c| c.is_element()).map(|c| tree.span(c).start);
            bx::insert_child(xml, &tree.span(ppr), first, &format!("{}{keep}", style.unwrap_or_default()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_package::Package;

    /// A document without the caption style takes Word's (Korean Word 16 adds it on Insert Caption): `caption`, based on the
    /// default paragraph style, bold, 10 pt; the paragraph at the caret takes it.
    #[test]
    fn a_document_without_the_caption_style_takes_words() {
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        let styles = String::from_utf8(package.part("word/styles.xml").unwrap().to_vec()).unwrap();
        let start = styles.find(r#"<w:style w:type="paragraph" w:styleId="Caption">"#).expect("the template's caption style");
        let end = start + styles[start..].find("</w:style>").unwrap() + "</w:style>".len();
        package.set_part("word/styles.xml", format!("{}{}", &styles[..start], &styles[end..]).into_bytes()).unwrap();
        let document = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
        let at = document.find("<w:body>").unwrap() + "<w:body>".len();
        package.set_part("word/document.xml", format!("{}<w:p><w:r><w:t>{RANGE_START}</w:t></w:r></w:p>{}", &document[..at], &document[at..]).into_bytes()).unwrap();
        let written = Package::open(&write_caption(&package.encode().unwrap(), "표", "", false, Place::Caret, None, None).unwrap()).unwrap();
        let styles = String::from_utf8(written.part("word/styles.xml").unwrap().to_vec()).unwrap();
        assert!(
            styles.contains(r#"<w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="35"/><w:unhideWhenUsed/><w:qFormat/><w:rPr><w:b/><w:bCs/><w:sz w:val="20"/></w:rPr></w:style>"#),
            "{styles}"
        );
        let document = String::from_utf8(written.part("word/document.xml").unwrap().to_vec()).unwrap();
        assert!(document.contains(r#"<w:p><w:pPr><w:pStyle w:val="Caption"/></w:pPr><w:r><w:t xml:space="preserve">표 </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r>"#), "{document}");
    }
}
