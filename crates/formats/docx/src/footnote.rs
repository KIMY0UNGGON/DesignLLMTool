//! Footnotes and endnotes that `insert_footnote` and `insert_endnote` make (Word's References > Insert Footnote, Insert Endnote).
//!
//! The model holds a new note as a protected reference run whose record carries the note's text (`model::Footnote::New`,
//! `EndnoteNew`). The save gives the new notes of each kind the ids after the highest id of that kind's part, in document order,
//! writes each reference run and appends each note to the part, as Word does. A document without the part gets one with Word's
//! separator and continuation separator notes, its relationship and its content type. The styles "footnote text" and "footnote
//! reference" ("endnote text", "endnote reference") are added when the document has none. The layout (`notes.rs`) reads the new
//! notes from the same XML. Word's markup for endnotes: docs/office/word-endnote-insert.md.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{DltError, DltResult, FlowDocument, Id};
use designllm_flow as flow;
use designllm_package::opc::{self, ContentTypes, Relationship, CONTENT_TYPES_PART};
use designllm_package::xml::{self as bx, Splice};
use designllm_package::Package;

use roxmltree::Node;

use crate::model::{Rec, Records};
use crate::styles::StyleTable;
use crate::tree::{elements, is_w, w_attr, Tree, NS_R, NS_W};
use crate::write;

pub(crate) const REL_FOOTNOTES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes";
pub(crate) const REL_ENDNOTES: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes";

/// A footnote or an endnote: the names Word writes for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum NoteKind {
    Footnote,
    Endnote,
}

impl NoteKind {
    pub(crate) const ALL: [NoteKind; 2] = [NoteKind::Footnote, NoteKind::Endnote];

    /// The note element (`w:footnote`, `w:endnote`); its part's root is the plural.
    pub(crate) fn element(self) -> &'static str {
        match self {
            Self::Footnote => "footnote",
            Self::Endnote => "endnote",
        }
    }

    fn root(self) -> &'static str {
        match self {
            Self::Footnote => "footnotes",
            Self::Endnote => "endnotes",
        }
    }

    pub(crate) fn relationship(self) -> &'static str {
        match self {
            Self::Footnote => REL_FOOTNOTES,
            Self::Endnote => REL_ENDNOTES,
        }
    }

    fn content_type(self) -> &'static str {
        match self {
            Self::Footnote => "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml",
            Self::Endnote => "application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml",
        }
    }

    /// The first letter of a note's key in the layout (`f<id>`, `e<id>`, `parse::parse_note_part`).
    pub(crate) fn key_prefix(self) -> char {
        match self {
            Self::Footnote => 'f',
            Self::Endnote => 'e',
        }
    }

    /// The number a reference shows: 1, 2, ... for a footnote, i, ii, ... for an endnote (Word's defaults).
    pub(crate) fn number(self, n: u32) -> String {
        match self {
            Self::Footnote => n.to_string(),
            Self::Endnote => crate::parse::roman_lower(n),
        }
    }

    fn reference_name(self) -> &'static str {
        match self {
            Self::Footnote => "footnote reference",
            Self::Endnote => "endnote reference",
        }
    }

    fn text_name(self) -> &'static str {
        match self {
            Self::Footnote => "footnote text",
            Self::Endnote => "endnote text",
        }
    }

    /// The style id a missing reference style takes.
    pub(crate) fn reference_id(self) -> &'static str {
        match self {
            Self::Footnote => "FootnoteReference",
            Self::Endnote => "EndnoteReference",
        }
    }

    /// Word's definition of the note text style, based on `based` (`<w:basedOn .../>` or nothing). The endnote one is Word 16's
    /// (Korean) as Insert Endnote adds it: no size change, no grid, left aligned.
    fn text_definition(self, based: &str) -> String {
        match self {
            Self::Footnote => format!(r#"<w:style w:type="paragraph" w:styleId="FootnoteText"><w:name w:val="footnote text"/>{based}<w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>"#),
            Self::Endnote => format!(r#"<w:style w:type="paragraph" w:styleId="EndnoteText"><w:name w:val="endnote text"/>{based}<w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:pPr><w:snapToGrid w:val="0"/><w:jc w:val="left"/></w:pPr></w:style>"#),
        }
    }

    fn reference_definition(self, based: &str) -> String {
        match self {
            Self::Footnote => format!(r#"<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/>{based}<w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>"#),
            Self::Endnote => format!(r#"<w:style w:type="character" w:styleId="EndnoteReference"><w:name w:val="endnote reference"/>{based}<w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>"#),
        }
    }

    /// The separator and continuation separator notes that open a new part, as Word writes them.
    fn separators(self) -> String {
        let e = self.element();
        format!(
            r#"<w:{e} w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:separator/></w:r></w:p></w:{e}><w:{e} w:type="continuationSeparator" w:id="0"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:{e}>"#
        )
    }
}

/// The style ids the notes take, and the definitions of those the document lacks.
pub(crate) struct NoteStyles {
    pub(crate) text: String,
    pub(crate) reference: String,
    pub(crate) missing: Vec<String>,
    /// The document has the note reference style.
    pub(crate) reference_known: bool,
}

/// The style of `kind` named `name` (Word's built-in name, whatever the id: a Korean Word names its ids `a1`, ...).
pub(crate) fn style_named(styles: &StyleTable, name: &str, kind: &str) -> Option<String> {
    styles.styles.values().find(|d| d.kind == kind && d.name.eq_ignore_ascii_case(name)).map(|d| d.id.clone())
}

/// The ids of the `kind` note styles of `styles`, with Word's definitions of those it has not (Word 16 adds them on Insert
/// Footnote and Insert Endnote).
pub(crate) fn note_styles(styles: &StyleTable, kind: NoteKind) -> NoteStyles {
    let mut missing = Vec::new();
    let text = style_named(styles, kind.text_name(), "paragraph").unwrap_or_else(|| {
        let based = styles.default_paragraph.as_deref().map(|id| format!(r#"<w:basedOn w:val="{id}"/>"#)).unwrap_or_default();
        missing.push(kind.text_definition(&based));
        match kind {
            NoteKind::Footnote => "FootnoteText",
            NoteKind::Endnote => "EndnoteText",
        }
        .to_string()
    });
    let reference_known = style_named(styles, kind.reference_name(), "character").is_some();
    let reference = style_named(styles, kind.reference_name(), "character").unwrap_or_else(|| {
        let based = style_named(styles, "Default Paragraph Font", "character").map(|id| format!(r#"<w:basedOn w:val="{id}"/>"#)).unwrap_or_default();
        missing.push(kind.reference_definition(&based));
        kind.reference_id().to_string()
    });
    NoteStyles { text, reference, missing, reference_known }
}

/// `styles` with the note styles of `kinds` it lacks, as the save writes them: the layout of new notes before the save reads them.
pub(crate) fn with_note_styles(styles: &StyleTable, kinds: &[NoteKind]) -> DltResult<StyleTable> {
    let missing: Vec<String> = kinds.iter().flat_map(|kind| note_styles(styles, *kind).missing).collect();
    let mut out = styles.clone();
    if missing.is_empty() {
        return Ok(out);
    }
    let xml = format!(r#"<w:styles xmlns:w="{NS_W}">{}</w:styles>"#, missing.concat());
    for (id, def) in StyleTable::parse(Some(xml.as_bytes()))?.styles {
        out.styles.entry(id).or_insert(def);
    }
    Ok(out)
}

/// The new notes of `kind` in `document`, in document order: each reference run and its note's text.
pub(crate) fn new_notes(document: &FlowDocument, records: &Records, kind: NoteKind) -> Vec<(Id, String)> {
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| {
        for run in &p.runs {
            if let Some(Rec::Run { note: Some(note), .. }) = records.get(&run.id) {
                if let Some(text) = note.new_text().filter(|_| note.kind() == kind) {
                    out.push((run.id.clone(), text.to_string()));
                }
            }
        }
    });
    out
}

/// The `kind` notes part of `doc_part`: the related one, or `footnotes.xml` (`endnotes.xml`) next to it, and whether it is related.
pub(crate) fn part_name(package: &Package, doc_part: &str, kind: NoteKind) -> DltResult<(String, bool)> {
    let rels = write::read_rels(package, doc_part)?;
    Ok(match write::related_part(&rels, doc_part, kind.relationship()) {
        Some(name) => (name, true),
        None => (format!("{}{}.xml", doc_part.rsplit_once('/').map(|(folder, _)| format!("{folder}/")).unwrap_or_default(), kind.root()), false),
    })
}

/// The ids of the new `kind` notes: one after another above the highest note id of the part `existing`.
pub(crate) fn note_ids(existing: Option<&[u8]>, notes: &[(Id, String)], kind: NoteKind) -> DltResult<BTreeMap<Id, i64>> {
    let mut highest = 0;
    if let Some(bytes) = existing {
        let root = kind.root();
        let text = std::str::from_utf8(bytes).map_err(|e| DltError::invalid(format!("the {root} part is not UTF-8: {e}")))?;
        let doc = roxmltree::Document::parse(text).map_err(|e| DltError::invalid(format!("the {root} part cannot be read: {e}")))?;
        for node in doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == kind.element() && n.tag_name().namespace() == Some(NS_W)) {
            if let Some(id) = node.attribute((NS_W, "id")).and_then(|v| v.parse::<i64>().ok()) {
                highest = highest.max(id);
            }
        }
    }
    Ok(notes.iter().enumerate().map(|(k, (run, _))| (run.clone(), highest + 1 + k as i64)).collect())
}

/// The new notes of a document, by kind, and the kind and id the save gives each new reference run.
#[derive(Default)]
pub(crate) struct Planned {
    pub(crate) notes: Vec<(NoteKind, Vec<(Id, String)>)>,
    pub(crate) ids: BTreeMap<Id, (NoteKind, i64)>,
    /// The date of the tracked insertion of each new note inserted while Track Changes was on (425).
    pub(crate) tracked: BTreeMap<Id, String>,
}

/// Plans the new notes of `document` against the package whose main part is `doc_part`.
pub(crate) fn plan(package: &Package, doc_part: &str, document: &FlowDocument, records: &Records) -> DltResult<Planned> {
    let mut out = Planned::default();
    for kind in NoteKind::ALL {
        let notes = new_notes(document, records, kind);
        if notes.is_empty() {
            continue;
        }
        let (name, related) = part_name(package, doc_part, kind)?;
        let ids = note_ids(package.part(&name).ok().filter(|_| related), &notes, kind)?;
        out.ids.extend(ids.into_iter().map(|(run, id)| (run, (kind, id))));
        for (run, _) in &notes {
            if let Some(Rec::Run { revision: Some(crate::model::Revision::Inserted { date, .. }), .. }) = records.get(run) {
                out.tracked.insert(run.clone(), date.clone());
            }
        }
        out.notes.push((kind, notes));
    }
    Ok(out)
}

/// The reference run of the body, as Word writes it.
pub(crate) fn reference_xml(kind: NoteKind, id: i64, reference_style: &str) -> DltResult<Vec<u8>> {
    let style = designllm_package::xml::escape_attr(reference_style)?;
    let e = kind.element();
    Ok(format!(r#"<w:r><w:rPr><w:rStyle w:val="{style}"/></w:rPr><w:{e}Reference w:id="{id}"/></w:r>"#).into_bytes())
}

/// One note, as Word writes it: a note text paragraph that opens with the note's mark and a space. `insertion` is the `w:id`
/// and `w:date` of the tracked insertion of a note inserted while Track Changes is on: Word writes the mark and the text inside one
/// `w:ins` and leaves the paragraph mark as it is (tests/word-oracle/tracked_insert_cases.py foot, end; record 425).
pub(crate) fn note_xml(kind: NoteKind, id: i64, text: &str, styles: &NoteStyles, insertion: Option<(u32, &str)>) -> DltResult<String> {
    let text_style = designllm_package::xml::escape_attr(&styles.text)?;
    let reference = designllm_package::xml::escape_attr(&styles.reference)?;
    let e = kind.element();
    let runs = format!(
        r#"<w:r><w:rPr><w:rStyle w:val="{reference}"/></w:rPr><w:{e}Ref/></w:r><w:r><w:t xml:space="preserve"> </w:t>{}</w:r>"#,
        write::text_markup(text)?
    );
    let runs = match insertion {
        Some((ins, date)) => {
            let (author, date) = (bx::escape_attr(crate::model::REVISION_AUTHOR)?, bx::escape_attr(date)?);
            format!(r#"<w:ins w:id="{ins}" w:author="{author}" w:date="{date}">{runs}</w:ins>"#)
        }
        None => runs,
    };
    Ok(format!(r#"<w:{e} w:id="{id}"><w:p><w:pPr><w:pStyle w:val="{text_style}"/></w:pPr>{runs}</w:p></w:{e}>"#))
}

/// The highest `w:id` of the XML part `bytes` (0 when it has none or cannot be read).
fn highest_id(bytes: &[u8]) -> u32 {
    let Ok(tree) = Tree::parse(bytes) else { return 0 };
    tree.root().descendants().filter_map(|n| w_attr(n, "id")).filter_map(|v| v.parse::<u32>().ok()).max().unwrap_or(0)
}

/// A `kind` notes part that holds only `notes` (no separators), for the layout of the new notes.
pub(crate) fn bare_part(kind: NoteKind, notes: &[(i64, &str)], styles: &NoteStyles) -> DltResult<Vec<u8>> {
    let body: Vec<String> = notes.iter().map(|(id, text)| note_xml(kind, *id, text, styles, None)).collect::<DltResult<_>>()?;
    let root = kind.root();
    Ok(format!(r#"<w:{root} xmlns:w="{NS_W}" xmlns:r="{NS_R}">{}</w:{root}>"#, body.concat()).into_bytes())
}

/// `bytes` (an XML part whose root is `root` in the WordprocessingML namespace) with `markup` before the root's end tag.
pub(crate) fn append_to_root(bytes: &[u8], root: &str, markup: &str) -> DltResult<Vec<u8>> {
    let text = std::str::from_utf8(bytes).map_err(|e| DltError::invalid(format!("the {root} part is not UTF-8: {e}")))?;
    let doc = roxmltree::Document::parse(text).map_err(|e| DltError::invalid(format!("the {root} part cannot be read: {e}")))?;
    let element = doc.root_element();
    if element.tag_name().name() != root || element.tag_name().namespace() != Some(NS_W) || element.lookup_namespace_uri(Some("w")) != Some(NS_W) {
        return Err(DltError::unsupported(format!("the {root} part does not use the w prefix for WordprocessingML")));
    }
    let range = element.range();
    let end = text[range.clone()].rfind("</").map(|at| range.start + at);
    let mut out = Vec::with_capacity(bytes.len() + markup.len());
    match end {
        Some(at) => {
            out.extend_from_slice(&bytes[..at]);
            out.extend_from_slice(markup.as_bytes());
            out.extend_from_slice(&bytes[at..]);
        }
        None => {
            // An empty root `<w:x .../>` gets its content and an end tag.
            let close = range.end - 2;
            out.extend_from_slice(&bytes[..close]);
            out.extend_from_slice(format!(">{markup}</w:{root}>").as_bytes());
            out.extend_from_slice(&bytes[range.end..]);
        }
    }
    Ok(out)
}

/// Writes the new notes of the save, each kind in turn: the notes part (made with its relationship and content type when the
/// document has none), and the note styles the document lacks.
pub(crate) fn write(package: &mut Package, doc_part: &str, planned: &Planned) -> DltResult<()> {
    for (kind, notes) in &planned.notes {
        write_kind(package, doc_part, *kind, notes, &planned.ids, &planned.tracked)?;
    }
    Ok(())
}

/// The note ids the `kind` references of the body part `document` name.
fn referenced(document: &[u8], kind: NoteKind) -> DltResult<BTreeSet<String>> {
    let tree = Tree::parse(document)?;
    let reference = format!("{}Reference", kind.element());
    Ok(tree.root().descendants().filter(|n| is_w(*n, &reference)).filter_map(|n| w_attr(n, "id").map(str::to_owned)).collect())
}

/// Takes out of the notes parts the notes that the body part `before` referenced and the written body part of `package` no
/// longer does: Word deletes a footnote or an endnote with its reference (record 417; tests/word-oracle/note_reference_delete.py).
/// A note another reference still names stays, and so do the separators (no reference names them).
pub(crate) fn drop_dereferenced(package: &mut Package, doc_part: &str, before: &[u8]) -> DltResult<()> {
    let after = package.part(doc_part)?.to_vec();
    if after == before {
        return Ok(());
    }
    for kind in NoteKind::ALL {
        let gone: BTreeSet<String> = referenced(before, kind)?.difference(&referenced(&after, kind)?).cloned().collect();
        let (name, related) = part_name(package, doc_part, kind)?;
        if gone.is_empty() || !related || !package.has_part(&name) {
            continue;
        }
        let bytes = package.part(&name)?.to_vec();
        let tree = Tree::parse(&bytes)?;
        let splices: Vec<Splice> = elements(tree.root())
            .into_iter()
            .filter(|n| is_w(*n, kind.element()) && w_attr(*n, "id").is_some_and(|id| gone.contains(id)))
            .map(|n| Splice { range: tree.span(n), replacement: Vec::new() })
            .collect();
        package.set_part(&name, bx::apply_checked(&bytes, splices)?)?;
    }
    Ok(())
}

/// Marks as deleted the notes whose reference the written body part of `package` holds only inside a `w:del`, when the body part
/// `before` had it outside one or not at all. Word 16 (measured 2026-12-25, `word-oracle/tracked_note_and_replace_cases.py`)
/// keeps such a note and puts its mark and all its text in `w:del`, and `w:del` on each of its paragraph marks, with the author
/// and date of the reference's deletion. A note with more in it than runs (a link, an equation, a tracked change) is refused.
pub(crate) fn mark_deleted(package: &mut Package, doc_part: &str, before: &[u8]) -> DltResult<()> {
    let after = package.part(doc_part)?.to_vec();
    let holds = |needle: &[u8]| after.windows(needle.len()).any(|bytes| bytes == needle);
    if after == before || !holds(b"noteReference") || !holds(b"delText") && !holds(b":del ") {
        return Ok(());
    }
    let (old, new) = (Tree::parse(before)?, Tree::parse(&after)?);
    let deletion = |n: Node<'_, '_>| n.ancestors().find(|a| is_w(*a, "del")).map(|del| (w_attr(del, "author").unwrap_or_default().to_string(), w_attr(del, "date").unwrap_or_default().to_string()));
    let mut next = 0;
    for kind in NoteKind::ALL {
        let reference = format!("{}Reference", kind.element());
        let references = |tree: &Tree<'_>| {
            let mut out: BTreeMap<String, Option<(String, String)>> = BTreeMap::new();
            for node in tree.root().descendants().filter(|n| is_w(*n, &reference)) {
                if let Some(id) = w_attr(node, "id") {
                    let deleted = deletion(node);
                    out.entry(id.to_string()).and_modify(|held| if deleted.is_none() { *held = None }).or_insert(deleted);
                }
            }
            out
        };
        let was = references(&old);
        let deleted: BTreeMap<String, (String, String)> =
            references(&new).into_iter().filter_map(|(id, mark)| Some((id, mark?))).filter(|(id, _)| !matches!(was.get(id), Some(Some(_)))).collect();
        if deleted.is_empty() {
            continue;
        }
        let (name, _) = part_name(package, doc_part, kind)?;
        let bytes = package.part(&name)?.to_vec();
        if next == 0 {
            next = i64::from([doc_part.to_string(), part_name(package, doc_part, NoteKind::Footnote)?.0, part_name(package, doc_part, NoteKind::Endnote)?.0].iter().filter_map(|name| package.part(name).ok()).map(highest_id).max().unwrap_or(0)) + 1;
        }
        let tree = Tree::parse(&bytes)?;
        let mut splices = Vec::new();
        for note in elements(tree.root()).into_iter().filter(|n| is_w(*n, kind.element())) {
            let Some((author, date)) = w_attr(note, "id").and_then(|id| deleted.get(id)) else { continue };
            let mut marks = crate::table_structure::Marks::new(author, date, next)?;
            for paragraph in elements(note) {
                if !is_w(paragraph, "p") {
                    return Err(DltError::unsupported(format!("a {} with a table or other markup around its paragraphs cannot be deleted with Track Changes on", kind.element())));
                }
                let markup = crate::table_structure::deleted_paragraph(&tree, paragraph, kind.element(), &mut marks)?;
                splices.push(Splice { range: tree.span(paragraph), replacement: markup.into_bytes() });
            }
            next = marks.next();
        }
        package.set_part(&name, bx::apply_checked(&bytes, splices)?)?;
    }
    Ok(())
}

fn write_kind(
    package: &mut Package,
    doc_part: &str,
    kind: NoteKind,
    notes: &[(Id, String)],
    ids: &BTreeMap<Id, (NoteKind, i64)>,
    tracked: &BTreeMap<Id, String>,
) -> DltResult<()> {
    if notes.is_empty() {
        return Ok(());
    }
    let rels = write::read_rels(package, doc_part)?;
    let styles_name = write::styles_part(&rels, doc_part);
    let styles_bytes = package.part(&styles_name).ok().map(<[u8]>::to_vec);
    let table = StyleTable::parse(styles_bytes.as_deref())?;
    let styles = note_styles(&table, kind);
    // The `w:id` of a note's tracked insertion is above every `w:id` of the written body and of both notes parts, so that it is
    // unique in the document, as Word numbers its changes.
    let mut next = [doc_part.to_string(), part_name(package, doc_part, NoteKind::Footnote)?.0, part_name(package, doc_part, NoteKind::Endnote)?.0]
        .iter()
        .filter_map(|name| package.part(name).ok())
        .map(highest_id)
        .max()
        .unwrap_or(0)
        + 1;
    let markup: String = notes
        .iter()
        .map(|(run, text)| {
            let (_, id) = ids.get(run).ok_or_else(|| DltError::invalid(format!("{} reference {run} has no note id", kind.element())))?;
            let insertion = tracked.get(run).map(|date| {
                next += 1;
                (next - 1, date.as_str())
            });
            note_xml(kind, *id, text, &styles, insertion)
        })
        .collect::<DltResult<Vec<_>>>()?
        .concat();
    let (name, related) = part_name(package, doc_part, kind)?;
    let root = kind.root();
    let part = match package.part(&name).ok().filter(|_| related) {
        Some(bytes) => append_to_root(bytes, root, &markup)?,
        None => format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{}<w:{root} xmlns:w="{NS_W}" xmlns:r="{NS_R}">{}{markup}</w:{root}>"#, "\r\n", kind.separators()).into_bytes(),
    };
    package.set_part(&name, part)?;
    if !related {
        let mut rels = rels;
        let next = rels.iter().filter_map(|r| r.id.strip_prefix("rId")?.parse::<u32>().ok()).max().unwrap_or(0) + 1;
        let folder = doc_part.rsplit_once('/').map(|(folder, _)| format!("{folder}/")).unwrap_or_default();
        rels.push(Relationship { id: format!("rId{next}"), rel_type: kind.relationship().to_string(), target: name.strip_prefix(folder.as_str()).unwrap_or(&name).to_string(), external: false });
        package.set_part(&opc::rels_part_for(doc_part), opc::rels_to_xml(&rels))?;
        let mut content_types = ContentTypes::parse(package.part(CONTENT_TYPES_PART)?)?;
        content_types.set_override(&format!("/{name}"), kind.content_type());
        package.set_part(CONTENT_TYPES_PART, content_types.to_xml())?;
    }
    // A package without a styles part keeps none: its notes take Word's built-in note styles.
    if let Some(bytes) = styles_bytes.filter(|_| !styles.missing.is_empty()) {
        package.set_part(&styles_name, append_to_root(&bytes, "styles", &styles.missing.concat())?)?;
    }
    Ok(())
}
