//! Where the hidden items of a paragraph (`section::PHidden`: footnotes, fields, bookmarks and other markup the text does not
//! show) stand in its text after edits (bugs/hangul-footnote-position-shift.md).
//!
//! An item stands before the grapheme `at` of its paragraph's logical text. A change moves the places with the text
//! ([`Tracker`]), and `ops::NativeLines::hidden` keeps the places that a change touched until the save. Text put in at an
//! item goes after it, and an item inside replaced text stays after as many characters of the new text.
use std::collections::{BTreeMap, HashMap};

use designllm_contracts::{FlowBlock, FlowDocument, Operation, Paragraph};
use designllm_flow::LogicalParagraph;
use unicode_segmentation::UnicodeSegmentation;

use crate::section::{flow_run_id, PBlock, PHidden, PPara, PSection};

/// The places a change touched, by item (`node_id` of its anchor): the paragraph and the graphemes before the item in it. An
/// item that a change removed (a floating table or picture, record 488) has no paragraph: its paragraph is empty ([`gone`]).
pub type Places = BTreeMap<String, (String, u32)>;

/// Whether a change removed the item `id`.
pub(crate) fn gone(places: &Places, id: &str) -> bool {
    places.get(id).is_some_and(|(paragraph, _)| paragraph.is_empty())
}

/// A hidden item of the paragraph `owner` of the file, which stands before grapheme `at` of a paragraph of the document.
#[derive(Clone, Copy)]
pub(crate) struct Placed<'a> {
    pub item: &'a PHidden,
    pub owner: &'a PPara,
    pub at: u32,
}

/// The hidden items of a paragraph of the file, in its order.
pub(crate) fn items(p: &PPara) -> impl Iterator<Item = &PHidden> {
    p.hidden_start.iter().chain(p.atoms.iter().flat_map(|atom| &atom.hidden_after))
}

/// The id of an item of the section part `part`.
pub(crate) fn item_id(part: &str, item: &PHidden) -> String {
    crate::section::node_id(part, &item.key)
}

/// The paragraphs of `blocks` and of their table cells, in document order.
fn file_paragraphs<'a>(blocks: &'a [PBlock], out: &mut Vec<&'a PPara>) {
    crate::export::walk_blocks(blocks, &mut |block| {
        if let PBlock::Para(p) = block {
            out.push(p);
        }
    });
}

fn paragraphs<'a>(blocks: &'a [FlowBlock], out: &mut HashMap<&'a str, &'a Paragraph>) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(p) => drop(out.insert(&p.id, p)),
            FlowBlock::Table(t) => t.rows.iter().flatten().for_each(|cell| paragraphs(&cell.blocks, out)),
            _ => {}
        }
    }
}

fn graphemes(p: &LogicalParagraph) -> Vec<&str> {
    p.graphemes.iter().map(|g| &p.text[g.logical.clone()]).collect()
}

/// The place `at` after the graphemes `start..end` became `new` graphemes.
fn moved(at: u32, start: u32, end: u32, new: u32) -> u32 {
    if at <= start {
        at
    } else if at >= end {
        at - end.saturating_sub(start) + new
    } else {
        start + (at - start).min(new)
    }
}

/// The one replacement that turns `old` into `new`: the range of `old` that differs and the length that takes its place.
fn difference(old: &[&str], new: &[&str]) -> (u32, u32, u32) {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    (start as u32, (old.len() - tail) as u32, (new.len() - tail - start) as u32)
}

/// The hidden items of the section `orig` by the paragraph of `blocks`, the section's blocks of the document, that holds
/// them, in their order in it. An item whose paragraph went without a place is not among them, nor one that a change removed.
pub(crate) fn placed<'a>(orig: &'a PSection, blocks: &[FlowBlock], places: &Places) -> HashMap<String, Vec<Placed<'a>>> {
    let mut file = Vec::new();
    file_paragraphs(&orig.blocks, &mut file);
    let mut out: HashMap<String, Vec<Placed<'a>>> = HashMap::new();
    if file.iter().all(|p| items(p).next().is_none()) {
        return out;
    }
    let mut document = HashMap::new();
    paragraphs(blocks, &mut document);
    for owner in file {
        let mut text: Option<(LogicalParagraph, LogicalParagraph)> = None;
        for item in items(owner) {
            if item.head {
                // `writer::relocate_section_head` moves the head when its paragraph goes or is no longer the first.
                if document.contains_key(owner.id.as_str()) {
                    out.entry(owner.id.clone()).or_default().push(Placed { item, owner, at: 0 });
                }
                continue;
            }
            let id = item_id(&orig.part, item);
            if gone(places, &id) {
                continue;
            }
            let kept = places.get(&id).filter(|(id, _)| document.contains_key(id.as_str()));
            let (id, at) = match (kept, document.get(owner.id.as_str())) {
                (Some((id, at)), _) => (id.clone(), *at),
                (None, Some(p)) => {
                    // No change recorded a place: the text is the file's, or a document of an earlier version was edited.
                    let (old, new) = text.get_or_insert_with(|| (LogicalParagraph::new(&crate::section::flow_paragraph(owner)), LogicalParagraph::new(p)));
                    let (start, end, len) = difference(&graphemes(old), &graphemes(new));
                    (owner.id.clone(), moved(item.at, start, end, len))
                }
                // The paragraph went with its objects to another one: the item stays behind the object before it.
                (None, None) => match behind_its_object(owner, item, &document) {
                    Some(place) => place,
                    None => continue,
                },
            };
            let len = LogicalParagraph::new(document[id.as_str()]).len();
            out.entry(id).or_default().push(Placed { item, owner, at: at.min(len) });
        }
    }
    out.values_mut().for_each(|list| list.sort_by_key(|placed| placed.at));
    out
}

/// The place right after the object that `item` follows in the file, in the paragraph of the document that has the object now.
fn behind_its_object(owner: &PPara, item: &PHidden, document: &HashMap<&str, &Paragraph>) -> Option<(String, u32)> {
    let atom = owner.atoms.iter().position(|atom| atom.hidden_after.iter().any(|h| h.key == item.key))?;
    let run = owner.runs.iter().enumerate().filter(|(_, run)| run.protected).nth(atom)?.0;
    let id = flow_run_id(&owner.id, run);
    let p = document.values().find(|p| p.runs.iter().any(|run| run.id == id))?;
    let index = p.runs.iter().position(|run| run.id == id)?;
    Some((p.id.clone(), LogicalParagraph::new(p).run_range(index).1))
}

/// Where each item of `placed` is written among the runs of `p`: the run and the byte of its text before which it stands,
/// the run after the last one for an item at the end.
pub(crate) fn cuts(p: &Paragraph, placed: &[Placed<'_>]) -> Vec<(usize, usize)> {
    if placed.is_empty() {
        return Vec::new();
    }
    let logical = LogicalParagraph::new(p);
    let cut = |at: u32| logical.graphemes.get(at as usize).and_then(|g| g.pieces.first()).map_or((p.runs.len(), 0), |piece| (piece.run, piece.bytes.start));
    placed.iter().map(|placed| cut(placed.at)).collect()
}

/// Whether the text or object beside `item` in the file, the one before it or else the one after it, has its character shape.
pub(crate) fn shares_shape(owner: &PPara, item: &PHidden) -> bool {
    let logical = LogicalParagraph::new(&crate::section::flow_paragraph(owner));
    let beside = logical.graphemes.get((item.at as usize).max(1) - 1).and_then(|g| g.pieces.last());
    beside.is_some_and(|piece| owner.run_cps.get(piece.run) == Some(&item.char_pr))
}

/// Moves the places of the hidden items along with the operations of a change.
pub(crate) struct Tracker<'a> {
    /// The items by the paragraph that holds them now.
    held: HashMap<String, Vec<(String, u32)>>,
    places: &'a mut Places,
}

impl<'a> Tracker<'a> {
    pub fn new(sections: &[PSection], body: &FlowDocument, places: &'a mut Places) -> Self {
        let mut held: HashMap<String, Vec<(String, u32)>> = HashMap::new();
        for (orig, section) in sections.iter().zip(&body.sections) {
            for (id, list) in placed(orig, &section.blocks, places) {
                let list: Vec<_> = list.iter().filter(|p| !p.item.head).map(|p| (item_id(&orig.part, p.item), p.at)).collect();
                if !list.is_empty() {
                    held.insert(id, list);
                }
            }
        }
        Tracker { held, places }
    }

    /// The places as the changes so far left them.
    pub fn places(&self) -> &Places {
        self.places
    }

    pub fn holds(&self, paragraph_id: &str) -> bool {
        self.held.contains_key(paragraph_id)
    }

    /// The items of paragraph `paragraph_id`.
    pub fn held(&self, paragraph_id: &str) -> impl Iterator<Item = &str> {
        self.held.get(paragraph_id).into_iter().flatten().map(|(item, _)| item.as_str())
    }

    /// The item `id` was removed.
    pub fn removed(&mut self, id: &str) {
        self.held.values_mut().for_each(|list| list.retain(|(item, _)| item != id));
        self.held.retain(|_, list| !list.is_empty());
        self.places.insert(id.to_string(), (String::new(), 0));
    }

    /// The graphemes of the paragraphs with items, to compare after a change whose ranges are not known ([`Self::changed`]).
    pub fn texts(&self, doc: &FlowDocument) -> HashMap<String, LogicalParagraph> {
        if self.held.is_empty() {
            return HashMap::new();
        }
        let mut out = HashMap::new();
        designllm_flow::tree::for_each_paragraph(doc, |p| {
            if self.holds(&p.id) {
                out.insert(p.id.clone(), LogicalParagraph::new(p));
            }
        });
        out
    }

    pub fn changed(&mut self, before: &HashMap<String, LogicalParagraph>, doc: &FlowDocument) {
        for (id, new) in self.texts(doc) {
            let Some(old) = before.get(&id).filter(|old| old.text != new.text) else { continue };
            let (start, end, len) = difference(&graphemes(old), &graphemes(&new));
            self.splice(&id, start, end, len);
        }
    }

    /// Moves the places for `op` if it is a replacement of a text range.
    pub fn replaced(&mut self, op: &Operation) {
        if let Operation::ReplaceText { range, text } = op {
            self.splice(&range.paragraph_id, range.start, range.end, text.graphemes(true).count() as u32);
        }
    }

    fn splice(&mut self, id: &str, start: u32, end: u32, new: u32) {
        for (item, at) in self.held.get_mut(id).into_iter().flatten() {
            *at = moved(*at, start, end, new);
            self.places.insert(item.clone(), (id.to_string(), *at));
        }
    }

    /// Paragraph `id` ended at grapheme `offset`; the text after it is in the paragraph `new`. An item at the end stays.
    pub fn split(&mut self, id: &str, offset: u32, new: &str) {
        let Some(list) = self.held.remove(id) else { return };
        let (stays, goes): (Vec<_>, Vec<_>) = list.into_iter().partition(|(_, at)| *at <= offset);
        self.hold(id, stays);
        self.hold(new, goes.into_iter().map(|(item, at)| (item, at - offset)).collect());
    }

    /// Paragraph `first`, of `len` graphemes, and paragraph `second` after it became the paragraph `kept`, one of the two.
    pub fn joined(&mut self, first: &str, len: u32, second: &str, kept: &str) {
        let mut list = self.held.remove(first).unwrap_or_default();
        list.extend(self.held.remove(second).into_iter().flatten().map(|(item, at)| (item, at + len)));
        self.hold(kept, list);
    }

    fn hold(&mut self, id: &str, list: Vec<(String, u32)>) {
        if list.is_empty() {
            return;
        }
        for (item, at) in &list {
            self.places.insert(item.clone(), (id.to_string(), *at));
        }
        self.held.insert(id.to_string(), list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_moves_with_the_text_before_it() {
        // Before the range, at its start, inside, at its end, after it.
        for (at, start, end, new, wanted) in [(1, 2, 4, 5, 1), (2, 2, 4, 5, 2), (3, 2, 4, 5, 3), (3, 2, 6, 0, 2), (4, 2, 4, 5, 7), (9, 2, 4, 0, 7), (2, 2, 2, 3, 2)] {
            assert_eq!(moved(at, start, end, new), wanted, "{at} in {start}..{end} -> {new}");
        }
    }

    #[test]
    fn a_difference_is_one_replacement() {
        let split = |text: &'static str| text.graphemes(true).collect::<Vec<_>>();
        assert_eq!(difference(&split("가나다라"), &split("가마라")), (1, 3, 1));
        assert_eq!(difference(&split("가가"), &split("가가가")), (2, 2, 1));
        assert_eq!(difference(&split("가나"), &split("가나")), (2, 2, 0));
    }
}
