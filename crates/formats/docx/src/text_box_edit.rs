//! Text edits inside the text boxes of a DOCX body (record 434): typing, Enter, and Backspace or Delete across a paragraph's
//! edge in the paragraphs of a box's `w:txbxContent`.
//!
//! The box is not in the flow model: its run is a protected atom that the save writes from the original package, and the
//! layout reads its text from there (`drawing.rs`). An edit therefore rewrites the box in the original package and makes the
//! result the artifact's native base, as a header or footer edit does (`story.rs`, `engine::rebase_on_package`). The box's
//! paragraphs are edited as body paragraphs are: the content of the box is opened as the body of a document of its own (the
//! same package, its document part's body replaced by the box's paragraphs), the body operations run on it, and the written
//! body goes back into the box. So the box's runs, properties and Word's rules for Enter and joins are the body's.
//!
//! The paragraphs of a box's own text are named by their place, `{run}#text#p{n}` ([`paragraph_id`]), in the drawing's source
//! map (`drawing::box_text`) and in the window's key [`designllm_contracts::DOCX_TEXT_BOXES_KEY`] ([`store`]): `replace_text`
//! takes such a paragraph, `split_paragraph` names its new paragraph by the next place, and `merge_paragraphs` joins a box
//! paragraph and the next one. A change set holding them edits one box and has at most one split or join, last.
//!
//! Word 16 (measured 2026-12-20, tests/word-oracle/textbox_edit_cases.py, docs/office/word-text-box-edit.md) writes the edited
//! paragraphs into the `w:txbxContent` of the `mc:Choice` and of the `mc:Fallback` alike, so the fallback is kept in step with the
//! choice; a box with no fallback is written without one, and a VML box stays VML.
//!
//! With Track Changes on, Word 16 (measured 2026-12-20, tests/word-oracle/textbox_track_cases.py, record 450) writes the box's
//! edits as it writes the body's: typed text in `w:ins`, deleted text in `w:del` with `w:delText`, the mark of a paragraph
//! Enter made marked inserted and the mark a join took marked deleted (`w:pPr/w:rPr`), the same in the choice and the
//! fallback. The box's document of its own is edited with Track Changes on, so the body's rules write them; the ids of the new
//! changes are renumbered past the document part's, so that no two annotations share one.
//!
//! Refused (nothing is written): a box drawn from its `mc:Fallback`, a branch with more than one `w:txbxContent` (a group or a
//! box in a box), a box run inside a link or a tracked change or copied by a paste, and an edit that would need more than the
//! document part (new styles or numbering).

use std::collections::BTreeMap;

use designllm_contracts::{
    new_id, sha256, Artifact, ArtifactKind, Diagnostic, DltError, DltResult, EngineContext, FlowBlock, FlowDocument, Id, OpenInput,
    EngineAdapter, Operation, Paragraph, TextRange,
};
use designllm_flow as flow;
use designllm_package::opc;
use designllm_package::xml as bx;
use roxmltree::Node;
use serde_json::{json, Value};

use crate::engine::{self, DocxEngine, Original};
use crate::template::DOCX_MIME;
use crate::guard;
use crate::model::{self, Rec, Records};
use crate::tree::{self, elements, is_ns, is_w, Tree};
use crate::write;

const NS_MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

/// The id of paragraph `index` (0-based, among the paragraphs of its own text) of the text box of run `run_id`.
pub(crate) fn paragraph_id(run_id: &str, index: usize) -> Id {
    format!("{run_id}#text#p{index}")
}

/// The run and the place of a text box paragraph id ([`paragraph_id`]).
pub(crate) fn parse_id(id: &str) -> Option<(&str, usize)> {
    let (run, index) = id.rsplit_once("#text#p")?;
    if run.is_empty() || index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((run, index.parse().ok()?))
}

/// The box paragraph ids an operation names, when it is one of the edits a box takes.
fn box_ids(operation: &Operation) -> Option<Vec<&str>> {
    let ids: Vec<&str> = match operation {
        Operation::ReplaceText { range, .. } => vec![range.paragraph_id.as_str()],
        Operation::SplitParagraph { paragraph_id, .. } => vec![paragraph_id.as_str()],
        Operation::MergeParagraphs { paragraph_id, next_id } => vec![paragraph_id.as_str(), next_id.as_str()],
        _ => return None,
    };
    ids.iter().any(|id| parse_id(id).is_some()).then_some(ids)
}

/// Whether a change set edits text box paragraphs (and so goes through [`apply`]).
pub(crate) fn targets_box(operations: &[Operation]) -> bool {
    operations.iter().any(|operation| box_ids(operation).is_some())
}

/// The `w:txbxContent` an edit of a box rewrites, and those kept in step with it.
struct Contents<'a, 'input> {
    edited: Node<'a, 'input>,
    in_step: Vec<Node<'a, 'input>>,
}

fn txbx_contents<'a, 'input>(node: Node<'a, 'input>) -> Vec<Node<'a, 'input>> {
    node.descendants().filter(|n| is_w(*n, "txbxContent")).collect()
}

/// The text box contents of a run that an edit can rewrite: the one `w:txbxContent` of the branch Word reads
/// (`drawing::chosen_branch`), with the one of each other branch kept in step; or the run's one `w:txbxContent` without
/// `mc:AlternateContent` (a `wps` box, or a VML box).
fn contents<'a, 'input>(run: Node<'a, 'input>) -> Result<Contents<'a, 'input>, String> {
    let alternate = elements(run).into_iter().find(|n| is_ns(*n, NS_MC, "AlternateContent"));
    let single = |node: Node<'a, 'input>, what: &str| -> Result<Option<Node<'a, 'input>>, String> {
        let found = txbx_contents(node);
        match found.len() {
            0 => Ok(None),
            1 => Ok(Some(found[0])),
            _ => Err(format!("{what} holds more than one text box text (a group or a box in a box), which this edit does not rewrite")),
        }
    };
    let Some(alternate) = alternate else {
        let edited = single(run, "the run")?.ok_or("the run has no text box")?;
        return Ok(Contents { edited, in_step: Vec::new() });
    };
    let chosen = crate::drawing::chosen_branch(alternate).ok_or("the run's alternate content has no branch Word reads")?;
    if !is_ns(chosen, NS_MC, "Choice") {
        return Err("the text box is drawn from its mc:Fallback, which this edit does not rewrite".into());
    }
    let edited = single(chosen, "the text box's branch")?.ok_or("the run has no text box")?;
    let mut in_step = Vec::new();
    for branch in elements(alternate).into_iter().filter(|n| *n != chosen) {
        if let Some(other) = single(branch, "another branch of the text box")? {
            in_step.push(other);
        }
    }
    Ok(Contents { edited, in_step })
}

/// Where the box of run `run_id` is in the original document part: the run element, found through its record.
struct Found<'a, 'input> {
    paragraph_id: Id,
    run: Node<'a, 'input>,
}

/// The body paragraph holding run `run_id`.
fn paragraph_of(document: &FlowDocument, run_id: &str) -> Option<Id> {
    let mut found = None;
    flow::tree::for_each_paragraph(document, |p| {
        if found.is_none() && p.runs.iter().any(|run| run.id == run_id && run.protected) {
            found = Some(p.id.clone());
        }
    });
    found
}

fn find_run<'a>(tree: &'a Tree<'_>, document: &FlowDocument, records: &Records, run_id: &str) -> DltResult<Found<'a, 'a>> {
    let missing = || DltError::invalid(format!("run {run_id} is not a text box of the document's body"));
    let paragraph_id = paragraph_of(document, run_id).ok_or_else(missing)?;
    match records.get(run_id) {
        Some(Rec::Run { atom: true, link: None, revision: None, from: None, origin: Some(_), .. }) => {}
        Some(Rec::Run { atom: true, .. }) => {
            return Err(DltError::unsupported(format!(
                "the text box of run {run_id} is in a link, a tracked change or a pasted copy; its text is not edited (record 434)"
            )))
        }
        _ => return Err(missing()),
    }
    let path = model::element_path(records.get(&paragraph_id)).ok_or_else(missing)?;
    let kids = tree::node_at(tree.root(), path).map(elements).unwrap_or_default();
    let run = model::run_child(tree.root(), &kids, records, run_id).filter(|n| is_w(*n, "r")).ok_or_else(missing)?;
    // A copy of the run (a paste, 395) is written from the same element: editing it would edit both boxes.
    let own = match records.get(run_id) {
        Some(Rec::Run { origin, .. }) => *origin,
        _ => None,
    };
    let mut copies = 0;
    flow::tree::for_each_paragraph(document, |p| {
        for other in p.runs.iter().filter(|r| r.protected && r.id != run_id) {
            if let Some(Rec::Run { from: Some(from), origin, .. }) = records.get(&other.id) {
                if from == path && *origin == own {
                    copies += 1;
                }
            }
        }
    });
    if copies > 0 {
        return Err(DltError::unsupported(format!("the text box of run {run_id} has a pasted copy written from the same element; its text is not edited (record 434)")));
    }
    Ok(Found { paragraph_id, run })
}

/// The window's list of the text boxes of the body whose text an edit can rewrite, in document order:
/// `[{run, paragraph, paragraphs}]`, `paragraphs` being the box's own paragraphs (`Paragraph`, ids by [`paragraph_id`]).
pub(crate) fn listing(original: &Original, document: &FlowDocument, records: &Records) -> DltResult<Vec<Value>> {
    let package = guard::open_input_package(&original.bytes)?;
    let doc_part = &original.doc_part;
    let xml = package.part(doc_part)?;
    if !xml.windows(11).any(|w| w == b"txbxContent") {
        return Ok(Vec::new());
    }
    let tree = Tree::parse(xml)?;
    let (styles, legacy_tables) = (&original.styles, original.legacy_tables);
    let rels: BTreeMap<String, String> = write::read_rels(&package, doc_part)?
        .iter()
        .filter(|r| !r.external)
        .map(|r| (r.id.clone(), opc::resolve_target(doc_part, &r.target).unwrap_or_default()))
        .collect();
    let read = |name: &str| package.part(name).ok().map(|bytes| bytes.to_vec());
    let mut out = Vec::new();
    let mut failed: Option<DltError> = None;
    flow::tree::for_each_paragraph(document, |p| {
        for run in p.runs.iter().filter(|r| r.protected) {
            if failed.is_some() {
                return;
            }
            let Ok(found) = find_run(&tree, document, records, &run.id) else { continue };
            let Ok(contents) = contents(found.run) else { continue };
            let Some(paragraphs) = crate::drawing::box_paragraphs(contents.edited, &run.id, &tree, &rels, styles, &read, legacy_tables) else { continue };
            match serde_json::to_value(&paragraphs) {
                Ok(paragraphs) => out.push(json!({ "run": run.id, "paragraph": p.id, "paragraphs": paragraphs })),
                Err(e) => failed = Some(DltError::invalid(e.to_string())),
            }
        }
    });
    match failed {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

/// Node `id` of a text box's own text, from the artifact's list ([`store`]): a paragraph, or one of its runs (its index).
pub(crate) fn listed_node(artifact: &Artifact, id: &str) -> Option<(Paragraph, Option<usize>)> {
    let (run, _) = id.split_once("#text#")?;
    let list = artifact.native.as_ref()?.preserved.get(designllm_contracts::DOCX_TEXT_BOXES_KEY)?.as_array()?;
    let entry = list.iter().find(|entry| entry.get("run").and_then(Value::as_str) == Some(run))?;
    let paragraphs: Vec<Paragraph> = serde_json::from_value(entry.get("paragraphs")?.clone()).ok()?;
    paragraphs.into_iter().find_map(|p| {
        if p.id == id {
            return Some((p, None));
        }
        let index = p.runs.iter().position(|r| r.id == id)?;
        Some((p, Some(index)))
    })
}

/// Stores the [`listing`] under its key; an empty list leaves the key out. A package that cannot be read leaves it out too:
/// the window then has no box to edit.
pub(crate) fn store(original: &Original, document: &FlowDocument, records: &Records, preserved: &mut BTreeMap<String, Value>) {
    let key = designllm_contracts::DOCX_TEXT_BOXES_KEY.to_string();
    match listing(original, document, records) {
        Ok(list) if !list.is_empty() => {
            preserved.insert(key, Value::Array(list));
        }
        _ => {
            preserved.remove(&key);
        }
    }
}

/// The box edits of a change set, checked: one box, the edits a box takes, at most one split or join and that one last.
struct Plan<'o> {
    run_id: String,
    operations: &'o [Operation],
}

fn plan(operations: &[Operation]) -> DltResult<Plan<'_>> {
    let mut run: Option<&str> = None;
    for (index, operation) in operations.iter().enumerate() {
        let Some(ids) = box_ids(operation) else {
            return Err(DltError::unsupported(format!(
                "operation {index} ({}) is not a text edit of a text box; a change set that edits a text box's text holds replace_text, split_paragraph and merge_paragraphs of its paragraphs only",
                operation.name()
            )));
        };
        for id in ids {
            let (owner, _) = parse_id(id).ok_or_else(|| DltError::invalid(format!("operation {index}: {id} is not a paragraph of the text box")))?;
            if run.is_some_and(|r| r != owner) {
                return Err(DltError::unsupported("a change set edits the text of one text box"));
            }
            run = Some(owner);
        }
        let structural = matches!(operation, Operation::SplitParagraph { .. } | Operation::MergeParagraphs { .. });
        if structural && index + 1 != operations.len() {
            return Err(DltError::unsupported("in a text box, a split or a join is the last operation of its change set"));
        }
    }
    let run_id = run.ok_or_else(|| DltError::invalid("the change set names no text box paragraph"))?.to_string();
    Ok(Plan { run_id, operations })
}

/// The top-level paragraphs of a section list, in order.
fn top_paragraphs(blocks: &[FlowBlock]) -> Vec<&Paragraph> {
    blocks.iter().filter_map(|b| if let FlowBlock::Paragraph(p) = b { Some(p) } else { None }).collect()
}

/// The operations of `plan` with the box's paragraph ids put in the ids `places` of the box's document gives them.
fn translate(plan: &Plan<'_>, places: &[Id]) -> DltResult<Vec<Operation>> {
    let place = |id: &str| -> DltResult<(usize, Id)> {
        let (_, index) = parse_id(id).ok_or_else(|| DltError::invalid(format!("{id} is not a paragraph of the text box")))?;
        let own = places.get(index).ok_or_else(|| {
            DltError::invalid(format!("the text box has {} paragraphs; {id} is not one of them", places.len()))
        })?;
        Ok((index, own.clone()))
    };
    let mut out = Vec::new();
    for operation in plan.operations {
        out.push(match operation {
            Operation::ReplaceText { range, text } => {
                let (_, own) = place(&range.paragraph_id)?;
                Operation::ReplaceText { range: TextRange { paragraph_id: own, start: range.start, end: range.end }, text: text.clone() }
            }
            Operation::SplitParagraph { paragraph_id: id, offset, new_paragraph_id } => {
                let (index, own) = place(id)?;
                let expected = paragraph_id(&plan.run_id, index + 1);
                if *new_paragraph_id != expected {
                    return Err(DltError::invalid(format!("in a text box a new paragraph is named by its place: split {id} with new_paragraph_id {expected}")));
                }
                Operation::SplitParagraph { paragraph_id: own, offset: *offset, new_paragraph_id: new_id() }
            }
            Operation::MergeParagraphs { paragraph_id: id, next_id } => {
                let (first, own) = place(id)?;
                let (second, next) = place(next_id)?;
                if second != first + 1 {
                    return Err(DltError::invalid(format!("{next_id} is not the paragraph after {id} in the text box")));
                }
                Operation::MergeParagraphs { paragraph_id: own, next_id: next }
            }
            _ => return Err(DltError::unsupported(format!("{} is not a text edit of a text box", operation.name()))),
        });
    }
    Ok(out)
}

/// The package `base` with the body of its document part replaced by the content of a text box: its document element and
/// body start tag stay, with the namespaces in scope at the box's content declared on the document element, and the body's
/// own last `w:sectPr` stays.
fn box_document(base: &[u8], xml: &[u8], tree: &Tree<'_>, content: Node<'_, '_>) -> DltResult<Vec<u8>> {
    let root = tree.root();
    let body = elements(root).into_iter().find(|n| is_w(*n, "body")).ok_or_else(|| DltError::invalid("the document part has no body"))?;
    let body_span = tree.span(body);
    let body_inner = bx::content_range(xml, &body_span)?.ok_or_else(|| DltError::invalid("the document body is empty"))?;
    let sect = elements(body).into_iter().last().filter(|n| is_w(*n, "sectPr")).map(|n| tree.raw(&tree.span(n)).to_vec()).unwrap_or_default();
    let content_span = tree.span(content);
    let inner = bx::content_range(xml, &content_span)?.map(|r| xml[r].to_vec()).unwrap_or_default();
    let mut declared = String::new();
    for ns in content.namespaces() {
        let bound = root.lookup_namespace_uri(ns.name());
        if bound != Some(ns.uri()) {
            if ns.name().is_none() {
                return Err(DltError::unsupported("the text box declares a default namespace"));
            }
            declared.push_str(&format!(r#" xmlns:{}="{}""#, ns.name().unwrap_or_default(), bx::escape_attr(ns.uri())?));
        }
    }
    let mut splices = vec![bx::Splice { range: body_inner, replacement: [inner, sect].concat() }];
    if !declared.is_empty() {
        let end = bx::start_tag_end(xml, tree.span(root).start)?;
        let at = if xml[..end].ends_with(b"/>") { end - 2 } else { end - 1 };
        splices.push(bx::insert_at(at, &declared));
    }
    let doc = bx::apply_checked(xml, splices)?;
    let mut package = guard::open_input_package(base)?;
    let doc_part = write::main_document_part(&package)?;
    package.set_part(&doc_part, doc)?;
    package.encode()
}

type Namespaces = Vec<(Option<String>, String)>;

/// The body content (without its last `w:sectPr`) of a written document part, and the namespaces its document element binds.
fn written_body(xml: &[u8]) -> DltResult<(Vec<u8>, Namespaces)> {
    let tree = Tree::parse(xml)?;
    let root = tree.root();
    let bound = root.namespaces().map(|ns| (ns.name().map(str::to_string), ns.uri().to_string())).collect();
    let body = elements(root).into_iter().find(|n| is_w(*n, "body")).ok_or_else(|| DltError::invalid("the written document part has no body"))?;
    let mut kids = elements(body);
    if kids.last().is_some_and(|n| is_w(*n, "sectPr")) {
        kids.pop();
    }
    let content = match (kids.first(), kids.last()) {
        (Some(first), Some(last)) => xml[tree.span(*first).start..tree.span(*last).end].to_vec(),
        _ => Vec::new(),
    };
    Ok((content, bound))
}

/// The largest `w:id` of a document part's annotations and tracked changes, 0 when there is none.
fn max_id(tree: &Tree<'_>) -> u32 {
    tree.root().descendants().filter_map(|n| tree::w_attr(n, "id")).filter_map(|v| v.parse::<u32>().ok()).max().unwrap_or(0)
}

/// The tracked changes whose `w:id` [`renumber_ids`] gives anew.
const CHANGES: [&str; 16] = [
    "ins", "del", "moveFrom", "moveTo", "rPrChange", "pPrChange", "sectPrChange", "tblPrChange", "tblPrExChange", "trPrChange",
    "tcPrChange", "tblGridChange", "numberingChange", "cellIns", "cellDel", "cellMerge",
];

/// `inner` (paragraphs as the writer writes them, prefix `w`) with the `w:id` of each tracked change, in document order, as
/// `map` gives it (`None` keeps it), and the number of tracked changes.
fn renumber_ids(inner: &[u8], mut map: impl FnMut(u32) -> Option<u32>) -> DltResult<(Vec<u8>, u32)> {
    let text = std::str::from_utf8(inner).map_err(|e| DltError::invalid(e.to_string()))?;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut count = 0;
    while let Some(open) = rest.find("<w:") {
        let tag_end = rest[open..].find('>').map_or(rest.len(), |end| open + end);
        let tag = &rest[open..tag_end];
        let name = &tag[3..tag.find([' ', '/']).unwrap_or(tag.len())];
        let id_at = tag.find(" w:id=\"").filter(|_| CHANGES.contains(&name));
        match id_at.and_then(|at| {
            let start = at + " w:id=\"".len();
            tag[start..].find('"').map(|len| (start, len))
        }) {
            Some((start, len)) => {
                count += 1;
                let value = &tag[start..start + len];
                out.push_str(&rest[..open + start]);
                match value.parse::<u32>().ok().and_then(&mut map) {
                    Some(id) => out.push_str(&id.to_string()),
                    None => out.push_str(value),
                }
                rest = &rest[open + start + len..];
            }
            None => {
                out.push_str(&rest[..open + 3]);
                rest = &rest[open + 3..];
            }
        }
    }
    out.push_str(rest);
    Ok((out.into_bytes(), count))
}

/// `w:txbxContent` with its content replaced by `inner` (a self-closing one is opened).
fn refill(xml: &[u8], span: &std::ops::Range<usize>, inner: &[u8]) -> DltResult<bx::Splice> {
    match bx::content_range(xml, span)? {
        Some(range) => Ok(bx::Splice { range, replacement: inner.to_vec() }),
        None => {
            let start = &xml[span.clone()];
            let open = std::str::from_utf8(&start[..start.len() - 2]).map_err(|e| DltError::invalid(e.to_string()))?;
            let name = bx::qname(xml, span.start)?;
            let mut replacement = format!("{open}>").into_bytes();
            replacement.extend_from_slice(inner);
            replacement.extend_from_slice(format!("</{name}>").as_bytes());
            Ok(bx::Splice { range: span.clone(), replacement })
        }
    }
}

/// Applies a change set of text box edits (see the module documentation): the artifact with its native base rewritten, the ids
/// it changes (the body paragraph holding the box and the box's edited paragraphs), and the diagnostics of the box's edit.
pub(crate) fn apply(engine: &DocxEngine, artifact: &Artifact, operations: &[Operation], context: &EngineContext<'_>) -> DltResult<(Artifact, Vec<Id>, Vec<Diagnostic>)> {
    let plan = plan(operations)?;
    let native = engine::native_of(artifact)?;
    let tracking = native.preserved.get(engine::TRACK_REVISIONS).and_then(Value::as_bool) == Some(true);
    let document = engine::document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let xml = package.part(&original.doc_part)?.to_vec();
    let tree = Tree::parse(&xml)?;
    let found = find_run(&tree, document, &records, &plan.run_id)?;
    let contents = contents(found.run).map_err(|message| DltError::unsupported(format!("the text box of run {}: {message}", plan.run_id)))?;

    // The box's paragraphs as the drawing and the window name them, and as the box's own document reads them.
    let styles = &original.styles;
    let rels: BTreeMap<String, String> = write::read_rels(&package, &original.doc_part)?
        .iter()
        .filter(|r| !r.external)
        .map(|r| (r.id.clone(), opc::resolve_target(&original.doc_part, &r.target).unwrap_or_default()))
        .collect();
    let read = |name: &str| package.part(name).ok().map(|bytes| bytes.to_vec());
    let shown = crate::drawing::box_paragraphs(contents.edited, &plan.run_id, &tree, &rels, styles, &read, original.legacy_tables)
        .ok_or_else(|| DltError::unsupported(format!("the text of the text box of run {} is not read", plan.run_id)))?;
    let temp_bytes = box_document(&original.bytes, &xml, &tree, contents.edited)?;
    let temp_asset = context.assets.put(&temp_bytes, DOCX_MIME)?;
    let mut temp = engine.open(&OpenInput { kind: ArtifactKind::Docx, title: artifact.title.clone(), asset: temp_asset }, context)?;
    if tracking {
        // The box is edited as the body is with Track Changes on (record 450).
        if let Some(native) = temp.native.as_mut() {
            native.preserved.insert(engine::TRACK_REVISIONS.to_string(), json!(true));
        }
    }
    let temp_document = engine::document_of(&temp)?;
    let own: Vec<&Paragraph> = temp_document.sections.iter().flat_map(|s| top_paragraphs(&s.blocks)).collect();
    let same = own.len() == shown.len()
        && own.iter().zip(&shown).all(|(a, b)| flow::LogicalParagraph::new(a).text == flow::LogicalParagraph::new(b).text);
    if !same {
        return Err(DltError::unsupported(format!("the text box of run {} is read differently as a document of its own; its text is not edited", plan.run_id)));
    }
    let places: Vec<Id> = own.iter().map(|p| p.id.clone()).collect();
    let translated = translate(&plan, &places)?;
    let prepared = engine.prepare_change(&temp, &translated, context)?;
    let written = engine.encode_with_released(&prepared.artifact, context)?.0.bytes;

    // Only the document part may change: an edit that needs a new style or list is refused.
    let before = guard::open_input_package(&temp_bytes)?;
    let after = guard::open_input_package(&written)?;
    let temp_doc_part = write::main_document_part(&after)?;
    let names = |p: &designllm_package::Package| p.names();
    if names(&before) != names(&after) {
        return Err(DltError::unsupported("this text box edit would add or remove a part of the package; it is not written"));
    }
    for name in names(&before) {
        // Track Changes turned on in the window is written to the settings of the box's document; they are not taken back.
        if tracking && name.ends_with("/settings.xml") {
            continue;
        }
        if name != temp_doc_part && before.part(&name)? != after.part(&name)? {
            return Err(DltError::unsupported(format!("this text box edit would change {name}; only the box's text is written")));
        }
    }
    // The writer may declare more namespaces on the document element; a prefix the box's place binds to another namespace
    // would change the meaning of the written paragraphs, and an unbound one fails the check of the rewritten part below.
    let (inner, bound) = written_body(after.part(&temp_doc_part)?)?;
    // The changes this edit tracked have ids past the box's own document's; they move past the document part's. Each copy kept
    // in step gives every tracked change an id of its own, as Word gives the choice's and the fallback's (record 450).
    let own = max_id(&Tree::parse(before.part(&temp_doc_part)?)?);
    let added = max_id(&Tree::parse(after.part(&temp_doc_part)?)?).saturating_sub(own);
    let others = max_id(&tree).max(own);
    let changes = renumber_ids(&inner, |_| None)?.1;
    for (prefix, uri) in &bound {
        if contents.edited.lookup_namespace_uri(prefix.as_deref()).is_some_and(|here| here != uri) {
            return Err(DltError::unsupported(format!("the text box binds the prefix {} to another namespace than the written paragraphs; it is not written", prefix.as_deref().unwrap_or(""))));
        }
    }

    // The box's content, and each content kept in step with it, take the written paragraphs.
    let run_span = tree.span(found.run);
    let old_run = xml[run_span.clone()].to_vec();
    let edited = renumber_ids(&inner, |id| (id > own).then(|| id - own + others))?.0;
    let mut splices = vec![refill(&xml, &tree.span(contents.edited), &edited)?];
    for (copy, other) in contents.in_step.iter().enumerate() {
        let mut next = others + added + changes * copy as u32;
        let renumbered = renumber_ids(&inner, |_| {
            next += 1;
            Some(next)
        })?
        .0;
        splices.push(refill(&xml, &tree.span(*other), &renumbered)?);
    }
    let rewritten = bx::apply_checked(&xml, splices)?;
    let shift: isize = rewritten.len() as isize - xml.len() as isize;
    let new_run = &rewritten[run_span.start..(run_span.end as isize + shift) as usize];
    let mut next_package = package;
    next_package.set_part(&original.doc_part, rewritten.clone())?;
    let bytes = next_package.encode()?;
    let mut next = artifact.clone();
    engine::rebase_on_package(&mut next, &original.bytes, &bytes, "text box edit", context)?;
    // The box's run is a protected subtree of its paragraph: its fingerprint is now the edited run's.
    let (old_sha, new_sha) = (sha256(&old_run), sha256(new_run));
    if let Some(native) = next.native.as_mut() {
        let regions = &mut native.preservation.opaque_regions;
        let owner = format!("{}#", found.paragraph_id);
        let owned = regions.iter().filter(|r| r.sha256 == old_sha && r.anchor.starts_with(&owner)).count();
        // A paragraph split by Enter (393) keeps its regions under another owner: the one region of the old run is the box's.
        let lone = owned == 0 && regions.iter().filter(|r| r.sha256 == old_sha).count() == 1;
        for region in regions.iter_mut().filter(|r| r.sha256 == old_sha && (lone || r.anchor.starts_with(&owner))) {
            region.sha256 = new_sha.clone();
        }
    }
    let mut changed = vec![found.paragraph_id.clone()];
    for operation in operations {
        for id in box_ids(operation).unwrap_or_default() {
            if !changed.iter().any(|c| c == id) {
                changed.push(id.to_string());
            }
        }
    }
    if let Operation::SplitParagraph { new_paragraph_id, .. } = operations.last().expect("a plan has an operation") {
        changed.push(new_paragraph_id.clone());
    }
    Ok((next, changed, prepared.diagnostics))
}
