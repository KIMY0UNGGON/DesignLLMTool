//! Native records (small JSON per model node), canonical forms, and the flattened block list.
//!
//! A canonical form is a `serde_json::Value` built only from model content. Two blocks with equal
//! canonical forms produce identical WordprocessingML, so the writer can copy the original bytes.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{DltError, DltResult, FlowBlock, FlowDocument, Id, Paragraph, Section, Style, Table, TextListKind};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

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
    /// A section. `sect` is the path of its `w:sectPr` (body-level or inside a paragraph `w:pPr`).
    Section { sect: Option<Vec<usize>> },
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
        /// Tracked change of this run: an insertion, or a deletion whose removed text is kept here.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<Revision>,
    },
    /// A table. `path` is its original `w:tbl` path. `hidden` is true when the original table has
    /// vertically merged continuation cells, which are kept in the XML but not modelled.
    Table {
        path: Option<Vec<usize>>,
        #[serde(default)]
        hidden: bool,
    },
    /// A block-level picture. `path` is the original paragraph path.
    Image { path: Option<Vec<usize>> },
    /// A block kept byte-for-byte.
    Opaque { path: Vec<usize> },
}

pub type Records = BTreeMap<Id, Rec>;

/// Author of the tracked changes this engine writes (`w:author`).
pub const REVISION_AUTHOR: &str = "DesignLLMTool";

/// A tracked change, written as `w:ins` or `w:del` when the document tracks changes. `date` is the UTC time of the
/// edit (`w:date`). A deletion keeps its removed text in `text`; the run itself has no visible text in the model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Revision {
    Inserted { date: String },
    Deleted { date: String, text: String },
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
    json!([style.font_family, style.font_size, style.color, style.bold, style.italic, style.baseline, style.underline, style.strikethrough])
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
    json!({
        "k": "p",
        "st": p.style_ref,
        "f": format,
        "r": p.runs.iter().map(|r| json!({"t": r.text, "a": r.protected, "s": canon_style(&r.style)})).collect::<Vec<_>>(),
    })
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
        records.insert("p1".into(), Rec::Paragraph { path: Some(vec![0, 3]), direct: ["align".to_string()].into_iter().collect(), tail: vec![4], revision: None, list: None });
        records.insert("r1".into(), Rec::Run { origin: Some(2), atom: true, direct: BTreeSet::new(), rstyle: None, lead: vec![1], revision: None });
        let mappings = records_to_mappings(&records).unwrap();
        let back = records_from_mappings(&mappings).unwrap();
        assert_eq!(back, records);
    }

    #[test]
    fn an_untracked_record_keeps_its_stored_form() {
        let rec = Rec::Run { origin: None, atom: false, direct: BTreeSet::new(), rstyle: None, lead: Vec::new(), revision: None };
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
            lead: Vec::new(),
            revision: Some(Revision::Deleted { date: "2026-01-02T03:04:05Z".into(), text: "old".into() }),
        };
        let value = serde_json::to_value(&rec).unwrap();
        let back: Rec = serde_json::from_value(value).unwrap();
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
