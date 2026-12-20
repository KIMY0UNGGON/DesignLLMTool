//! HWP numbering and bullets: the markers that a paragraph draws before its first line when its paragraph shape has a head
//! (`HeadType::Number`, `Outline` and `Bullet`). A number counts per numbering definition and level: a paragraph at level
//! `n` takes the next value of that level and restarts the deeper levels. The format string expands `^1`..`^9` and `^:`
//! (the number of that level), `^n` (the level path) and `^N` (the level path and a final period), as rhwp does.
//! Not drawn: picture bullets, and a number restarted by a new-number control (`NewNumber`); a paragraph in a table cell.

use std::collections::BTreeMap;

use designllm_contracts::Id;
use designllm_flow::ListMarker;
use rhwp::model::document::Document;
use rhwp::model::paragraph::Paragraph as RParagraph;
use rhwp::model::style::{HeadType, NUMBERING_LEVELS, Numbering};
use rhwp::renderer::{format_number, NumberFormat};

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
                        let ch = match ch {
                            '\u{F000}'..='\u{F0FF}' => '\u{2022}',
                            '\u{00AD}' => '-',
                            other => other,
                        };
                        let style = if bullet.char_shape_id == u32::MAX { para_style(doc) } else { char_style(doc, bullet.char_shape_id) };
                        (ch, style)
                    }
                };
                out.insert(id.clone(), ListMarker { text: ch.to_string(), style, line_font: None });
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
    let format_level = |idx: usize| -> String {
        let counter = counters[idx];
        let start = numbering.level_start_numbers[idx];
        let num = if counter > 0 { start.saturating_sub(1) + counter } else { start };
        format_number(num as u16, NumberFormat::from_hwp_format(numbering.heads[idx].number_format))
    };
    let mut result = String::new();
    let mut chars = format.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '^' {
            match chars.peek().copied() {
                Some(d @ '0'..=':') => {
                    chars.next();
                    let level = (d as u8 - b'0') as usize;
                    if (1..=NUMBERING_LEVELS).contains(&level) { result.push_str(&format_level(level - 1)); }
                    continue;
                }
                Some(code @ ('n' | 'N')) => {
                    chars.next();
                    for idx in 0..=current.min(NUMBERING_LEVELS - 1) {
                        if idx > 0 { result.push('.'); }
                        result.push_str(&format_level(idx));
                    }
                    if code == 'N' { result.push('.'); }
                    continue;
                }
                _ => {}
            }
        }
        result.push(ch);
    }
    result
}

