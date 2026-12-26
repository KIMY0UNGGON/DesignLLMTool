//! Enter in an HWPX paragraph (record 412): `SplitParagraph` ends the paragraph at a grapheme and puts the text after it in a
//! new paragraph right after it.
//!
//! Hangul's rules (measured: `tests/hangul-oracle/paragraph_keys.py`): the new paragraph has the paragraph's shape and style,
//! but not its page break; the characters keep their character shapes; an empty paragraph made at the end takes the shape of
//! the character before the caret.
//!
//! A paragraph of a section's body or of a table cell is split. A tab, line break or inline object after the caret moves to
//! the new paragraph with its character shape, as the text does.
//!
//! Backspace at a paragraph's start and Delete at its end (`MergeParagraphs`) join it with the paragraph before or after it.
//! Hangul's rule (measured: `paragraph_keys.py --join`) is Word's: the joined paragraph has the first paragraph's shape, or
//! the second's when the first has no text; the characters keep their character shapes. A floating table or picture counts as text
//! here (measured: `tests/oracle/floating_edits.py`), and one that the second paragraph holds comes with its text. The paragraph
//! that does not keep its shape goes. Next paragraphs of a section's body or of one table cell are joined; the second one's tabs, line breaks and
//! inline objects move to the first with its text, written as the file had them.

use std::collections::HashSet;

use designllm_contracts::{DltResult, FlowBlock, FlowDocument, TextRun};
use designllm_flow::LogicalParagraph;

use crate::diag;

/// The blocks that hold paragraph `id`, a section's body or a table cell's at any depth, and its index in them.
fn holder<'a>(blocks: &'a [FlowBlock], id: &str) -> Option<(&'a [FlowBlock], usize)> {
    if let Some(i) = blocks.iter().position(|block| matches!(block, FlowBlock::Paragraph(p) if p.id == id)) {
        return Some((blocks, i));
    }
    blocks.iter().find_map(|block| match block {
        FlowBlock::Table(table) => table.rows.iter().flatten().find_map(|cell| holder(&cell.blocks, id)),
        _ => None,
    })
}

fn holder_mut<'a>(blocks: &'a mut Vec<FlowBlock>, id: &str) -> Option<(&'a mut Vec<FlowBlock>, usize)> {
    if let Some(i) = blocks.iter().position(|block| matches!(block, FlowBlock::Paragraph(p) if p.id == id)) {
        return Some((blocks, i));
    }
    for block in blocks.iter_mut() {
        if let FlowBlock::Table(table) = block {
            for cell in table.rows.iter_mut().flatten() {
                if let Some(found) = holder_mut(&mut cell.blocks, id) {
                    return Some(found);
                }
            }
        }
    }
    None
}

/// Refuses a split the writer cannot write.
pub(crate) fn check(doc: &FlowDocument, paragraph_id: &str, offset: u32) -> DltResult<()> {
    let Some((blocks, i)) = doc.sections.iter().find_map(|section| holder(&section.blocks, paragraph_id)) else {
        return Err(designllm_contracts::DltError::new(designllm_contracts::ErrorCode::NotFound, format!("paragraph {paragraph_id} not found")));
    };
    let FlowBlock::Paragraph(p) = &blocks[i] else { unreachable!() };
    if offset > LogicalParagraph::new(p).len() {
        return Err(diag::unsupported(format!("offset {offset} is past the end of paragraph {paragraph_id}")));
    }
    Ok(())
}

/// Splits paragraph `paragraph_id` at grapheme `offset`; the text after it goes to the new paragraph `new_id`.
pub(crate) fn split(doc: &mut FlowDocument, paragraph_id: &str, offset: u32, new_id: &str, changed: &mut Vec<String>, lines: &mut crate::ops::NativeLines) -> DltResult<()> {
    check(doc, paragraph_id, offset)?;
    let (blocks, i) = doc.sections.iter_mut().find_map(|section| holder_mut(&mut section.blocks, paragraph_id)).expect("checked");
    let FlowBlock::Paragraph(p) = &mut blocks[i] else { unreachable!() };
    let logical = LogicalParagraph::new(p);
    let (run, byte) = match logical.graphemes.get(offset as usize).and_then(|g| g.pieces.first()) {
        Some(piece) => (piece.run, piece.bytes.start),
        None => (p.runs.len(), 0),
    };
    let mut tail: Vec<TextRun> = p.runs.split_off(run);
    if byte > 0 {
        let mut moved = tail[0].clone();
        moved.id = designllm_contracts::new_id();
        if let Some(edit) = lines.chars.get(&tail[0].id).copied() { lines.chars.insert(moved.id.clone(), edit); }
        moved.text = tail[0].text[byte..].to_owned();
        tail[0].text.truncate(byte);
        p.runs.push(tail.remove(0));
        tail.insert(0, moved);
    }
    tail.retain(|run| run.protected || !run.text.is_empty());
    if tail.is_empty() {
        // An empty paragraph takes the shape of the character before the caret.
        let mut empty = TextRun::new(designllm_contracts::new_id(), String::new());
        if let Some(last) = p.runs.last() {
            empty.style = last.style.clone();
            if let Some(edit) = lines.chars.get(&last.id).copied() { lines.chars.insert(empty.id.clone(), edit); }
        }
        tail.push(empty);
    }
    let mut new = p.clone();
    new.id = new_id.to_owned();
    new.runs = tail;
    new.format.page_break_before = false;
    changed.extend([paragraph_id.to_owned(), new_id.to_owned()]);
    blocks.insert(i + 1, FlowBlock::Paragraph(new));
    Ok(())
}

/// The index of the first block after block `i` that is not a floating object.
fn following(blocks: &[FlowBlock], i: usize, floats: &HashSet<&str>) -> usize {
    let floating = |block: &&FlowBlock| match block {
        FlowBlock::Table(t) => floats.contains(t.id.as_str()),
        FlowBlock::Image(n) => floats.contains(n.id.as_str()),
        _ => false,
    };
    i + 1 + blocks[i + 1..].iter().take_while(floating).count()
}

/// Refuses a join the writer cannot write. Returns the paragraph that keeps its shape and the one that goes.
/// The floating objects (`floats`) between the two stand in the first one's text.
pub(crate) fn check_merge(doc: &FlowDocument, paragraph_id: &str, next_id: &str, floats: &HashSet<&str>) -> DltResult<(String, String)> {
    let not_next = || diag::unsupported(format!("paragraph {next_id} does not follow paragraph {paragraph_id} in a section's body or a table cell: HWPX joins only next paragraphs"));
    let (blocks, i) = doc.sections.iter().find_map(|section| holder(&section.blocks, paragraph_id)).ok_or_else(not_next)?;
    let (FlowBlock::Paragraph(first), Some(FlowBlock::Paragraph(second))) = (&blocks[i], blocks.get(following(blocks, i, floats))) else {
        return Err(not_next());
    };
    if second.id != next_id {
        return Err(not_next());
    }
    let holds_object = following(blocks, i, floats) > i + 1;
    if LogicalParagraph::new(first).is_empty() && !holds_object {
        return Ok((next_id.to_owned(), paragraph_id.to_owned()));
    }
    Ok((paragraph_id.to_owned(), next_id.to_owned()))
}

/// Joins paragraph `paragraph_id` with `next_id`, the paragraph right after it. The one that goes is put in `removed`.
pub(crate) fn merge(doc: &mut FlowDocument, paragraph_id: &str, next_id: &str, floats: &HashSet<&str>, changed: &mut Vec<String>, removed: &mut HashSet<String>) -> DltResult<()> {
    let (kept, gone) = check_merge(doc, paragraph_id, next_id, floats)?;
    let (blocks, i) = doc.sections.iter_mut().find_map(|section| holder_mut(&mut section.blocks, paragraph_id)).expect("checked");
    let FlowBlock::Paragraph(second) = blocks.remove(following(blocks, i, floats)) else { unreachable!() };
    if kept == paragraph_id {
        let FlowBlock::Paragraph(first) = &mut blocks[i] else { unreachable!() };
        first.runs.extend(second.runs.into_iter().filter(|run| run.protected || !run.text.is_empty()));
    } else {
        // The first paragraph has no text: the second one stays as it is.
        blocks[i] = FlowBlock::Paragraph(second);
    }
    changed.extend([kept, gone.clone()]);
    removed.insert(gone);
    Ok(())
}
