//! Word's Insert > Bookmark and References > Cross-reference to a bookmark's text (record 431), written into the package as
//! the engine writes comments and links (`format_marks`): the engine marks the place in the text with private-use characters,
//! writes the package, and this module turns the marks into Word's markup; the engine then reads the document back
//! (`DocxEngine::rebuild`).
//!
//! The markup is Word 16's (Korean Word 16, measured 2026-12-20 with tests/word-oracle/bookmark_ref_cases.py, analysis
//! docs/office/word-bookmark-cross-reference.md):
//! - 책갈피 > 추가: `<w:bookmarkStart w:id="N" w:name="..."/>` before the selected runs and `<w:bookmarkEnd w:id="N"/>` after
//!   them, the two side by side at a caret. A name of the same name moves (Word keeps one).
//! - 상호 참조 (책갈피, 책갈피 텍스트, 하이퍼링크로 삽입): the runs `fldChar begin`, `instrText " REF name \h "`, `fldChar
//!   separate`, the bookmark's text in the run properties of its first run, `fldChar end`. Without the hyperlink box:
//!   `<w:fldSimple w:instr=" REF name ">` around the same result run.

use designllm_contracts::{Artifact, Diagnostic, DltError, DltResult, EngineContext, Id, Operation, TextRange};
use designllm_package::xml as bx;
use roxmltree::Node;

use crate::engine::{self, DocxEngine, Original};
use crate::format_marks::{marked_bytes, with_document_part};
use crate::guard;
use crate::review::{highest_annotation_id, highest_w_id, refuse_marker_text, replace_mark_tracked, replace_text_marks, story_parts, RANGE_END, RANGE_START};
use crate::tree::{is_w, w_attr, Tree};
use crate::write;

/// The most characters of a bookmark name Word keeps.
const NAME_LENGTH: usize = 40;

/// `name` as Word keeps it: its first 40 characters, when it starts with a letter and holds letters, digits and `_` only
/// (Word refuses `1abc`, `a b`, `a-b`; it takes `책갈피1`, `Ab_9`). A leading `_` marks Word's own hidden bookmarks (`_GoBack`,
/// `_Toc...`), which its dialog does not list; it is refused here.
pub(crate) fn bookmark_name(name: &str) -> DltResult<String> {
    let name = name.trim();
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(char::is_alphabetic);
    if !first_ok || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Err(DltError::invalid(format!("bookmark name {name:?} must start with a letter and hold letters, digits and _ only")));
    }
    Ok(name.chars().take(NAME_LENGTH).collect())
}

pub(crate) fn apply(
    engine: &DocxEngine,
    artifact: &Artifact,
    original: &Original,
    operation: &Operation,
    context: &EngineContext<'_>,
) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    // With Track Changes on (record 425, tests/word-oracle/tracked_insert_cases.py mark, xref, xrefplain), Word writes a bookmark
    // as it writes it with tracking off, and a cross-reference as a field whose begin and code runs are one `w:ins`, whose
    // separator run is outside, and whose result and end runs are the next `w:ins` (with or without the hyperlink box).
    let native = engine::native_of(artifact)?;
    let tracking = native.preserved.get(engine::TRACK_REVISIONS).and_then(serde_json::Value::as_bool) == Some(true);
    // The marks are placed with tracking off (`load_state`): they are not text of the document.
    let state = engine::load_state(artifact)?;
    refuse_marker_text(&state.document)?;
    let mark = |paragraph_id: &str, at: u32, mark: char| Operation::ReplaceText {
        range: TextRange { paragraph_id: paragraph_id.to_string(), start: at, end: at },
        text: mark.to_string(),
    };
    let (rewritten, changed, what) = match operation {
        Operation::InsertBookmark { range, name } => {
            let name = bookmark_name(name)?;
            if range.start > range.end {
                return Err(DltError::invalid("the bookmark range starts after its end"));
            }
            let marks = [mark(&range.paragraph_id, range.end, RANGE_END), mark(&range.paragraph_id, range.start, RANGE_START)];
            let bytes = marked_bytes(engine, artifact, state, original, &marks, context)?;
            let id = {
                let package = guard::open_input_package(&bytes)?;
                let doc_part = write::main_document_part(&package)?;
                highest_annotation_id(&package, &story_parts(&package, &doc_part)?)? + 1
            };
            let escaped = bx::escape_attr(&name)?;
            let rewritten = with_document_part(&bytes, |xml| {
                let placed = replace_text_marks(
                    xml,
                    &[(RANGE_START, format!(r#"<w:bookmarkStart w:id="{id}" w:name="{escaped}"/>"#)), (RANGE_END, format!(r#"<w:bookmarkEnd w:id="{id}"/>"#))],
                )?;
                drop_named(&placed, &name, &id.to_string())
            })?;
            (rewritten, vec![range.paragraph_id.clone()], "bookmark")
        }
        Operation::InsertCrossReference { paragraph_id, offset, bookmark, hyperlink } => {
            let bytes = marked_bytes(engine, artifact, state, original, &[mark(paragraph_id, *offset, RANGE_START)], context)?;
            let first_id = if tracking {
                let package = guard::open_input_package(&bytes)?;
                let doc_part = write::main_document_part(&package)?;
                highest_w_id(&package, &story_parts(&package, &doc_part)?)? + 1
            } else {
                0
            };
            let rewritten = with_document_part(&bytes, |xml| {
                let (run_properties, text) = bookmark_result(xml, bookmark)?;
                let name = bx::escape_attr(bookmark)?;
                let result = if text.is_empty() { String::new() } else { format!("<w:r>{run_properties}{}</w:r>", write::text_markup(&text)?) };
                let markup = if tracking {
                    let code = if *hyperlink { format!(r#" REF {name} \h "#) } else { format!(" REF {name} ") };
                    let (author, date) = (bx::escape_attr(crate::model::REVISION_AUTHOR)?, crate::model::now_utc());
                    let ins = |id: i64| format!(r#"<w:ins w:id="{id}" w:author="{author}" w:date="{date}">"#);
                    format!(
                        r#"{}<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve">{code}</w:instrText></w:r></w:ins><w:r><w:fldChar w:fldCharType="separate"/></w:r>{}{result}<w:r><w:fldChar w:fldCharType="end"/></w:r></w:ins>"#,
                        ins(first_id),
                        ins(first_id + 1)
                    )
                } else if *hyperlink {
                    format!(
                        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> REF {name} \h </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>{result}<w:r><w:fldChar w:fldCharType="end"/></w:r>"#
                    )
                } else {
                    format!(r#"<w:fldSimple w:instr=" REF {name} ">{result}</w:fldSimple>"#)
                };
                if tracking {
                    // Inside text typed with Track Changes on, the field splits that insertion (a change holds no other).
                    replace_mark_tracked(xml, RANGE_START, &markup, &mut (first_id + 2))
                } else {
                    replace_text_marks(xml, &[(RANGE_START, markup)])
                }
            })?;
            (rewritten, vec![paragraph_id.clone()], "cross-reference")
        }
        other => return Err(DltError::invalid(format!("{} is not a bookmark edit", other.name()))),
    };
    let next = engine.rebuild(artifact, &rewritten, what, context)?;
    Ok((next, changed, Vec::new()))
}

/// `xml` without the bookmark named `name` other than the one of id `keep`: Word keeps one bookmark of a name, the newest.
fn drop_named(xml: &[u8], name: &str, keep: &str) -> DltResult<Vec<u8>> {
    let tree = Tree::parse(xml)?;
    let old: Vec<String> = tree
        .root()
        .descendants()
        .filter(|n| is_w(*n, "bookmarkStart") && w_attr(*n, "name") == Some(name))
        .filter_map(|n| w_attr(n, "id").map(str::to_string))
        .filter(|id| id != keep)
        .collect();
    if old.is_empty() {
        return Ok(xml.to_vec());
    }
    let splices = tree
        .root()
        .descendants()
        .filter(|n| (is_w(*n, "bookmarkStart") || is_w(*n, "bookmarkEnd")) && w_attr(*n, "id").is_some_and(|id| old.iter().any(|o| o == id)))
        .map(|n| bx::remove_element(&tree.span(n)))
        .collect();
    bx::apply_checked(xml, splices)
}

/// The run properties of the first run with text inside the bookmark `name` of the document part `xml` (raw, empty when it has
/// none) and the bookmark's text. The bookmark lies in one paragraph.
fn bookmark_result(xml: &[u8], name: &str) -> DltResult<(String, String)> {
    let tree = Tree::parse(xml)?;
    let start = tree
        .root()
        .descendants()
        .find(|n| is_w(*n, "bookmarkStart") && w_attr(*n, "name") == Some(name))
        .ok_or_else(|| DltError::invalid(format!("the document has no bookmark {name:?}")))?;
    let id = w_attr(start, "id").ok_or_else(|| DltError::invalid(format!("bookmark {name:?} has no id")))?;
    let paragraph = |node: Node<'_, '_>| node.ancestors().find(|a| is_w(*a, "p")).map(|p| p.id());
    let mut properties = None;
    let mut text = String::new();
    let mut ended = false;
    for node in tree.root().descendants().skip_while(|n| *n != start).skip(1).filter(|n| n.is_element()) {
        if is_w(node, "bookmarkEnd") && w_attr(node, "id") == Some(id) {
            if paragraph(node) != paragraph(start) {
                return Err(DltError::unsupported(format!("bookmark {name:?} spans paragraphs; a cross-reference to it is not measured")));
            }
            ended = true;
            break;
        }
        // The text of runs that are not deleted.
        if is_w(node, "t") && node.parent().is_some_and(|r| is_w(r, "r")) && !node.ancestors().any(|a| is_w(a, "del")) {
            let run = node.parent().expect("a run");
            if paragraph(node) != paragraph(start) {
                return Err(DltError::unsupported(format!("bookmark {name:?} spans paragraphs; a cross-reference to it is not measured")));
            }
            if properties.is_none() {
                let rpr = run.children().find(|c| is_w(*c, "rPr")).map(|c| String::from_utf8_lossy(tree.raw(&tree.span(c))).into_owned());
                properties = Some(rpr.unwrap_or_default());
            }
            text.push_str(node.text().unwrap_or_default());
        }
    }
    if !ended {
        return Err(DltError::invalid(format!("bookmark {name:?} has no end")));
    }
    Ok((properties.unwrap_or_default(), text))
}
