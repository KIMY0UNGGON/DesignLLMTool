//! HWP numbering and bullets: the markers that a paragraph draws before its first line when its paragraph shape has a head
//! (`HeadType::Number`, `Outline` and `Bullet`). A number counts per numbering definition and level: a paragraph at level
//! `n` takes the next value of that level and restarts the deeper levels. The format string expands `^1`..`^9` and `^:`
//! (the number of that level), `^n` (the level path) and `^N` (the level path and a final period), as rhwp does.
//! Not drawn: picture bullets, and a number restarted by a new-number control (`NewNumber`).

use std::collections::BTreeMap;

use designllm_contracts::{DltError, DltResult, ErrorCode, Id, ParagraphList, TextListKind};
use designllm_flow::{hangul_lists, hangul_lists::DEFAULT_BULLET, ListMarker};
use rhwp::model::control::Control;
use rhwp::model::document::Document;
use rhwp::model::paragraph::Paragraph as RParagraph;
use rhwp::model::style::{Bullet, HeadType, NUMBERING_LEVELS, Numbering, NumberingHead, ParaShape};
use rhwp::renderer::{format_number, NumberFormat};
use serde::{Deserialize, Serialize};

use crate::project::char_style;

/// The marker of each headed paragraph among `paragraphs`: the flow id of the paragraph, its section index and the native
/// paragraph, in document order. A paragraph whose definition is missing draws no marker.
pub fn markers(doc: &Document, paragraphs: &[(Id, usize, &RParagraph)]) -> BTreeMap<Id, ListMarker> {
    let mut out = BTreeMap::new();
    let mut counters: BTreeMap<u16, [u32; NUMBERING_LEVELS]> = BTreeMap::new();
    for (id, section, p) in paragraphs {
        let Some(ps) = doc.doc_info.para_shapes.get(p.para_shape_id as usize) else { continue };
        let para_style = |doc: &Document| char_style(doc, p.char_shape_id_at(0).unwrap_or(0));
        match ps.head_type {
            HeadType::None => {}
            HeadType::Bullet => {
                // A paragraph shape without a bullet definition draws Hangul's default bullet, a black circle, in its font.
                let definition = (ps.numbering_id as usize).checked_sub(1).and_then(|i| doc.doc_info.bullets.get(i));
                let (ch, style) = match definition {
                    None => ('\u{25CF}', para_style(doc)),
                    // U+FFFF marks a picture bullet, which is not drawn as a character.
                    Some(bullet) if bullet.bullet_char == '\u{FFFF}' && bullet.image_bullet <= 0 => continue,
                    Some(bullet) => {
                        let ch = if bullet.image_bullet > 0 { '\u{25CF}' } else { bullet.bullet_char };
                        let style = if bullet.char_shape_id == u32::MAX { para_style(doc) } else { char_style(doc, bullet.char_shape_id) };
                        (ch, style)
                    }
                };
                out.insert(id.clone(), ListMarker { text: hangul_lists::bullet_text(ch).to_string(), style, line_font: None });
            }
            HeadType::Number | HeadType::Outline => {
                let outline_id = doc.sections.get(*section).map(|s| s.section_def.outline_numbering_id).unwrap_or(0);
                let numbering_id = if ps.head_type == HeadType::Outline && ps.numbering_id == 0 { outline_id } else { ps.numbering_id };
                let synthesized;
                let numbering = match (numbering_id as usize).checked_sub(1).and_then(|i| doc.doc_info.numberings.get(i)) {
                    Some(n) => n,
                    None if ps.head_type == HeadType::Outline => { synthesized = default_outline(); &synthesized }
                    None => continue,
                };
                let level = usize::from(ps.para_level).min(NUMBERING_LEVELS - 1);
                let c = counters.entry(numbering_id).or_insert([0; NUMBERING_LEVELS]);
                c[level] += 1;
                for deeper in c.iter_mut().skip(level + 1) { *deeper = 0; }
                let text = expand(&numbering.level_formats[level], c, numbering, level);
                let head_style = numbering.heads.get(level).map(|h| h.char_shape_id).unwrap_or(u32::MAX);
                let style = if head_style == u32::MAX { para_style(doc) } else { char_style(doc, head_style) };
                out.insert(id.clone(), ListMarker { text, style, line_font: None });
            }
        }
    }
    out
}

/// The numbering the outline draws when the file has no definition for it (rhwp's built-in outline): every level shows its
/// level path and a final period, counting from 1.
fn default_outline() -> Numbering {
    let mut n = Numbering::default();
    for f in n.level_formats.iter_mut() { *f = "^N".to_string(); }
    n.start_number = 1;
    n.level_start_numbers = [1; NUMBERING_LEVELS];
    n
}

/// The marker text of format `format` for the paragraph at `current` (0-based) with the level counters `counters`.
fn expand(format: &str, counters: &[u32; NUMBERING_LEVELS], numbering: &Numbering, current: usize) -> String {
    hangul_lists::expand(format, NUMBERING_LEVELS, current, |idx| {
        let counter = counters[idx];
        let start = numbering.level_start_numbers[idx];
        let num = if counter > 0 { start.saturating_sub(1) + counter } else { start };
        format_number(num as u16, NumberFormat::from_hwp_format(numbering.heads[idx].number_format))
    })
}

/// The list of the model that the head of a paragraph shape is. An outline is none: its number comes from the style.
pub fn model(doc: &Document, ps: &ParaShape) -> Option<ParagraphList> {
    let kind = match ps.head_type {
        HeadType::Number => TextListKind::Numbered,
        HeadType::Bullet => TextListKind::Bullet,
        HeadType::None | HeadType::Outline => return None,
    };
    let bullet = (kind == TextListKind::Bullet).then(|| usize::from(ps.numbering_id).checked_sub(1).and_then(|i| doc.doc_info.bullets.get(i))).flatten();
    let marker = bullet.filter(|b| b.image_bullet <= 0 && !matches!(b.bullet_char, DEFAULT_BULLET | '\u{FFFF}')).map(|b| b.bullet_char.to_string());
    Some(ParagraphList { kind, level: ps.para_level.min(9), marker })
}

/// The levels of the numbering that Hangul's 문단 번호 button makes: number format code and text.
const DEFAULT_LEVELS: [(u8, &str); NUMBERING_LEVELS] = [(0, "^1."), (8, "^2."), (0, "^3)"), (8, "^4)"), (0, "(^5)"), (8, "(^6)"), (1, "^7"), (10, "^8"), (0, ""), (0, "")];

/// A definition that a list edit adds to the document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Definition { Numbering, Bullet(char) }

impl Definition {
    /// Adds the definition and returns its id (from 1).
    pub fn add(&self, doc: &mut Document) -> DltResult<u16> {
        let info = &mut doc.doc_info;
        let count = match self {
            Definition::Numbering => { info.numberings.push(default_numbering()); info.numberings.len() }
            Definition::Bullet(ch) => {
                // As Hangul writes it: automatic hanging indent, half a character from the text, the paragraph's character shape.
                info.bullets.push(Bullet { attr: 1 << 3, text_distance: 50, char_shape_id: u32::MAX, bullet_char: *ch, check_bullet_char: '\u{2000}', ..Default::default() });
                info.bullets.len()
            }
        };
        info.raw_stream_dirty = true;
        u16::try_from(count).map_err(|_| DltError::unsupported("The HWP document has no room for another list"))
    }
}

fn default_numbering() -> Numbering {
    let mut n = Numbering { level_start_numbers: [1; NUMBERING_LEVELS], ..Default::default() };
    for (i, (format, text)) in DEFAULT_LEVELS.iter().enumerate() {
        n.heads[i] = NumberingHead { attr: 1 << 2 | 1 << 3 | u32::from(*format) << 5, text_distance: 50, char_shape_id: u32::MAX, number_format: *format, ..Default::default() };
        n.level_formats[i] = text.to_string();
    }
    n
}

/// The head of a paragraph shape: what a list edit sets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    /// The heading code of `view::ParaFmt`: 0 none, 1 outline, 2 number, 3 bullet.
    pub kind: u32,
    /// 0-based. A paragraph without a number keeps the level it had, as in Hangul.
    pub level: u8,
    /// The numbering or bullet, from 1.
    pub id: u16,
}

impl Head {
    pub fn of(ps: &ParaShape) -> Self {
        Head { kind: crate::view::heading_code(&ps.head_type), level: ps.para_level, id: ps.numbering_id }
    }

    /// rhwp's paragraph format properties.
    pub fn props(&self) -> serde_json::Value {
        let kind = match self.kind { 1 => "Outline", 2 => "Number", 3 => "Bullet", _ => "None" };
        serde_json::json!({"headType": kind, "paraLevel": self.level, "numberingId": self.id})
    }
}

/// Visits the paragraphs of the body and of table cells in document order, with their native path.
fn each_paragraph(paragraphs: &[RParagraph], path: &mut Vec<usize>, f: &mut impl FnMut(&[usize], &RParagraph)) {
    for (i, p) in paragraphs.iter().enumerate() {
        path.push(i);
        f(path, p);
        for (c, control) in p.controls.iter().enumerate() {
            let Control::Table(table) = control else { continue };
            for (k, cell) in table.cells.iter().enumerate() {
                path.extend([c, k]);
                each_paragraph(&cell.paragraphs, path, f);
                path.truncate(path.len() - 2);
            }
        }
        path.pop();
    }
}

/// The numbering a new number at `place` goes on in: that of the nearest numbered paragraph before it, else after it, as Hangul
/// does in a document with one numbering; with several this is not measured.
fn numbering_near(doc: &Document, place: &[usize]) -> Option<u16> {
    let (mut before, mut after) = (None, None);
    for (s, section) in doc.sections.iter().enumerate() {
        each_paragraph(&section.paragraphs, &mut vec![s], &mut |path, p| {
            let shape = doc.doc_info.para_shapes.get(usize::from(p.para_shape_id));
            let Some(ps) = shape.filter(|ps| ps.head_type == HeadType::Number && (1..=doc.doc_info.numberings.len()).contains(&usize::from(ps.numbering_id))) else { return };
            if path < place { before = Some(ps.numbering_id); } else { after = after.or(Some(ps.numbering_id)); }
        });
    }
    before.or(after)
}

/// The head that gives a paragraph with the shape `ps` at the native path `place` the list `wanted`, and the definition to add
/// for it.
pub fn head_for(doc: &Document, place: &[usize], ps: &ParaShape, wanted: &Option<ParagraphList>) -> DltResult<(Head, Option<Definition>)> {
    let Some(wanted) = wanted else { return Ok((Head { kind: 0, level: ps.para_level, id: 0 }, None)) };
    let now = model(doc, ps);
    let bullet = hangul_lists::checked_bullet("HWP", wanted, &now)?;
    let info = &doc.doc_info;
    let next = |count: usize| u16::try_from(count + 1).map_err(|_| DltError::unsupported("The HWP document has no room for another list"));
    let place_of = |found: Option<usize>, count: usize, new: Definition| match found { Some(i) => next(i).map(|id| (id, None)), None => next(count).map(|id| (id, Some(new))) };
    let same_kind = now.is_some_and(|now| now.kind == wanted.kind);
    let (kind, (id, add)) = match (wanted.kind, bullet) {
        (TextListKind::Bullet, Some(ch)) => (3, place_of(info.bullets.iter().position(|b| b.bullet_char == ch && b.image_bullet <= 0), info.bullets.len(), Definition::Bullet(ch))?),
        (TextListKind::Bullet, None) => (3, (ps.numbering_id, None)),
        (TextListKind::Numbered, _) if same_kind => (2, (ps.numbering_id, None)),
        (TextListKind::Numbered, _) => (2, match numbering_near(doc, place) {
            Some(id) => (id, None),
            None => {
                let default = default_numbering();
                let levels = |n: &Numbering| (0..7).map(|i| (n.heads[i].number_format, n.heads[i].char_shape_id, n.level_formats[i].clone(), n.level_start_numbers[i])).collect::<Vec<_>>();
                let outline = |i: usize| doc.sections.iter().any(|s| usize::from(s.section_def.outline_numbering_id) == i + 1);
                let found = info.numberings.iter().enumerate().position(|(i, n)| levels(n) == levels(&default) && !outline(i));
                place_of(found, info.numberings.len(), Definition::Numbering)?
            }
        }),
    };
    Ok((Head { kind, level: wanted.level, id }, add))
}

/// What Hangul's 한 수준 감소 (`step` 1) and 한 수준 증가 (-1) do to a paragraph.
pub enum Step { Head(Head), Style(usize), Nothing }

pub fn step(doc: &Document, ps: &ParaShape, step: i8) -> DltResult<Step> {
    let head = Head::of(ps);
    let outline = |level: u8| {
        let of = |id: u16| doc.doc_info.para_shapes.get(usize::from(id)).is_some_and(|s| s.head_type == HeadType::Outline && s.para_level == level);
        doc.doc_info.styles.iter().position(|s| s.style_type == 0 && of(s.para_shape_id)).map(Step::Style)
            .ok_or_else(|| DltError::unsupported(format!("the document has no paragraph style for outline level {}", level + 1)))
    };
    match (ps.head_type, step) {
        (_, step) if !matches!(step, 1 | -1) => Err(DltError::invalid("list_indent step must be 1 or -1")),
        (HeadType::Number, 1) if head.level >= hangul_lists::MAX_LEVEL => Err(DltError::unsupported(format!("a number below level {} is not supported for HWP", hangul_lists::MAX_LEVEL + 1))),
        (HeadType::Number, 1) => Ok(Step::Head(Head { level: head.level + 1, ..head })),
        (HeadType::Number, _) if head.level > 0 => Ok(Step::Head(Head { level: head.level - 1, ..head })),
        (HeadType::Outline, 1) => outline(head.level + 1),
        (HeadType::Outline, _) if head.level == 0 => Ok(Step::Style(0)),
        (HeadType::Outline, _) => outline(head.level - 1),
        (HeadType::None, 1) => outline(0),
        _ => Ok(Step::Nothing),
    }
}

/// The numbering or bullet of `head` must exist.
pub fn defined(doc: &Document, head: &Head) -> DltResult<()> {
    let count = match head.kind { 2 => doc.doc_info.numberings.len(), 3 => doc.doc_info.bullets.len(), _ => return Ok(()) };
    if (1..=count).contains(&usize::from(head.id)) { return Ok(()); }
    Err(DltError::new(ErrorCode::IntegrityError, "An HWP list edit refers to a missing numbering or bullet"))
}
