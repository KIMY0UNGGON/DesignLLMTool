//! Body fields as Word shows them after Update Fields on the whole document (F9).
//!
//! [`update_state`] rewrites the stored results of the body fields that Word updates: a table of contents (`TOC \o "a-b"`)
//! lists the headings of those levels with their page numbers, `SEQ` counts each identifier in document order (`\r n`
//! restarts it, `\* ROMAN` and `\* roman` set the format), `REF` takes the text of its bookmark, `PAGEREF` the page of its
//! bookmark, and `PAGE` the page of its paragraph. The pages come from a layout of the document being updated. A table of
//! contents adds lines and moves the pages after it, so the update lays the document out again until the page numbers
//! settle, at most [`MAX_LAYOUTS`] layouts.
//!
//! Only result text changes; the field characters and instructions stay. A table of contents keeps its first paragraph,
//! which holds the begin mark, and its last paragraph, which holds the end mark. The entries between them become new plain
//! paragraphs, and the result of the last paragraph is emptied, which is where Word leaves the end of the field.
//!
//! Left as stored, and reported as an informational diagnostic (`docx.field_not_updated`): a field whose result has no
//! plain run (a protected object, such as the result of a `fldSimple`); a field that holds another field (so a table of
//! contents whose entries carry page references is not updated); a table of contents with a `\t`, `\c`, `\a` or `\f`
//! switch, with text beside it in its first or last paragraph, with a protected run or a marker in an entry paragraph, that
//! does not span body paragraphs of one section, or with no heading in its levels; a `SEQ` with a `\c` switch, and every
//! `SEQ` of an identifier with an `\s` switch; and a field whose paragraph or bookmark no page holds.
//!
//! With track changes on, a changed result is written as Word writes it: the new text is a `w:ins` run that comes before the
//! old run, and the old run is a `w:del` that keeps its removed text (`rev/track/update_fields_seq`). The markers before the
//! old run, such as the separate mark of the field, move to the insertion, so the new text stays inside the result. A table of
//! contents is left as stored in that case, since its tracked structure is not measured.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use designllm_contracts::{
    new_id, Artifact, ArtifactBody, Diagnostic, DltError, DltResult, EngineAdapter, EngineContext, FlowBlock, FlowDocument, Id, Paragraph,
    RenderScene, TextRun,
};
use designllm_flow as flow;
use roxmltree::Node;

use crate::diag;
use crate::engine::{self, DocxEngine};
use crate::guard;
use crate::header_footer::{self, PageNumbers, SectionRefs};
use crate::model::{self, Rec, Records, Revision};
use crate::numbering::{format_number, Fmt};
use crate::ops::State;
use crate::tree::{self, is_w, w_attr, Tree};

/// A paragraph id and the child index of an element in the paragraph's original XML.
type Anchor = (Id, usize);

/// The most layouts one update runs before it reports page numbers that did not settle.
const MAX_LAYOUTS: u32 = 6;

/// The kinds of body field that this module updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Toc,
    Seq,
    Ref,
    PageRef,
    Page,
}

fn kind_of(instruction: &str) -> Option<Kind> {
    Some(match instruction.split_whitespace().next()? {
        "TOC" => Kind::Toc,
        "SEQ" => Kind::Seq,
        "REF" => Kind::Ref,
        "PAGEREF" => Kind::PageRef,
        "PAGE" => Kind::Page,
        _ => return None,
    })
}

/// A top-level complex field of the body that the update computes.
#[derive(Debug)]
struct Field {
    kind: Kind,
    /// The instruction text, trimmed.
    instruction: String,
    /// The mark that begins the field and the mark that ends it.
    begin: Anchor,
    end: Anchor,
    /// The paragraph and the id of each plain run of the stored result, in document order.
    result: Vec<(Id, Id)>,
}

/// A bookmark: the mark that starts it and the mark that ends it, when it has ended.
#[derive(Debug)]
struct Bookmark {
    start: Anchor,
    end: Option<Anchor>,
}

/// A run of a paragraph: its original child index (when it has one), its id and its stored text.
#[derive(Debug)]
struct RunAt {
    origin: Option<usize>,
    id: Id,
    text: String,
}

/// The fields and bookmarks of the body, read from the original XML of each paragraph, with the runs of each paragraph.
#[derive(Debug, Default)]
struct Scan {
    fields: Vec<Field>,
    /// The fields that stay as stored: the paragraph of the begin mark, the instruction, and the reason.
    unsupported: Vec<(Id, String, String)>,
    bookmarks: BTreeMap<String, Bookmark>,
    runs: BTreeMap<Id, Vec<RunAt>>,
    /// The plain runs of the paragraphs by their original child index.
    run_at: BTreeMap<Anchor, Id>,
    /// The live runs of the tracked insertions read run by run (`parse::insertion_runs`), by the insertion's child index and
    /// the run's place in it: a field inserted with Track Changes on (Word's tracked caption or cross-reference, record 425)
    /// has its runs there.
    run_in: BTreeMap<(Anchor, usize), Id>,
    /// Paragraphs that hold a zero-width marker of the original XML (a marker is the `lead` of a run or the `tail` of a paragraph).
    marked: BTreeSet<Id>,
    /// Paragraphs that hold a protected run.
    protected: BTreeSet<Id>,
}

/// A complex field that the scan has begun and has not ended.
struct Frame {
    instruction: String,
    begin: Anchor,
    /// The marks after the separate mark, once it has been read, each with its place inside a tracked insertion.
    result: Option<Vec<(Anchor, Option<usize>)>>,
    /// Whether another field begins inside this one.
    nested: bool,
}

/// What one layout of the update changes: the text of runs, and the tables of contents rebuilt from the headings.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Plan {
    runs: BTreeMap<Id, String>,
    tocs: Vec<Toc>,
}

/// A table of contents: its first paragraph takes `head` as its first entry, the paragraphs between it and its last
/// paragraph are replaced by one paragraph per entry in `middle`, and its last paragraph keeps its place with an empty result.
/// `levels` are the heading levels of the entries, `head` first.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Toc {
    first: Id,
    last: Id,
    head: String,
    middle: Vec<String>,
    levels: Vec<u32>,
}

/// The style ids of Word's entry styles "toc 1" to "toc 9" that `styles` has, by level. An entry of a level whose style the
/// document has takes it, as Word's update gives each entry the style of its level.
fn toc_styles(styles: &crate::styles::StyleTable) -> BTreeMap<u32, String> {
    (1..=9)
        .filter_map(|level| {
            let name = format!("toc {level}");
            styles.styles.values().find(|d| d.kind == "paragraph" && d.name.eq_ignore_ascii_case(&name)).map(|d| (level, d.id.clone()))
        })
        .collect()
}

/// The entries of the table of contents whose field begins in paragraph `first` (its first paragraph), as the update writes
/// them: each entry's text (the heading, a tab and its page) and level, with the pages of the document laid out with the
/// entries in place. `None` when the table of contents cannot be updated (no heading in its levels, among others).
pub(crate) fn toc_entries(artifact: &Artifact, state: &State, first: &str, context: &EngineContext<'_>) -> DltResult<Option<Vec<(String, u32)>>> {
    let native = artifact.native.as_ref().ok_or_else(|| DltError::invalid("the document has no native source"))?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = Tree::parse(package.part(&original.doc_part)?)?;
    let mut scan = read_fields(&state.document, &state.records, &tree);
    scan.fields.retain(|f| f.kind == Kind::Toc && f.begin.0 == first);
    scan.unsupported.clear();
    if scan.fields.is_empty() {
        return Ok(None);
    }
    let refs = header_footer::section_page_refs(artifact, &package, &original.doc_part)?;
    let headings = original.styles.heading_levels();
    let styles = toc_styles(&original.styles);
    let (plan, _, _, _) = settle(artifact, &state.document, &scan, &refs, &headings, &styles, context)?;
    Ok(plan.tocs.first().map(|toc| {
        std::iter::once(toc.head.clone()).chain(toc.middle.iter().cloned()).zip(toc.levels.iter().copied()).collect()
    }))
}

/// Lays `document` out with the plan applied until the plan settles, at most [`MAX_LAYOUTS`] layouts: the last plan, the
/// document with it applied (and the paragraphs it creates), the fields left as stored, and whether the plan settled.
#[allow(clippy::type_complexity)]
fn settle(
    artifact: &Artifact,
    document: &FlowDocument,
    scan: &Scan,
    refs: &[SectionRefs],
    headings: &BTreeMap<String, u32>,
    styles: &BTreeMap<u32, String>,
    context: &EngineContext<'_>,
) -> DltResult<(Plan, (FlowDocument, Vec<(Id, Id)>), Vec<(Id, String)>, bool)> {
    let mut plan = Plan::default();
    let mut skipped: Vec<(Id, String)> = Vec::new();
    let mut layouts = 0;
    loop {
        layouts += 1;
        let applied = apply(document, &plan, styles);
        let mut derived = artifact.clone();
        derived.body = ArtifactBody::Flow(applied.0.clone());
        let scene = DocxEngine.layout(&derived, context)?;
        skipped.clear();
        let next = plan_from(document, scan, &scene, refs, headings, &mut skipped);
        if next == plan {
            return Ok((plan, applied, skipped, true));
        }
        if layouts >= MAX_LAYOUTS {
            return Ok((plan, applied, skipped, false));
        }
        plan = next;
    }
}

/// The pages of a layout: the first page of each paragraph, and the text of the page-number fields on each page.
struct Pages<'a> {
    first: BTreeMap<Id, usize>,
    numbers: PageNumbers,
    refs: &'a [SectionRefs],
}

impl<'a> Pages<'a> {
    fn new(scene: &RenderScene, document: &FlowDocument, refs: &'a [SectionRefs]) -> Self {
        let mut first = BTreeMap::new();
        for (index, page) in scene.pages.iter().enumerate() {
            for region in &page.source_map {
                if let Some(range) = &region.logical_range {
                    first.entry(range.paragraph_id.clone()).or_insert(index + 1);
                }
            }
        }
        Pages { first, numbers: header_footer::page_numbers(scene, &document.sections, refs), refs }
    }

    /// The page (1-based) on which the paragraph `id` starts.
    fn of(&self, id: &str) -> Option<usize> {
        self.first.get(id).copied()
    }

    /// The text that a page-number field with `instruction` shows on page `page` (1-based).
    fn text(&self, page: usize, instruction: &str) -> String {
        let index = page - 1;
        let section = self.numbers.section[index].map(|k| &self.refs[k]);
        header_footer::page_number_text(self.numbers.number[index], instruction, section)
    }
}

/// Updates the body fields of the document of `state`, the change being made on `artifact`. Returns the diagnostics of the
/// fields that stay as stored, and the ids of the paragraphs whose text changed or that the update created.
pub(crate) fn update_state(artifact: &Artifact, state: &mut State, context: &EngineContext<'_>) -> DltResult<(Vec<Diagnostic>, Vec<Id>)> {
    update_fields_of(artifact, state, context, None)
}

/// Updates the `SEQ identifier` fields of the body only, as Word's Insert Caption numbers the captions of its label again
/// (record 432). Returns the ids of the paragraphs whose text changed.
pub(crate) fn update_sequence(artifact: &Artifact, state: &mut State, context: &EngineContext<'_>, identifier: &str) -> DltResult<Vec<Id>> {
    Ok(update_fields_of(artifact, state, context, Some(identifier))?.1)
}

fn update_fields_of(artifact: &Artifact, state: &mut State, context: &EngineContext<'_>, only: Option<&str>) -> DltResult<(Vec<Diagnostic>, Vec<Id>)> {
    let native = artifact.native.as_ref().ok_or_else(|| DltError::invalid("the document has no native source"))?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = Tree::parse(package.part(&original.doc_part)?)?;
    let mut scan = read_fields(&state.document, &state.records, &tree);
    if let Some(identifier) = only {
        scan.fields.retain(|f| f.kind == Kind::Seq && f.instruction.split_whitespace().nth(1) == Some(identifier));
        scan.unsupported.clear();
    }
    if state.track_revisions {
        // The tracked structure of a table of contents (entries inserted and removed as paragraphs) is not measured, so a
        // table of contents stays as stored with track changes on.
        let (tocs, others): (Vec<Field>, Vec<Field>) = scan.fields.drain(..).partition(|f| f.kind == Kind::Toc);
        scan.fields = others;
        for toc in tocs {
            scan.unsupported.push((toc.begin.0, toc.instruction, "a table of contents is not updated with track changes on".into()));
        }
    }
    if scan.fields.is_empty() && scan.unsupported.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let refs = header_footer::section_page_refs(artifact, &package, &original.doc_part)?;
    let headings = original.styles.heading_levels();
    let styles = toc_styles(&original.styles);
    let document = state.document.clone();
    let (plan, applied, skipped, settled) = settle(artifact, &document, &scan, &refs, &headings, &styles, context)?;
    let mut diagnostics: Vec<Diagnostic> = skipped.iter().map(|(id, message)| diag::info(diag::FIELD_NOT_UPDATED, message.clone(), Some(id))).collect();
    if !settled {
        diagnostics.push(diag::info(
            diag::FIELD_NOT_UPDATED,
            format!("the page numbers of the updated fields did not settle in {MAX_LAYOUTS} layouts"),
            None,
        ));
    }
    let (plain, created) = applied;
    let updated = if state.track_revisions {
        // No table of contents is rebuilt with track changes on, so nothing is created.
        track_changes(&document, &plan, &mut state.records, &model::now_utc())
    } else {
        plain
    };
    let changed = changed_paragraphs(&paragraph_texts(&state.document), &paragraph_texts(&updated));
    sync_records(&state.document, &updated, &created, &mut state.records);
    state.document = updated;
    Ok((diagnostics, changed))
}

/// Reads the fields and bookmarks of the body from the original XML of each paragraph, with the runs that hold their text.
fn read_fields(document: &FlowDocument, records: &Records, tree: &Tree<'_>) -> Scan {
    let mut order: Vec<&Paragraph> = Vec::new();
    flow::tree::for_each_paragraph(document, |p| order.push(p));
    let mut out = Scan::default();
    for p in &order {
        let mut runs = Vec::new();
        for run in &p.runs {
            if run.protected {
                out.protected.insert(p.id.clone());
            }
            let (origin, removed) = match records.get(&run.id) {
                Some(Rec::Run { origin, lead, revision, .. }) => {
                    if !lead.is_empty() {
                        out.marked.insert(p.id.clone());
                    }
                    if let (Some(origin), Some(Revision::Inserted { source: Some(source), .. }), false) = (origin, revision, run.protected) {
                        out.run_in.insert(((p.id.clone(), *origin), source.child), run.id.clone());
                    }
                    (*origin, matches!(revision, Some(Revision::Deleted { .. })))
                }
                _ => (None, false),
            };
            // The live run of an original position: a deleted run of a tracked update keeps its position but is not the result.
            if let (Some(origin), false, false) = (origin, run.protected, removed) {
                out.run_at.insert((p.id.clone(), origin), run.id.clone());
            }
            runs.push(RunAt { origin, id: run.id.clone(), text: run.text.clone() });
        }
        if let Some(Rec::Paragraph { tail, .. }) = records.get(&p.id) {
            if !tail.is_empty() {
                out.marked.insert(p.id.clone());
            }
        }
        out.runs.insert(p.id.clone(), runs);
    }
    let mut frames: Vec<Frame> = Vec::new();
    let mut opened: BTreeMap<String, (String, Anchor)> = BTreeMap::new();
    for p in &order {
        let Some(Rec::Paragraph { path: Some(path), .. }) = records.get(&p.id) else { continue };
        let Some(node) = tree::node_at(tree.root(), path).filter(|n| is_w(*n, "p")) else { continue };
        // A tracked insertion read run by run gives its live runs in their places (`run_in`).
        let children = tree::elements(node).into_iter().enumerate().flat_map(|(index, child)| match is_w(child, "ins").then(|| crate::parse::insertion_runs(child)).flatten() {
            Some(runs) => runs.into_iter().enumerate().filter(|(_, (_, deleted))| deleted.is_none()).map(|(sub, (run, _))| (index, Some(sub), run)).collect(),
            None => vec![(index, None, child)],
        });
        for (index, sub, child) in children {
            let at: Anchor = (p.id.clone(), index);
            if is_w(child, "r") {
                match fld_char(child).as_deref() {
                    Some("begin") => {
                        if let Some(outer) = frames.last_mut() {
                            outer.nested = true;
                        }
                        frames.push(Frame { instruction: String::new(), begin: at, result: None, nested: false });
                    }
                    Some("separate") => {
                        if let Some(frame) = frames.last_mut() {
                            frame.result.get_or_insert_with(Vec::new);
                        }
                    }
                    Some("end") => {
                        if let Some(frame) = frames.pop() {
                            // Only a field that no other field holds is read.
                            if frames.is_empty() {
                                close(&mut out, frame, at);
                            }
                        }
                    }
                    _ => {
                        if let Some(frame) = frames.last_mut() {
                            match frame.result.as_mut() {
                                Some(result) => result.push((at, sub)),
                                None => frame.instruction.push_str(&instr_text(child)),
                            }
                        }
                    }
                }
            } else if is_w(child, "fldSimple") && frames.is_empty() {
                if let Some(instruction) = w_attr(child, "instr") {
                    if let Some(kind) = kind_of(instruction) {
                        // The result of a `fldSimple` is a protected run, so it has no plain run here.
                        out.fields.push(Field { kind, instruction: instruction.trim().to_owned(), begin: at.clone(), end: at, result: Vec::new() });
                    }
                }
            } else if is_w(child, "bookmarkStart") {
                if let (Some(id), Some(name)) = (w_attr(child, "id"), w_attr(child, "name")) {
                    opened.insert(id.to_owned(), (name.to_owned(), at));
                }
            } else if is_w(child, "bookmarkEnd") {
                if let Some((name, start)) = w_attr(child, "id").and_then(|id| opened.remove(id)) {
                    out.bookmarks.insert(name, Bookmark { start, end: Some(at) });
                }
            }
        }
    }
    out
}

/// Records a complex field that ends at `end`, when its instruction is one this module updates.
fn close(out: &mut Scan, frame: Frame, end: Anchor) {
    let Some(kind) = kind_of(&frame.instruction) else { return };
    let instruction = frame.instruction.trim().to_owned();
    if frame.nested {
        out.unsupported.push((frame.begin.0, instruction, "a field holds another field".into()));
        return;
    }
    let result: Vec<(Id, Id)> = frame
        .result
        .unwrap_or_default()
        .iter()
        .filter_map(|(at, sub)| match sub {
            Some(sub) => out.run_in.get(&(at.clone(), *sub)),
            None => out.run_at.get(at),
        }
        .map(|run| (at.0.clone(), run.clone())))
        .collect();
    out.fields.push(Field { kind, instruction, begin: frame.begin, end, result });
}

/// The `w:fldCharType` of a run's `w:fldChar`, when it has one.
fn fld_char(run: Node<'_, '_>) -> Option<String> {
    tree::elements(run).into_iter().find(|c| is_w(*c, "fldChar")).and_then(|c| w_attr(c, "fldCharType")).map(str::to_owned)
}

/// The instruction text of a run: the text of its `w:instrText` elements.
fn instr_text(run: Node<'_, '_>) -> String {
    tree::elements(run).into_iter().filter(|c| is_w(*c, "instrText")).filter_map(|c| c.text()).collect()
}

/// The plan for the layout `scene` of `document`: the tables of contents from the headings and their pages, then the field
/// results from the same pages. A field that cannot be updated is named in `skipped`.
fn plan_from(
    document: &FlowDocument,
    scan: &Scan,
    scene: &RenderScene,
    refs: &[SectionRefs],
    headings: &BTreeMap<String, u32>,
    skipped: &mut Vec<(Id, String)>,
) -> Plan {
    let pages = Pages::new(scene, document, refs);
    let mut plan = Plan::default();
    for (id, instruction, reason) in &scan.unsupported {
        skipped.push((id.clone(), format!("{instruction}: {reason}")));
    }
    for field in scan.fields.iter().filter(|f| f.kind == Kind::Toc) {
        match toc(field, document, scan, &pages, headings) {
            Ok(toc) => {
                // The first entry takes the first plain run of the first paragraph and the other plain runs of that paragraph
                // are emptied; the plain runs of the last paragraph are emptied.
                let mut in_first = true;
                for (paragraph, run) in &field.result {
                    if *paragraph == toc.first {
                        plan.runs.insert(run.clone(), if in_first { toc.head.clone() } else { String::new() });
                        in_first = false;
                    } else if *paragraph == toc.last {
                        plan.runs.insert(run.clone(), String::new());
                    }
                }
                plan.tocs.push(toc);
            }
            Err(reason) => skipped.push((field.begin.0.clone(), format!("{}: {reason}", field.instruction))),
        }
    }
    // `SEQ` counts each identifier in document order; `\r n` gives its field the number n. `\s` restarts the count at the
    // headings of a level, which is not read, so every field of such an identifier stays as stored. `\c` repeats the
    // number before it and does not count; that field stays as stored too.
    let restarted_by_heading: BTreeSet<String> = scan
        .fields
        .iter()
        .filter(|f| f.kind == Kind::Seq)
        .filter_map(|f| {
            let words: Vec<&str> = f.instruction.split_whitespace().collect();
            let identifier = words.get(1)?;
            words[2..].contains(&"\\s").then(|| identifier.to_string())
        })
        .collect();
    let mut counters: BTreeMap<String, u32> = BTreeMap::new();
    for field in scan.fields.iter().filter(|f| f.kind == Kind::Seq) {
        let words: Vec<&str> = field.instruction.split_whitespace().collect();
        let Some(identifier) = words.get(1) else {
            skipped.push((field.begin.0.clone(), format!("{}: no identifier", field.instruction)));
            continue;
        };
        if restarted_by_heading.contains(*identifier) {
            skipped.push((field.begin.0.clone(), format!("{}: \\s restarts the count at headings, which is not read", field.instruction)));
            continue;
        }
        if words[2..].contains(&"\\c") {
            skipped.push((field.begin.0.clone(), format!("{}: \\c repeats the preceding number, which is not read", field.instruction)));
            continue;
        }
        let (reset, format) = seq_switches(&words[2..]);
        let previous = counters.get(*identifier).copied().unwrap_or(0);
        let value = reset.unwrap_or(previous + 1);
        counters.insert(identifier.to_string(), value);
        if !set_result(&mut plan.runs, &field.result, format_number(value, &format)) {
            skipped.push((field.begin.0.clone(), format!("{}: the result has no plain run", field.instruction)));
        }
    }
    for field in scan.fields.iter().filter(|f| f.kind == Kind::Page) {
        let placed = pages.of(&field.begin.0).is_some_and(|page| set_result(&mut plan.runs, &field.result, pages.text(page, &field.instruction)));
        if !placed {
            skipped.push((field.begin.0.clone(), format!("{}: no page for its paragraph, or the result has no plain run", field.instruction)));
        }
    }
    for field in scan.fields.iter().filter(|f| f.kind == Kind::PageRef) {
        let placed = bookmark_named(scan, field)
            .and_then(|bookmark| pages.of(&bookmark.start.0))
            .is_some_and(|page| set_result(&mut plan.runs, &field.result, pages.text(page, &field.instruction)));
        if !placed {
            skipped.push((field.begin.0.clone(), format!("{}: no page for its bookmark, or the result has no plain run", field.instruction)));
        }
    }
    for field in scan.fields.iter().filter(|f| f.kind == Kind::Ref) {
        let text = bookmark_named(scan, field).and_then(|bookmark| bookmark_text(scan, bookmark, &plan.runs));
        let placed = text.is_some_and(|text| set_result(&mut plan.runs, &field.result, text));
        if !placed {
            skipped.push((field.begin.0.clone(), format!("{}: no bookmark in one paragraph, or the result has no plain run", field.instruction)));
        }
    }
    plan
}

/// The table of contents `field` rebuilt from the headings of `document` in its levels, with the pages of this layout.
fn toc(field: &Field, document: &FlowDocument, scan: &Scan, pages: &Pages<'_>, headings: &BTreeMap<String, u32>) -> Result<Toc, String> {
    if unsupported_toc_switch(&field.instruction) {
        return Err("a \\t, \\c, \\a or \\f switch is not supported".into());
    }
    let (low, high) = toc_levels(&field.instruction).ok_or("no \\o level range")?;
    let (begin, end) = (&field.begin, &field.end);
    if begin.0 == end.0 {
        return Err("the whole field is in one paragraph".into());
    }
    if scan.protected.contains(&begin.0) || scan.protected.contains(&end.0) {
        return Err("a protected run in its first or last paragraph".into());
    }
    // The first and last paragraphs keep their text outside the field, so no stored text may sit beside the field in them.
    let text_before = scan.runs.get(&begin.0).is_some_and(|runs| runs.iter().any(|r| r.origin.is_some_and(|o| o < begin.1) && !r.text.is_empty()));
    let text_after = scan.runs.get(&end.0).is_some_and(|runs| runs.iter().any(|r| r.origin.is_some_and(|o| o > end.1) && !r.text.is_empty()));
    if text_before || text_after {
        return Err("text beside the field in its first or last paragraph".into());
    }
    let Some((section, range)) = toc_span(document, &begin.0, &end.0) else {
        return Err("the field does not run over body paragraphs of one section".into());
    };
    if !field.result.iter().any(|(paragraph, _)| *paragraph == begin.0) {
        return Err("no plain run in the first paragraph to hold the first entry".into());
    }
    let blocks = &document.sections[section].blocks;
    let middle: Vec<Id> = blocks[range.start + 1..range.end - 1].iter().filter_map(block_paragraph_id).collect();
    if middle.iter().any(|id| scan.protected.contains(id)) {
        return Err("a protected run in an entry paragraph".into());
    }
    if middle.iter().any(|id| scan.marked.contains(id)) {
        return Err("a marker in an entry paragraph".into());
    }
    let mut order: Vec<&Paragraph> = Vec::new();
    flow::tree::for_each_paragraph(document, |p| order.push(p));
    let mut entries = Vec::new();
    let mut levels = Vec::new();
    for p in order {
        let Some(level) = p.style_ref.as_deref().and_then(|style| headings.get(style)) else { continue };
        if !(low..=high).contains(level) {
            continue;
        }
        let text = shown_text(p);
        if p.id == begin.0 || p.id == end.0 || middle.contains(&p.id) {
            return Err(format!("heading {text:?} is inside the field"));
        }
        let page = pages.of(&p.id).ok_or_else(|| format!("heading {text:?} is on no page"))?;
        entries.push(format!("{text}\t{}", pages.text(page, "")));
        levels.push(*level);
    }
    if entries.is_empty() {
        return Err("no heading in its levels".into());
    }
    let head = entries.remove(0);
    Ok(Toc { first: begin.0.clone(), last: end.0.clone(), head, middle: entries, levels })
}

/// Whether a `TOC` instruction has a switch that selects entries other than the outline levels (`\t`, `\c`, `\a`, `\f`).
fn unsupported_toc_switch(instruction: &str) -> bool {
    instruction.split_whitespace().any(|word| matches!(word, "\\t" | "\\c" | "\\a" | "\\f"))
}

/// The id of a paragraph block.
fn block_paragraph_id(block: &FlowBlock) -> Option<Id> {
    match block {
        FlowBlock::Paragraph(p) => Some(p.id.clone()),
        _ => None,
    }
}

/// The levels of a `TOC` field's `\o "a-b"` switch.
fn toc_levels(instruction: &str) -> Option<(u32, u32)> {
    let words: Vec<&str> = instruction.split_whitespace().collect();
    let at = words.iter().position(|w| *w == "\\o")?;
    let (low, high) = words.get(at + 1)?.trim_matches('"').split_once('-')?;
    Some((low.parse().ok()?, high.parse().ok()?))
}

/// The section index and the block range of the body paragraphs `first` to `last`, when both are top-level paragraphs of one
/// section and every block between them is a paragraph.
fn toc_span(document: &FlowDocument, first: &str, last: &str) -> Option<(usize, Range<usize>)> {
    for (k, section) in document.sections.iter().enumerate() {
        let index_of = |id: &str| section.blocks.iter().position(|block| matches!(block, FlowBlock::Paragraph(p) if p.id == id));
        if let (Some(a), Some(b)) = (index_of(first), index_of(last)) {
            if a >= b || !section.blocks[a..=b].iter().all(|block| matches!(block, FlowBlock::Paragraph(_))) {
                return None;
            }
            return Some((k, a..b + 1));
        }
    }
    None
}

/// The restart number (`\r n`) and the number format (`\*`, see [`number_format`]) of a `SEQ` field's switches.
fn seq_switches(words: &[&str]) -> (Option<u32>, Fmt) {
    let mut reset = None;
    let mut format = Fmt::Decimal;
    let mut i = 0;
    while i < words.len() {
        match words[i] {
            "\\r" => {
                reset = words.get(i + 1).and_then(|n| n.parse().ok());
                i += 2;
            }
            "\\*" => {
                format = number_format(words.get(i + 1).copied());
                i += 2;
            }
            word => {
                if let Some(name) = word.strip_prefix("\\*") {
                    format = number_format(Some(name));
                }
                i += 1;
            }
        }
    }
    (reset, format)
}

/// The number format of a `\*` switch: the formats of Word's caption numbering (record 441, docs/office/word-caption-more.md),
/// else decimal.
pub(crate) fn number_format(name: Option<&str>) -> Fmt {
    match name {
        Some("ROMAN") => Fmt::UpperRoman,
        Some("roman") => Fmt::LowerRoman,
        Some("ALPHABETIC") => Fmt::UpperLetter,
        Some("alphabetic") => Fmt::LowerLetter,
        Some("CIRCLENUM") => Fmt::DecimalEnclosedCircle,
        Some("GANADA") => Fmt::Ganada,
        Some("CHOSUNG") => Fmt::Chosung,
        _ => Fmt::Decimal,
    }
}

/// The bookmark that a `REF` or `PAGEREF` field names as its first argument.
fn bookmark_named<'a>(scan: &'a Scan, field: &Field) -> Option<&'a Bookmark> {
    scan.bookmarks.get(field.instruction.split_whitespace().nth(1)?)
}

/// The text of a bookmark that lies in one paragraph, with the planned texts of `runs` in place of the stored ones.
fn bookmark_text(scan: &Scan, bookmark: &Bookmark, runs: &BTreeMap<Id, String>) -> Option<String> {
    let end = bookmark.end.as_ref().filter(|end| end.0 == bookmark.start.0)?;
    let inside = scan.runs.get(&bookmark.start.0)?.iter().filter(|r| r.origin.is_some_and(|o| o > bookmark.start.1 && o < end.1));
    let text: String = inside.map(|r| runs.get(&r.id).cloned().unwrap_or_else(|| r.text.clone())).collect();
    Some(text.replace('\u{FFFC}', ""))
}

/// Sets the stored result of a field: its first run takes `text` and its other runs are emptied. False when the result has
/// no plain run.
fn set_result(runs: &mut BTreeMap<Id, String>, result: &[(Id, Id)], text: String) -> bool {
    let Some(((_, first), rest)) = result.split_first() else { return false };
    runs.insert(first.clone(), text);
    for (_, id) in rest {
        runs.insert(id.clone(), String::new());
    }
    true
}

/// The document with `plan` applied, and the paragraphs it creates, each with the id of the paragraph its format comes from.
/// Each table of contents keeps its first and last paragraphs and takes its entries between them as new paragraphs. An
/// entry takes the "toc N" style of its level from `styles` when the document has it, else the first paragraph's style.
fn apply(document: &FlowDocument, plan: &Plan, styles: &BTreeMap<u32, String>) -> (FlowDocument, Vec<(Id, Id)>) {
    let mut out = document.clone();
    flow::tree::for_each_paragraph_mut(&mut out, |p| {
        for run in &mut p.runs {
            if let Some(text) = plan.runs.get(&run.id) {
                run.text = text.clone();
            }
        }
    });
    let mut created = Vec::new();
    for toc in &plan.tocs {
        let Some((k, range)) = toc_span(&out, &toc.first, &toc.last) else { continue };
        let blocks = &mut out.sections[k].blocks;
        let FlowBlock::Paragraph(template) = blocks[range.start].clone() else { continue };
        let style = template.runs.first().map(|r| r.style.clone()).unwrap_or_default();
        let mut fresh = Vec::new();
        for (k, text) in toc.middle.iter().enumerate() {
            let id = new_id();
            let run = TextRun { style: style.clone(), ..TextRun::new(new_id(), text.clone()) };
            created.push((id.clone(), template.id.clone()));
            let style_ref = toc.levels.get(k + 1).and_then(|level| styles.get(level)).cloned().or_else(|| template.style_ref.clone());
            fresh.push(FlowBlock::Paragraph(Paragraph { id, runs: vec![run], style_ref, format: template.format.clone() }));
        }
        blocks.splice(range.start + 1..range.end - 1, fresh);
    }
    (out, created)
}

/// The document with `plan` written as tracked changes, dated `date`. A plain run that takes new text becomes two runs: a
/// `w:ins` run with the new text, placed before the old run, and the old run, emptied and recorded as a `w:del` of its
/// removed text. The markers before the old run move to the insertion, so the insertion stays after them; the markers
/// of the comment ranges stay with the deletion, as a removed range keeps its end after the removed text. A run that is an
/// insertion of this change takes the new text in place. An empty new text writes only the deletion.
fn track_changes(document: &FlowDocument, plan: &Plan, records: &mut Records, date: &str) -> FlowDocument {
    let mut out = document.clone();
    flow::tree::for_each_paragraph_mut(&mut out, |p| {
        if !p.runs.iter().any(|run| plan.runs.contains_key(&run.id)) {
            return;
        }
        let mut runs = Vec::with_capacity(p.runs.len() + 1);
        for mut run in std::mem::take(&mut p.runs) {
            let Some(text) = plan.runs.get(&run.id) else {
                runs.push(run);
                continue;
            };
            let revision = match records.get(&run.id) {
                Some(Rec::Run { revision, .. }) => revision.clone(),
                _ => None,
            };
            match revision {
                Some(Revision::Inserted { .. }) => {
                    run.text = text.clone();
                    runs.push(run);
                }
                Some(Revision::Deleted { .. }) => runs.push(run),
                None if *text == run.text => runs.push(run),
                None => {
                    let Some(Rec::Run { origin, direct, rstyle, lead, revision, link, from, .. }) = records.get_mut(&run.id) else {
                        runs.push(run);
                        continue;
                    };
                    *revision = Some(Revision::Deleted { date: date.to_owned(), text: run.text.clone(), within: None, id: None });
                    let (origin, direct, rstyle, link, from) = (*origin, direct.clone(), rstyle.clone(), *link, from.clone());
                    let moved = if text.is_empty() { Vec::new() } else { std::mem::take(lead) };
                    if !text.is_empty() {
                        let fresh = TextRun { style: run.style.clone(), ..TextRun::new(new_id(), text.clone()) };
                        records.insert(
                            fresh.id.clone(),
                            Rec::Run {
                                origin,
                                atom: false,
                                direct,
                                rstyle,
                                lead: moved,
                                range_starts: Vec::new(),
                                range_ends: Vec::new(),
                                revision: Some(Revision::Inserted { date: date.to_owned(), author: crate::model::REVISION_AUTHOR.to_string(), source: None }), note: None, link, from,
                            },
                        );
                        runs.push(fresh);
                    }
                    run.text = String::new();
                    runs.push(run);
                }
            }
        }
        p.runs = runs;
    });
    out
}

/// The text of a paragraph with its object placeholders removed.
fn shown_text(p: &Paragraph) -> String {
    flow::logical_text(p).replace('\u{FFFC}', "")
}

/// The text of each paragraph in document order, by paragraph id.
fn paragraph_texts(document: &FlowDocument) -> Vec<(Id, String)> {
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| out.push((p.id.clone(), shown_text(p))));
    out
}

/// The ids of the paragraphs of `new` whose text differs from `old`, or that `old` does not have.
fn changed_paragraphs(old: &[(Id, String)], new: &[(Id, String)]) -> Vec<Id> {
    let before: BTreeMap<&str, &str> = old.iter().map(|(id, text)| (id.as_str(), text.as_str())).collect();
    new.iter()
        .filter(|(id, text)| before.get(id.as_str()).is_none_or(|old_text| *old_text != text.as_str()))
        .map(|(id, _)| id.clone())
        .collect()
}

/// The paragraph ids of `document` with their run ids.
fn run_ids_by_paragraph(document: &FlowDocument) -> BTreeMap<Id, Vec<Id>> {
    let mut out = BTreeMap::new();
    flow::tree::for_each_paragraph(document, |p| {
        out.insert(p.id.clone(), p.runs.iter().map(|r| r.id.clone()).collect::<Vec<Id>>());
    });
    out
}

/// Brings the records in line with the update. A created paragraph and its runs take the paragraph and run format of their
/// template (the first paragraph of the table of contents). Records of removed paragraphs and their runs leave.
fn sync_records(old: &FlowDocument, new: &FlowDocument, created: &[(Id, Id)], records: &mut Records) {
    let old_runs = run_ids_by_paragraph(old);
    let new_runs = run_ids_by_paragraph(new);
    for (paragraph, runs) in &old_runs {
        if !new_runs.contains_key(paragraph) {
            records.remove(paragraph);
            for run in runs {
                records.remove(run);
            }
        }
    }
    for (paragraph, template) in created {
        let (direct, list) = match records.get(template) {
            Some(Rec::Paragraph { direct, list, .. }) => (direct.clone(), list.clone()),
            _ => (BTreeSet::new(), None),
        };
        records.insert(paragraph.clone(), Rec::Paragraph { path: None, direct, tail: Vec::new(), revision: None, list, split_from: None, fresh_mark: false, format_change: None, fields: Vec::new(), deleted: Vec::new(), tracked_deleted: Vec::new(), bookmarks: Vec::new() });
        let (run_direct, rstyle) = match new_runs.get(template).and_then(|runs| runs.first()).and_then(|run| records.get(run)) {
            Some(Rec::Run { direct, rstyle, .. }) => (direct.clone(), rstyle.clone()),
            _ => (BTreeSet::new(), None),
        };
        for run in new_runs.get(paragraph).into_iter().flatten() {
            records.insert(run.clone(), Rec::Run { origin: None, atom: false, direct: run_direct.clone(), rstyle: rstyle.clone(), lead: Vec::new(), range_starts: Vec::new(), range_ends: Vec::new(), revision: None, note: None, link: None, from: None });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::DocxEngine;
    use crate::word_axes::{block_after, find_paragraph, new_paragraph, Assets, Product};
    use designllm_contracts::{Diagnostic, EngineAdapter, Operation};
    use designllm_package::Package;
    use serde_json::Value;
    use std::io::Read;

    const CASES: &str = include_str!("../../../../docs/office/word-axes2.jsonl");
    const EDIT_MODEL: &str = include_str!("../../../../docs/office/word-edit-model.jsonl");

    /// Decodes standard base64, which the measurement file uses for its part archives.
    fn base64(text: &str) -> Vec<u8> {
        let value = |c: u8| match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("base64 {c}"),
        };
        let clean: Vec<u8> = text.bytes().filter(|c| *c != b'=').collect();
        let mut out = Vec::new();
        for chunk in clean.chunks(4) {
            let mut n = 0u32;
            for (i, c) in chunk.iter().enumerate() {
                n |= u32::from(value(*c)) << (18 - 6 * i);
            }
            out.extend_from_slice(&n.to_be_bytes()[1..chunk.len()]);
        }
        out
    }

    /// A case of `docs/office/word-axes2.jsonl`: the document Word measured, the edit made before the update, and Word's text
    /// of each paragraph after `Fields.Update`.
    struct Measured {
        docx: Vec<u8>,
        edit: Option<Value>,
        updated: Vec<String>,
    }

    fn measured(id: &str) -> Measured {
        measured_with(id, |_, xml| xml)
    }

    /// `measured`, with each XML part passed through `change` (its name and text) before the package is written.
    fn measured_with(id: &str, change: impl Fn(&str, String) -> String) -> Measured {
        let mut blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut bases: BTreeMap<String, Value> = BTreeMap::new();
        let mut case = None;
        for line in CASES.lines().skip(1) {
            let row: Value = serde_json::from_str(line).unwrap();
            if let Some(zipped) = row.get("blobs").and_then(Value::as_str) {
                let mut archive = zip::ZipArchive::new(std::io::Cursor::new(base64(zipped))).unwrap();
                for i in 0..archive.len() {
                    let mut entry = archive.by_index(i).unwrap();
                    let name = entry.name().unwrap().to_string();
                    let mut bytes = Vec::new();
                    entry.read_to_end(&mut bytes).unwrap();
                    blobs.insert(name, bytes);
                }
            } else if let (Some(base), Some(parts)) = (row.get("base").and_then(Value::as_str), row.get("parts")) {
                bases.insert(base.to_owned(), parts.clone());
            } else if row.get("id").and_then(Value::as_str) == Some(id) {
                case = Some(row);
            }
        }
        let case = case.unwrap_or_else(|| panic!("no case {id}"));
        let mut package = Package::new();
        for (name, sha) in bases[case["base"].as_str().unwrap()].as_object().unwrap() {
            let text = change(name, String::from_utf8(blobs[sha.as_str().unwrap()].clone()).unwrap());
            package.set_part(name, text.into_bytes()).unwrap();
        }
        // Cases of other families keep no paragraph texts; their lists stay empty.
        let updated = case["word"]["updated"].as_array().map_or_else(Vec::new, |a| a.iter().map(|s| s.as_str().unwrap().to_owned()).collect());
        Measured { docx: package.encode().unwrap(), edit: case.get("op").cloned(), updated }
    }

    /// The paragraph of `lines` whose text starts with its marker (`P005`).
    fn line<'a>(lines: &'a [String], marker: &str) -> &'a str {
        lines.iter().find(|l| l.split(' ').next() == Some(marker)).map(String::as_str).unwrap_or_else(|| panic!("no paragraph {marker}"))
    }

    /// The text of `text` between `before` and `after`.
    fn between<'a>(text: &'a str, before: &str, after: &str) -> &'a str {
        let start = text.find(before).unwrap_or_else(|| panic!("{before:?} not in {text:?}")) + before.len();
        let end = text[start..].find(after).unwrap_or_else(|| panic!("{after:?} not in {text:?}")) + start;
        &text[start..end]
    }

    fn texts(document: &FlowDocument) -> Vec<String> {
        paragraph_texts(document).into_iter().map(|(_, text)| text).collect()
    }

    fn open(product: &Product, docx: &[u8]) -> (Assets, Artifact) {
        let assets = Assets::default();
        let artifact = product.open(docx, &assets).unwrap();
        (assets, artifact)
    }

    /// The change `operations` make to `artifact`, saved and reopened with its own assets store, and its diagnostics.
    fn apply_change(product: &Product, assets: &Assets, artifact: &Artifact, operations: &[Operation]) -> (Assets, Artifact, Vec<Diagnostic>) {
        let context = EngineContext { assets, renderer: &product.renderer };
        let prepared = DocxEngine.prepare_change(artifact, operations, &context).unwrap();
        let output = product.save(&prepared.artifact, assets).unwrap();
        let again = Assets::default();
        let reopened = product.open(&output, &again).unwrap();
        (again, reopened, prepared.diagnostics)
    }

    /// The operation of a measured case's edit (`set_text`, `remove` or `insert_para`), as word_axes2.rs replays it.
    fn edit_operation(document: &FlowDocument, op: &Value) -> Operation {
        match op["op"].as_str().unwrap() {
            "set_text" => {
                let find = op["find"].as_str().unwrap();
                let mut node_id = None;
                flow::tree::for_each_paragraph(document, |p| {
                    if node_id.is_none() && shown_text(p) == find {
                        node_id = Some(p.id.clone());
                    }
                });
                Operation::SetText { node_id: node_id.unwrap(), text: op["text"].as_str().unwrap().into() }
            }
            "remove" => Operation::RemoveNode { node_id: find_paragraph(document, op["target"].as_str().unwrap()).id.clone() },
            "insert_para" => {
                let after = op["after"].as_str().unwrap();
                let (section_id, index) = block_after(document, after);
                let mut block = new_paragraph(find_paragraph(document, after), op["text"].as_str().unwrap());
                block.format.page_break_before = op["page_break_before"].as_bool() == Some(true);
                Operation::InsertFlowBlock { section_id, index, block: FlowBlock::Paragraph(block) }
            }
            other => panic!("unknown edit {other}"),
        }
    }

    /// The document of `case` after its edit (when `edited`) and then the update, saved and reopened.
    fn updated_case(product: &Product, case: &Measured, edited: bool) -> (Assets, Artifact, Vec<Diagnostic>) {
        let (assets, artifact) = open(product, &case.docx);
        let (assets, artifact) = match (&case.edit, edited) {
            (Some(op), true) => {
                let operation = edit_operation(engine::document_of(&artifact).unwrap(), op);
                let (assets, artifact, _) = apply_change(product, &assets, &artifact, &[operation]);
                (assets, artifact)
            }
            _ => (assets, artifact),
        };
        apply_change(product, &assets, &artifact, &[Operation::UpdateFields])
    }

    /// The text of the saved document part of `docx`.
    fn document_xml(docx: &[u8]) -> String {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(docx)).unwrap();
        let mut entry = archive.by_name("word/document.xml").unwrap();
        let mut text = String::new();
        entry.read_to_string(&mut text).unwrap();
        text
    }

    /// The field characters (their type) and the instruction texts of a document part, in document order.
    fn field_tokens(xml: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut rest = xml;
        while let Some(at) = [rest.find("<w:fldChar "), rest.find("<w:instrText")].into_iter().flatten().min() {
            rest = &rest[at..];
            if rest.starts_with("<w:fldChar ") {
                let end = rest.find('>').unwrap();
                let kind = rest[..end].split("w:fldCharType=\"").nth(1).and_then(|s| s.split('"').next()).unwrap_or("?");
                out.push(kind.to_owned());
                rest = &rest[end..];
            } else {
                let body = rest.find('>').unwrap() + 1;
                let close = rest.find("</w:instrText>").unwrap();
                out.push(format!("instr:{}", &rest[body..close]));
                rest = &rest[close..];
            }
        }
        out
    }

    #[test]
    fn the_update_gives_the_updated_view_word_shows() {
        let product = Product::new();
        if !product.layout_fonts {
            eprintln!("fields: Times New Roman or Malgun Gothic is not installed; the layout tests are skipped");
            return;
        }
        let case = measured("field/body/none");
        let (_, reopened, diagnostics) = updated_case(&product, &case, false);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(texts(engine::document_of(&reopened).unwrap()), case.updated);
    }

    #[test]
    fn toc_lines_are_rebuilt_with_their_pages_as_word_does() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let case = measured("field/body/none");
        let (_, reopened, _) = updated_case(&product, &case, false);
        let got = texts(engine::document_of(&reopened).unwrap());
        // The entries and the empty paragraph that ends the field (paragraphs 1 to 4).
        assert_eq!(got[1..=4], case.updated[1..=4]);
    }

    #[test]
    fn seq_counts_each_identifier_in_document_order_with_its_format() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let case = measured("field/body/none");
        let (_, reopened, _) = updated_case(&product, &case, false);
        let got = texts(engine::document_of(&reopened).unwrap());
        for marker in ["P004", "P005", "P006", "P007", "P008"] {
            assert_eq!(line(&got, marker), line(&case.updated, marker), "{marker}");
        }
    }

    #[test]
    fn ref_takes_the_text_of_its_bookmark_after_the_update() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let case = measured("field/body/none");
        let (_, reopened, _) = updated_case(&product, &case, false);
        let got = texts(engine::document_of(&reopened).unwrap());
        assert_eq!(between(line(&got, "P009"), "see Figure ", " on page "), "2");
    }

    #[test]
    fn pageref_takes_the_page_of_its_bookmark() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let case = measured("field/body/none");
        let (_, reopened, _) = updated_case(&product, &case, false);
        let got = texts(engine::document_of(&reopened).unwrap());
        assert_eq!(between(line(&got, "P009"), " on page ", " now "), "3");
    }

    #[test]
    fn page_takes_the_page_of_its_paragraph() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let case = measured("field/body/none");
        let (_, reopened, _) = updated_case(&product, &case, false);
        let got = texts(engine::document_of(&reopened).unwrap());
        assert_eq!(line(&got, "P009").rsplit(" now ").next(), Some("4"));
    }

    #[test]
    fn the_update_follows_an_edit_made_before_it() {
        for id in ["field/body/set_text_heading", "field/body/remove_P004", "field/body/insert_break_after_P002"] {
            let product = Product::new();
            if !product.layout_fonts {
                return;
            }
            let case = measured(id);
            let (_, reopened, diagnostics) = updated_case(&product, &case, true);
            assert!(diagnostics.is_empty(), "{id}: {diagnostics:?}");
            assert_eq!(texts(engine::document_of(&reopened).unwrap()), case.updated, "{id}");
        }
    }

    #[test]
    fn the_update_in_the_same_change_set_follows_the_other_operations() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let case = measured("field/body/set_text_heading");
        let (assets, artifact) = open(&product, &case.docx);
        let edit = edit_operation(engine::document_of(&artifact).unwrap(), case.edit.as_ref().unwrap());
        // The update is listed first: it still runs after the edit.
        let (_, reopened, diagnostics) = apply_change(&product, &assets, &artifact, &[Operation::UpdateFields, edit]);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(texts(engine::document_of(&reopened).unwrap()), case.updated);
    }

    #[test]
    fn the_field_characters_and_instructions_stay_where_they_are() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let case = measured("field/body/none");
        let (assets, artifact) = open(&product, &case.docx);
        let before = field_tokens(&document_xml(&product.save(&artifact, &assets).unwrap()));
        let (assets, updated, _) = updated_case(&product, &case, false);
        let after = field_tokens(&document_xml(&product.save(&updated, &assets).unwrap()));
        assert!(before.iter().any(|t| t.starts_with("instr:") && t.contains("TOC")), "{before:?}");
        assert_eq!(after, before);
    }

    #[test]
    fn a_field_whose_result_is_a_protected_run_keeps_its_stored_text() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        // The PAGE field of P009 written as a `fldSimple`: its result is a protected run, which a field result may not take.
        let case = measured_with("field/body/none", |name, xml| {
            if name != "word/document.xml" {
                return xml;
            }
            let complex = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t xml:space="preserve">9</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
            assert!(xml.contains(complex), "the PAGE field of P009 is not in the base document");
            xml.replace(complex, r#"<w:fldSimple w:instr=" PAGE "><w:r><w:t xml:space="preserve">9</w:t></w:r></w:fldSimple>"#)
        });
        let (assets, artifact) = open(&product, &case.docx);
        let stored = texts(engine::document_of(&artifact).unwrap());
        let (_, reopened, diagnostics) = apply_change(&product, &assets, &artifact, &[Operation::UpdateFields]);
        let got = texts(engine::document_of(&reopened).unwrap());
        assert!(diagnostics.iter().any(|d| d.code == diag::FIELD_NOT_UPDATED && d.message.starts_with("PAGE:")), "{diagnostics:?}");
        // The PAGE slot of P009 keeps its stored text, while the REF slot in the same paragraph is still updated.
        assert_eq!(line(&got, "P009").rsplit(" now ").next(), line(&stored, "P009").rsplit(" now ").next());
        assert_eq!(between(line(&got, "P009"), "see Figure ", " on page "), "2");
    }

    #[test]
    fn updating_again_changes_nothing() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let case = measured("field/body/none");
        let (assets, artifact) = open(&product, &case.docx);
        let (assets, artifact, _) = apply_change(&product, &assets, &artifact, &[Operation::UpdateFields]);
        let (_, twice, diagnostics) = apply_change(&product, &assets, &artifact, &[Operation::UpdateFields]);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(texts(engine::document_of(&twice).unwrap()), case.updated);
    }

    #[test]
    fn a_removed_heading_is_no_longer_listed_by_the_table_of_contents() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let case = measured("field/body/none");
        // The stored document, before the update: its first token "Charlie" is the heading, not a table of contents line.
        let (assets, artifact) = open(&product, &case.docx);
        let heading = find_paragraph(engine::document_of(&artifact).unwrap(), "Charlie").id.clone();
        let (assets, artifact, _) = apply_change(&product, &assets, &artifact, &[Operation::RemoveNode { node_id: heading }]);
        let (_, reopened, diagnostics) = apply_change(&product, &assets, &artifact, &[Operation::UpdateFields]);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let got = texts(engine::document_of(&reopened).unwrap());
        assert!(got[1].starts_with("Alpha heading\t") && got[2].starts_with("Bravo heading\t"), "{got:?}");
        assert_eq!(got[3], "");
        assert!(!got[..4].iter().any(|t| t.starts_with("Charlie heading")), "{got:?}");
    }

    /// The `rev` document of `docs/office/word-edit-model.jsonl`, the base of its `update_fields` cases, with track changes
    /// switched on when `track` is set.
    fn edit_model_rev(track: bool) -> Vec<u8> {
        let line = EDIT_MODEL.lines().find(|l| l.contains("\"blob\": \"rev\"")).unwrap();
        let row: Value = serde_json::from_str(line).unwrap();
        let docx = base64(row["zip_base64"].as_str().unwrap());
        if !track {
            return docx;
        }
        let mut package = Package::open(&docx).unwrap();
        let xml = String::from_utf8(package.part("word/settings.xml").unwrap().to_vec()).unwrap();
        let at = xml.find("<w:settings").and_then(|s| xml[s..].find('>').map(|e| s + e + 1)).unwrap();
        package.set_part("word/settings.xml", format!("{}<w:trackRevisions/>{}", &xml[..at], &xml[at..]).into_bytes()).unwrap();
        package.encode().unwrap()
    }

    /// The text between `from` and `to` in an XML part (the first `to` after `from`).
    fn xml_between<'a>(xml: &'a str, from: &str, to: &str) -> &'a str {
        let start = xml.find(from).unwrap_or_else(|| panic!("{from:?} not in the document"));
        let end = xml[start..].find(to).unwrap_or_else(|| panic!("{to:?} not after {from:?}")) + start;
        &xml[start..end]
    }

    #[test]
    fn tracked_update_writes_the_new_result_before_the_old_one_as_word_does() {
        // rev/track/update_fields_seq: the result "9" of `SEQ Tbl` becomes "1" as `w:ins` "1" followed by `w:del` "9", inside
        // the field, between the separate and the end mark. The paragraph then reads "P007 uniform 1 victor".
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let docx = edit_model_rev(true);
        let (assets, artifact) = open(&product, &docx);
        let context = EngineContext { assets: &assets, renderer: &product.renderer };
        let prepared = DocxEngine.prepare_change(&artifact, &[Operation::UpdateFields], &context).unwrap();
        let output = product.save(&prepared.artifact, &assets).unwrap();
        let xml = document_xml(&output);
        let original = document_xml(&docx);
        assert_eq!(field_tokens(&xml), field_tokens(&original), "the field characters and the instruction stay");
        let result = xml_between(&xml, "uniform", "victor");
        let (ins, del) = (result.find("<w:ins ").unwrap(), result.find("<w:del ").unwrap());
        assert!(ins < del, "the insertion comes before the deletion: {result}");
        assert!(result[ins..del].contains(">1</w:t>"), "{result}");
        assert!(result[del..].contains(">9</w:delText>"), "{result}");
        assert!(result.find("fldCharType=\"separate\"").unwrap() < ins, "the new result is inside the field: {result}");
        // Since S4 the product reads its own plain `w:ins` as editable text, so the reopened paragraph reads as in Word.
        let reopened = product.open(&output, &Assets::default()).unwrap();
        let got = texts(engine::document_of(&reopened).unwrap());
        assert_eq!(line(&got, "P007"), "P007 uniform 1 victor");
    }

    #[test]
    fn toc_levels_read_the_outline_range() {
        assert_eq!(toc_levels(r#" TOC \o "1-3" \h \z \u "#), Some((1, 3)));
        assert_eq!(toc_levels(r"TOC \h \z"), None);
    }

    #[test]
    fn toc_switches_that_select_other_entries_are_refused() {
        assert!(unsupported_toc_switch(r#"TOC \o "1-3" \t "Title,1""#));
        assert!(!unsupported_toc_switch(r#"TOC \o "1-3" \h \z \u"#));
    }

    #[test]
    fn seq_switches_read_the_restart_and_the_format() {
        assert_eq!(seq_switches(&["\\*", "ROMAN"]), (None, Fmt::UpperRoman));
        assert_eq!(seq_switches(&["\\r", "5", "\\*", "roman"]), (Some(5), Fmt::LowerRoman));
        assert_eq!(seq_switches(&["\\*", "ALPHABETIC"]), (None, Fmt::UpperLetter));
        assert_eq!(seq_switches(&["\\*", "alphabetic"]), (None, Fmt::LowerLetter));
        assert_eq!(seq_switches(&["\\*", "CIRCLENUM"]), (None, Fmt::DecimalEnclosedCircle));
        assert_eq!(seq_switches(&["\\*", "GANADA"]), (None, Fmt::Ganada));
        assert_eq!(seq_switches(&["\\*", "CHOSUNG"]), (None, Fmt::Chosung));
        assert_eq!(seq_switches(&["\\*Arabic"]), (None, Fmt::Decimal));
    }

    #[test]
    fn seq_with_a_c_switch_keeps_its_result_and_does_not_count() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let case = measured_with("field/body/none", |name, xml| {
            if name != "word/document.xml" {
                return xml;
            }
            let at = xml.match_indices(" SEQ Figure ").nth(1).map(|(at, _)| at).expect("two SEQ Figure fields");
            format!("{} SEQ Figure \\c {}", &xml[..at], &xml[at + " SEQ Figure ".len()..])
        });
        let (_, stored) = open(&product, &case.docx);
        let before = texts(engine::document_of(&stored).unwrap());
        let (_, reopened, diagnostics) = updated_case(&product, &case, false);
        assert!(diagnostics.iter().any(|d| d.code == diag::FIELD_NOT_UPDATED && d.message.contains("\\c")), "{diagnostics:?}");
        let after = texts(engine::document_of(&reopened).unwrap());
        let line = |lines: &[String], id: &str| lines.iter().find(|t| t.starts_with(id)).cloned().unwrap_or_default();
        assert_eq!(line(&after, "P005"), line(&before, "P005"), "the field with \\c keeps its stored result");
        assert_eq!(line(&after, "P007"), "P007 Figure 2 third", "the \\c field does not count: {after:?}");
    }

    #[test]
    fn seq_with_an_s_switch_leaves_its_identifier_as_stored() {
        let product = Product::new();
        if !product.layout_fonts {
            return;
        }
        let case = measured_with("field/body/none", |name, xml| {
            if name != "word/document.xml" {
                return xml;
            }
            let at = xml.find(" SEQ Table ").expect("a SEQ Table field");
            format!("{} SEQ Table \\s 1 {}", &xml[..at], &xml[at + " SEQ Table ".len()..])
        });
        let (_, stored) = open(&product, &case.docx);
        let before = texts(engine::document_of(&stored).unwrap());
        let (_, reopened, diagnostics) = updated_case(&product, &case, false);
        assert_eq!(diagnostics.iter().filter(|d| d.code == diag::FIELD_NOT_UPDATED && d.message.contains("\\s")).count(), 2, "{diagnostics:?}");
        let after = texts(engine::document_of(&reopened).unwrap());
        let tables = |lines: &[String]| lines.iter().filter(|t| t.contains("Table")).cloned().collect::<Vec<_>>();
        assert_eq!(tables(&after), tables(&before), "both SEQ Table fields stay as stored");
        assert!(after.iter().any(|t| t == "P007 Figure 3 third"), "the other identifiers are still updated: {after:?}");
    }

    #[test]
    fn kinds_are_the_updated_instructions_only() {
        assert_eq!(kind_of(" PAGEREF _Ref1 \\h "), Some(Kind::PageRef));
        assert_eq!(kind_of("PAGE"), Some(Kind::Page));
        assert_eq!(kind_of("NUMPAGES"), None);
        assert_eq!(kind_of("HYPERLINK \"x\""), None);
    }
}
