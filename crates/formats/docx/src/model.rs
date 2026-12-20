//! Native records (small JSON per model node), canonical forms, and the flattened block list.
//!
//! A canonical form is a `serde_json::Value` built only from model content. Two blocks with equal
//! canonical forms produce identical WordprocessingML, so the writer can copy the original bytes.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{DltError, DltResult, FlowBlock, FlowDocument, Id, Paragraph, Section, Style, Table, TextListKind};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::styles::TableLook;

/// The list of a paragraph: its `w:numId`, and for a list that DesignLLMTool created, its abstract list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListRef {
    pub num_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<CreatedList>,
    /// The indents the list level gives where the paragraph sets none (kept so a style change resolves them as the
    /// file does).
    #[serde(default, skip_serializing_if = "LevelIndents::is_empty")]
    pub indents: LevelIndents,
}

/// Indents (EMU) that a list level gives a paragraph: left, right and first line. `None` is not set by the level.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LevelIndents {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indent: Option<i64>,
}

impl LevelIndents {
    pub fn is_empty(&self) -> bool {
        self.left.is_none() && self.right.is_none() && self.indent.is_none()
    }
}

/// A list definition that DesignLLMTool writes into `numbering.xml`: its abstract list and its kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedList {
    pub abstract_id: u32,
    pub kind: TextListKind,
    /// The marker the definition writes, as `ParagraphList::marker` keeps it (`None` for the engine default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker: Option<String>,
    /// Word's 다단계 목록 gallery entry (1 to 4) whose levels the definition writes instead (`list_templates`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<u8>,
}

/// The lists that DesignLLMTool created, each once, by `w:num` id.
pub fn created_lists(records: &Records) -> Vec<(u32, CreatedList)> {
    let mut out: BTreeMap<u32, CreatedList> = BTreeMap::new();
    for rec in records.values() {
        if let Rec::Paragraph { list: Some(ListRef { num_id, created: Some(created), .. }), .. } = rec {
            out.entry(*num_id).or_insert_with(|| created.clone());
        }
    }
    out.into_iter().collect()
}

/// Native record of one model node. Stored in `NativeSource.mappings` under the node id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Rec {
    /// A section. `sect` is the path of its `w:sectPr` (body-level or inside a paragraph `w:pPr`). A section that a section
    /// break made (`insert_section_break`) has none; `like` is then the `w:sectPr` it copies, less its header and footer
    /// references (the new section shows the headers of the section before it, as Word's "Link to Previous").
    Section {
        sect: Option<Vec<usize>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        like: Option<Vec<usize>>,
    },
    /// A paragraph. `path` is its original element path (`None` for new paragraphs). `tail` lists the
    /// original child indices of zero-width markers that follow the last run.
    Paragraph {
        path: Option<Vec<usize>>,
        direct: BTreeSet<String>,
        #[serde(default)]
        tail: Vec<usize>,
        /// Tracked insertion of a new paragraph: its paragraph mark is written as `w:ins`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<Revision>,
        /// The list of the paragraph (`w:numPr`), when it has one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        list: Option<ListRef>,
        /// A later part of the original paragraph at this path, made by Enter (393): its runs and markers index that element's
        /// children, and its properties and mark are that element's. `path` is then `None`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        split_from: Option<Vec<usize>>,
        /// The paragraph's mark is a new one that Enter made, though its properties come from an original element: the tracked
        /// change of that element's mark is not written for it (393).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fresh_mark: bool,
        /// A join with track changes on gave the paragraph the properties of the paragraph before it (394): the date of that
        /// change. Its element's own `w:pPr` is written as the `w:pPrChange`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format_change: Option<String>,
        /// Word's own fields (`w:fldChar`) whose begin and end are both direct children of the original element (410b): the
        /// keys treat each one as Word does, by these child indices.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fields: Vec<FieldSpan>,
        /// Child indices of field characters and field codes that an edit deleted with their field (410b): the save does not
        /// write them back.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        deleted: Vec<usize>,
        /// The children of a field, by child index from its begin to its end, that a tracked deletion took with the whole field
        /// (414b), with the date of that deletion: the save writes its field characters, code, markers and empty runs inside its
        /// `w:del`, `w:instrText` as `w:delInstrText`, as Word does (`tests/word-oracle/tracked_object_delete.py`). Its result
        /// runs carry their own deletion.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tracked_deleted: Vec<(usize, String)>,
        /// The child indices of the paragraph's `w:bookmarkStart` and `w:bookmarkEnd` markers. Text typed where markers stand
        /// goes after them, as Word types it (419, `tests/word-oracle/empty_bookmark_typing.py`).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bookmarks: Vec<usize>,
    },
    /// A run or a protected inline atom. `origin` is the child index inside the original paragraph.
    /// `lead` lists the original child indices of zero-width markers written before this run.
    Run {
        origin: Option<usize>,
        atom: bool,
        direct: BTreeSet<String>,
        rstyle: Option<String>,
        #[serde(default)]
        lead: Vec<usize>,
        /// The comment range starts (`w:commentRangeStart`) and ends (`w:commentRangeEnd`) among `lead`, by child index. A
        /// text edit at a range edge places its new text by these (183, cmt/notrack/start, end, whole).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        range_starts: Vec<usize>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        range_ends: Vec<usize>,
        /// Tracked change of this run: an insertion, or a deletion whose removed text is kept here.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<Revision>,
        /// A numbered footnote reference: one of the file, or one `insert_footnote` made, with its note's text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<Footnote>,
        /// A run of a link: the index of its `w:r` among the runs of the `w:hyperlink` at `origin` (353). The save writes it inside
        /// that element, whose start tag it keeps.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<usize>,
        /// The original element whose child `origin` is, when it is not the paragraph's own: a run copied from another
        /// paragraph (395).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<Vec<usize>>,
    },
    /// A table. `path` is its original `w:tbl` path. `hidden` is true when the original table has
    /// vertically merged continuation cells, which are kept in the XML but not modelled. `look` is the table style
    /// and conditional-format switches the cell paragraphs take their table style formatting from.
    Table {
        path: Option<Vec<usize>>,
        #[serde(default)]
        hidden: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        look: Option<TableLook>,
    },
    /// A block-level picture. `path` is the original paragraph path.
    Image { path: Option<Vec<usize>> },
    /// A block kept byte-for-byte.
    Opaque { path: Vec<usize> },
    /// A cut kept for its paste (411): copies of the cut runs, with their records pointing at the original children they were
    /// read from (`from`), stored under a `clip:` id (`copy_text::CLIP_PREFIX`). Not a node of the document: the save writes
    /// nothing of it, and the public view of the artifact has no records.
    Clip { runs: Vec<ClipRun> },
}

pub type Records = BTreeMap<Id, Rec>;

/// One run of a cut kept for its paste (`Rec::Clip`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClipRun {
    pub text: String,
    pub style: Style,
    #[serde(default)]
    pub protected: bool,
    pub record: Rec,
}

/// A field of a paragraph by the child indices of its `w:r` with `fldChar` `begin`, `separate` (none for a field with no
/// result) and `end`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSpan {
    pub begin: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separate: Option<usize>,
    pub end: usize,
}

/// The original element whose child run `run_id` of paragraph `paragraph_id` is: the run's own (`from`, a copy, 395), else the
/// paragraph's ([`element_path`]).
pub fn run_element<'a>(records: &'a Records, paragraph_id: &str, run_id: &str) -> Option<&'a Vec<usize>> {
    match records.get(run_id) {
        Some(Rec::Run { from: Some(from), .. }) => Some(from),
        _ => element_path(records.get(paragraph_id)),
    }
}

/// The original child that run `run_id` was read from: child `origin` of the run's own element (`from`, a copy, 395), else of
/// its paragraph's, whose children are `kids`. `root` is the original document's root.
pub fn run_child<'a, 'i>(root: roxmltree::Node<'a, 'i>, kids: &[roxmltree::Node<'a, 'i>], records: &Records, run_id: &str) -> Option<roxmltree::Node<'a, 'i>> {
    match records.get(run_id) {
        Some(Rec::Run { origin: Some(index), from: Some(from), .. }) => {
            crate::tree::node_at(root, from).and_then(|element| crate::tree::elements(element).get(*index).copied())
        }
        Some(Rec::Run { origin: Some(index), .. }) => kids.get(*index).copied(),
        _ => None,
    }
}

/// The original element whose children the runs of a paragraph record index: its own (`path`), or the one it was split from.
pub fn element_path(rec: Option<&Rec>) -> Option<&Vec<usize>> {
    match rec {
        Some(Rec::Paragraph { path: Some(path), .. }) | Some(Rec::Paragraph { split_from: Some(path), .. }) => Some(path),
        _ => None,
    }
}

/// The footnote or endnote a reference run opens. Footnotes are numbered 1, 2, ... and endnotes i, ii, ... in document order
/// (`ops::renumber_notes`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Footnote {
    /// A footnote reference of the file: its run and its note keep their bytes.
    Kept,
    /// A footnote reference `insert_footnote` made: the save writes its run and a note of `text` (`footnote.rs`).
    New { text: String },
    /// An endnote reference of the file: its run and its note keep their bytes.
    EndnoteKept,
    /// An endnote reference `insert_endnote` made: the save writes its run and a note of `text` (`footnote.rs`).
    EndnoteNew { text: String },
}

impl Footnote {
    /// The kind of note the reference opens.
    pub(crate) fn kind(&self) -> crate::footnote::NoteKind {
        match self {
            Self::Kept | Self::New { .. } => crate::footnote::NoteKind::Footnote,
            Self::EndnoteKept | Self::EndnoteNew { .. } => crate::footnote::NoteKind::Endnote,
        }
    }

    /// The text of a note this engine made, which the save writes.
    pub(crate) fn new_text(&self) -> Option<&str> {
        match self {
            Self::New { text } | Self::EndnoteNew { text } => Some(text),
            Self::Kept | Self::EndnoteKept => None,
        }
    }
}

/// Author of the tracked changes this engine writes (`w:author`).
pub const REVISION_AUTHOR: &str = "DesignLLMTool";

/// The `w:ins` element a run was parsed from (S4, 184). `child` is the index of the run among the `w:r` elements of the
/// insertion, in document order, counting the runs inside its `w:del` children too.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    /// The `w:id` of the insertion, when the file has one. It is kept on save while the insertion's first group keeps it.
    pub id: Option<String>,
    /// The `w:author` and `w:date` of the insertion. Another author's insertion keeps them on save.
    pub author: String,
    pub date: String,
    pub child: usize,
}

/// A tracked change, written as `w:ins` or `w:del` when the document tracks changes. `date` is the UTC time of the
/// edit (`w:date`). A deletion keeps its removed text in `text`; the run itself has no visible text in the model.
///
/// `Inserted` names its author. A run parsed from a `w:ins` keeps that element as `source`. `Deleted` is always a
/// deletion by this engine; `within` is the insertion that holds it when the removed text was inserted by another author
/// (Word writes that deletion inside the insertion, 184 R5). `id` is the `w:id` of a deletion read from the file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Revision {
    Inserted {
        date: String,
        author: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<Source>,
    },
    Deleted {
        date: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within: Option<Source>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
}

impl Revision {
    /// The insertion that holds this run, when the run was inserted by another author (or by this engine's own author
    /// in the file). `None` for text this engine inserted in the current session.
    pub fn source(&self) -> Option<&Source> {
        match self {
            Revision::Inserted { source, .. } => source.as_ref(),
            Revision::Deleted { within, .. } => within.as_ref(),
        }
    }

    /// Whether the insertion is by another author than this engine (`w:author` differs from `REVISION_AUTHOR`).
    pub fn is_other_insertion(&self) -> bool {
        matches!(self, Revision::Inserted { author, .. } if author != REVISION_AUTHOR)
    }
}

/// The current UTC time in ISO 8601 form (`YYYY-MM-DDTHH:MM:SSZ`), the form `w:date` takes.
pub fn now_utc() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    let rest = secs % 86_400;
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// Civil (proleptic Gregorian) date of a day count since 1970-01-01 (H. Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month: i64 = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month as u32, day)
}

pub fn records_to_mappings(records: &Records) -> DltResult<BTreeMap<Id, Value>> {
    records
        .iter()
        .map(|(id, rec)| Ok((id.clone(), serde_json::to_value(rec).map_err(|e| DltError::invalid(e.to_string()))?)))
        .collect()
}

pub fn records_from_mappings(mappings: &BTreeMap<Id, Value>) -> DltResult<Records> {
    mappings
        .iter()
        .map(|(id, value)| {
            let rec: Rec = serde_json::from_value(value.clone())
                .map_err(|e| DltError::new(designllm_contracts::ErrorCode::IntegrityError, format!("native record {id}: {e}")))?;
            Ok((id.clone(), rec))
        })
        .collect()
}

/// Canonical form of a run's visible content and modelled style.
fn canon_style(style: &Style) -> Value {
    let mut form = json!([style.font_family, style.font_size, style.color, style.bold, style.italic, style.baseline, style.underline, style.strikethrough]);
    // The text highlight (`fill`) is listed only when it is set, so the form of runs without one does not change.
    if style.fill != Style::default().fill {
        if let Value::Array(items) = &mut form {
            items.push(json!(style.fill));
        }
    }
    // The East Asian face (`w:eastAsia`, 글꼴 상자의 한글 글꼴) is listed when there is one; without it a change of that face
    // alone left the paragraph equal to the file's and the writer kept the original (record 369).
    if let (Some(face), Value::Array(items)) = (&style.east_asia_family, &mut form) {
        items.push(json!({"ea": face}));
    }
    form
}

pub fn canon_paragraph(p: &Paragraph) -> Value {
    let f = &p.format;
    // The percentage of an automatic multiple decides the spacing and is what the file holds. The pitch that goes with it is
    // derived: from the natural line height when the document is opened, from the font size after an edit. So the pitch is
    // compared only for a paragraph without a percentage.
    let pitch = if f.line_spacing_percent.is_some() { Value::Null } else { json!(f.line_spacing) };
    let mut format = json!([f.align, f.space_before, f.space_after, pitch, f.indent, f.page_break_before]);
    // The percentage is listed only when it is set, so the form of paragraphs without one does not change.
    if let (Some(percent), Value::Array(items)) = (f.line_spacing_percent, &mut format) {
        items.push(json!(percent));
    }
    let mut canon = json!({
        "k": "p",
        "st": p.style_ref,
        "f": format,
        "r": p.runs.iter().map(|r| json!({"t": r.text, "a": r.protected, "s": canon_style(&r.style)})).collect::<Vec<_>>(),
    });
    // The list level is part of the form, so a level change is a change of the paragraph. The kind and the marker are not:
    // a level change keeps the kind and marker the request carried, which need not be the file's for the new level, and
    // `verify` compares this form with the saved file. The list reference (`w:numId`) lives in the native record, so
    // `write.rs` compares it (`list_refs`).
    if let Some(list) = &p.format.list {
        canon["lv"] = json!(list.level);
    }
    // The left and right indents and an at-least pitch (`w:lineRule="atLeast"`; an exact pitch is read as no rule) are part
    // of the form, listed when set so the form of other paragraphs does not change. Without them an edit of one of them alone
    // left the paragraph equal to the file's and the writer kept the original (records 368, 369).
    if f.left_indent != 0 || f.right_indent != 0 {
        canon["ind"] = json!([f.left_indent, f.right_indent]);
    }
    if f.line_spacing_percent.is_none() && f.line_spacing > 0 && f.line_rule == Some(designllm_contracts::LineRule::AtLeast) {
        canon["al"] = json!(true);
    }
    canon
}

/// Shallow canonical form: a table lists how many blocks each cell holds, not their content.
pub fn canon_block(block: &FlowBlock, deep: bool) -> Value {
    match block {
        FlowBlock::Paragraph(p) => canon_paragraph(p),
        FlowBlock::Table(t) => canon_table(t, deep),
        FlowBlock::Image(n) => {
            let (sha, mime, bytes) = match &n.asset {
                Some(a) => (a.sha256.clone(), a.mime.clone(), a.bytes),
                None => (String::new(), String::new(), 0),
            };
            json!({"k": "i", "sha": sha, "mime": mime, "n": bytes, "w": n.bounds.width, "h": n.bounds.height})
        }
        FlowBlock::Opaque { label, .. } => json!({"k": "o", "label": label}),
    }
}

/// SHA-256 and MIME type of the picture in a canonical image block; `None` for any other block.
pub fn picture_asset(canon: &Value) -> Option<(&str, &str)> {
    if canon.get("k").and_then(Value::as_str) != Some("i") {
        return None;
    }
    Some((canon.get("sha")?.as_str()?, canon.get("mime")?.as_str()?))
}

fn canon_table(t: &Table, deep: bool) -> Value {
    let rows: Vec<Value> = t
        .rows
        .iter()
        .map(|row| {
            Value::Array(
                row.iter()
                    .map(|cell| {
                        if deep {
                            json!({
                                "cs": cell.column_span,
                                "rs": cell.row_span,
                                "b": cell.blocks.iter().map(|b| canon_block(b, true)).collect::<Vec<_>>(),
                            })
                        } else {
                            json!({"cs": cell.column_span, "rs": cell.row_span, "nb": cell.blocks.len()})
                        }
                    })
                    .collect(),
            )
        })
        .collect();
    json!({"k": "t", "g": t.column_widths, "rows": rows})
}

pub fn canon_section(section: &Section) -> Value {
    let s = &section.setup;
    json!({
        "k": "s",
        "size": [s.size.width, s.size.height],
        "m": [s.margin_left, s.margin_top, s.margin_right, s.margin_bottom],
        "c": [s.columns.count, s.columns.spacing, s.columns.equal_width, &s.columns.widths, &s.columns.spacings, s.columns.separator],
        "b": s.section_break,
    })
}

pub fn block_id(block: &FlowBlock) -> Option<&Id> {
    match block {
        FlowBlock::Paragraph(p) => Some(&p.id),
        FlowBlock::Table(t) => Some(&t.id),
        FlowBlock::Image(n) => Some(&n.id),
        FlowBlock::Opaque { id, .. } => Some(id),
    }
}

/// One entry of the flattened document: sections and blocks (including nested cell blocks) in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Flat {
    pub id: Option<Id>,
    pub canon: Value,
}

pub fn flatten(document: &FlowDocument) -> Vec<Flat> {
    let mut out = Vec::new();
    for section in &document.sections {
        out.push(Flat { id: None, canon: canon_section(section) });
        for block in &section.blocks {
            push_block(block, &mut out);
        }
    }
    out
}

fn push_block(block: &FlowBlock, out: &mut Vec<Flat>) {
    out.push(Flat { id: block_id(block).cloned(), canon: canon_block(block, false) });
    if let FlowBlock::Table(table) = block {
        for row in &table.rows {
            for cell in row {
                for child in &cell.blocks {
                    push_block(child, out);
                }
            }
        }
    }
}

/// Every block id in the document (sections excluded), checking uniqueness of all ids.
pub fn collect_ids(document: &FlowDocument) -> DltResult<BTreeSet<Id>> {
    let mut ids = BTreeSet::new();
    let mut add = |id: &Id| -> DltResult<()> {
        if id.is_empty() || !ids.insert(id.clone()) {
            return Err(DltError::invalid(format!("duplicate or empty node id {id:?}")));
        }
        Ok(())
    };
    fn walk(block: &FlowBlock, add: &mut dyn FnMut(&Id) -> DltResult<()>) -> DltResult<()> {
        match block {
            FlowBlock::Paragraph(p) => {
                add(&p.id)?;
                for run in &p.runs {
                    add(&run.id)?;
                }
            }
            FlowBlock::Table(t) => {
                add(&t.id)?;
                for row in &t.rows {
                    for cell in row {
                        add(&cell.id)?;
                        for child in &cell.blocks {
                            walk(child, add)?;
                        }
                    }
                }
            }
            FlowBlock::Image(n) => add(&n.id)?,
            FlowBlock::Opaque { id, .. } => add(id)?,
        }
        Ok(())
    }
    for section in &document.sections {
        add(&section.id)?;
        for block in &section.blocks {
            walk(block, &mut add)?;
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip_through_mapping_values() {
        let mut records = Records::new();
        records.insert("p1".into(), Rec::Paragraph { path: Some(vec![0, 3]), direct: ["align".to_string()].into_iter().collect(), tail: vec![4], revision: None, list: None, split_from: None, fresh_mark: false, format_change: None, fields: Vec::new(), deleted: Vec::new(), tracked_deleted: Vec::new(), bookmarks: Vec::new() });
        records.insert("r1".into(), Rec::Run { origin: Some(2), atom: true, direct: BTreeSet::new(), rstyle: None, lead: vec![1], range_starts: Vec::new(), range_ends: Vec::new(), revision: None, note: None, link: None, from: None });
        let mappings = records_to_mappings(&records).unwrap();
        let back = records_from_mappings(&mappings).unwrap();
        assert_eq!(back, records);
    }

    #[test]
    fn an_untracked_record_keeps_its_stored_form() {
        let rec = Rec::Run { origin: None, atom: false, direct: BTreeSet::new(), rstyle: None, lead: Vec::new(), range_starts: Vec::new(), range_ends: Vec::new(), revision: None, note: None, link: None, from: None };
        let value = serde_json::to_value(&rec).unwrap();
        assert!(value.get("revision").is_none(), "{value}");
    }

    #[test]
    fn a_deletion_keeps_its_text_through_the_mapping() {
        let rec = Rec::Run {
            origin: Some(1),
            atom: false,
            direct: BTreeSet::new(),
            rstyle: None,
            lead: Vec::new(), range_starts: Vec::new(), range_ends: Vec::new(),
            revision: Some(Revision::Deleted { date: "2026-01-02T03:04:05Z".into(), text: "old".into(), within: None, id: None }), note: None, link: None, from: None,
        };
        let value = serde_json::to_value(&rec).unwrap();
        let back: Rec = serde_json::from_value(value).unwrap();
        assert_eq!(back, rec);
    }

    #[test]
    fn a_run_of_another_authors_insertion_keeps_its_source_through_the_mapping() {
        let source = Source { id: Some("11".into()), author: "Rev".into(), date: "2026-01-01T00:00:00Z".into(), child: 0 };
        let rec = Rec::Run {
            origin: Some(1),
            atom: false,
            direct: BTreeSet::new(),
            rstyle: None,
            lead: Vec::new(),
            range_starts: Vec::new(),
            range_ends: Vec::new(),
            revision: Some(Revision::Deleted { date: "2026-01-02T03:04:05Z".into(), text: "one".into(), within: Some(source), id: None }), note: None, link: None, from: None,
        };
        let back: Rec = serde_json::from_value(serde_json::to_value(&rec).unwrap()).unwrap();
        assert_eq!(back, rec);
    }

    #[test]
    fn civil_dates_follow_the_day_count() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
    }

    #[test]
    fn the_current_time_is_iso_8601_utc() {
        let text = now_utc();
        let bytes = text.as_bytes();
        assert_eq!(bytes.len(), 20, "{text}");
        assert_eq!(bytes[4], b'-');
        assert_eq!(bytes[10], b'T');
        assert_eq!(bytes[19], b'Z');
        assert!(text.starts_with("20"), "{text}");
    }
}
