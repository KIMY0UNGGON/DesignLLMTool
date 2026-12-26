//! Range edits in headers, footers, footnotes and endnotes.
//!
//! The flow model holds no page stories. The layout draws them, and the text it draws carries the ids of the note's paragraphs, so a
//! `ReplaceText` can name one ([`is_story`]). Such an id comes from the place of the paragraph in the file, as a block's does. It is kept
//! over a new source in the same way (`super::ALIASES`): [`pairs`] finds the notes of one file in the next.
use std::collections::{BTreeMap, HashMap, HashSet};

use designllm_contracts::{new_id, DltError, DltResult, TextRange};
use designllm_flow::{LogicalParagraph, OBJECT_REPLACEMENT};
use designllm_package::Package;
use roxmltree::Node;

use super::edits::open;
use super::{inline, not_found, Work};
use crate::diag;
use crate::doc::Loaded;
use crate::export::utf8_part;
use crate::header::{child_el, child_els, is_el};
use crate::section::{self, flow_paragraph, node_id, run_items, PBlock, RunItem};
use crate::xmlx::{Xml, NS_HP};

/// Older documents used this prefix for a paragraph that took another story's place.
const NEW: &str = "hwpx-note:";

/// Whether `id` is that of a paragraph in a page story.
pub(super) fn is_story(id: &str) -> bool {
    let element = |step: &str| matches!(step.split(['#', '[']).next().map(|name| name.rsplit(':').next().unwrap_or(name)), Some("footNote" | "endNote" | "header" | "footer"));
    id.starts_with(NEW) || id.split_once('|').is_some_and(|(_, key)| key.split('/').any(element))
}

/// The page stories of a section in the order of the file, each with its paragraphs, those of its tables too.
fn stories_of<'x>(xml: &'x Xml<'x>) -> impl Iterator<Item = (Node<'x, 'x>, Vec<Node<'x, 'x>>)> {
    let notes = xml.doc.descendants().filter(|n| {
        ["footNote", "endNote", "header", "footer"].iter().any(|tag| is_el(*n, NS_HP, tag))
    });
    notes.map(|note| (note, note.descendants().filter(|n| is_el(*n, NS_HP, "p")).collect()))
}

/// The id of the paragraph `node` of the section part `part` in a document whose ids differ from the file's by `aliases`.
fn id_of(xml: &Xml<'_>, part: &str, node: Node<'_, '_>, aliases: &HashMap<String, String>) -> Option<String> {
    let id = node_id(part, xml.key(node)?);
    Some(aliases.get(&id).cloned().unwrap_or(id))
}

/// A note of a file: its source and the ids of its paragraphs.
pub(super) struct Known {
    source: String,
    ids: Vec<String>,
}

/// The notes of each section of `package`, with the ids of `loaded`, which was read from it.
pub(super) fn known(package: &Package, loaded: &Loaded) -> DltResult<Vec<Vec<Known>>> {
    let section = |section: &section::PSection| {
        let xml = Xml::parse(utf8_part(package, &section.part)?).map_err(|e| diag::malformed(format!("{}: {e}", section.part)))?;
        let notes = stories_of(&xml).map(|(note, paragraphs)| Known {
            source: xml.raw(note).to_string(),
            ids: paragraphs.into_iter().filter_map(|p| id_of(&xml, &section.part, p, &loaded.aliases)).collect(),
        });
        Ok(notes.collect())
    };
    loaded.sections.iter().map(section).collect()
}

/// The ids that the notes `after` of a new file take over from the notes `before`: file id to document id. A note is the one with the
/// same source; the only one of a section without its like is the one that changed. The other notes are new, and none of them gets the
/// id of a note there was.
pub(super) fn pairs(before: &[Vec<Known>], after: &[Vec<Known>]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut new = Vec::new();
    for (before, after) in before.iter().zip(after) {
        let mut same: BTreeMap<&str, (Vec<&Known>, Vec<&Known>)> = BTreeMap::new();
        before.iter().for_each(|note| same.entry(&note.source).or_default().0.push(note));
        after.iter().for_each(|note| same.entry(&note.source).or_default().1.push(note));
        let (mut lost, mut found) = (Vec::new(), Vec::new());
        for (was, now) in same.into_values() {
            if was.len() == now.len() {
                was.iter().zip(&now).for_each(|(was, now)| out.extend(now.ids.iter().cloned().zip(was.ids.iter().cloned())));
            } else {
                lost.extend(was);
                found.extend(now);
            }
        }
        match (lost.as_slice(), found.as_slice()) {
            ([was], [now]) if was.ids.len() == now.ids.len() => out.extend(now.ids.iter().cloned().zip(was.ids.iter().cloned())),
            _ => new.extend(found.iter().flat_map(|note| &note.ids)),
        }
    }
    let taken: HashSet<&String> = before.iter().flatten().flat_map(|note| &note.ids).collect();
    // Retain the XML path so a new first-page header or footer cannot be mistaken for a numbered note.
    out.extend(new.into_iter().filter(|id| taken.contains(id)).map(|id| (id.clone(), format!("{id}@{}", new_id()))));
    out
}

/// Replaces the graphemes `range` of a paragraph of a note with `text`. The number of the note is one of them, as the layout draws it.
/// The text around the range keeps its bytes, and the new text takes the character shape of the text it replaces or follows.
pub(super) fn replace(work: &mut Work<'_>, range: &TextRange, text: &str) -> DltResult<()> {
    let text = inline::plain(text)?;
    let loaded = work.loaded;
    let found = work.sections.iter().zip(&loaded.sections).enumerate().find_map(|(index, (xml, section))| {
        let named = |p: &Node<'_, '_>| id_of(xml, &section.part, *p, &loaded.aliases).as_deref() == Some(range.paragraph_id.as_str());
        stories_of(xml).find_map(|(note, paragraphs)| Some((index, note.id(), paragraphs.into_iter().find(named)?.id())))
    });
    let (index, note, paragraph) = found.ok_or_else(|| not_found("paragraph", &range.paragraph_id))?;
    let lost = || diag::malformed("page story anchor lost");
    let (xml, section) = (&work.sections[index], &loaded.sections[index]);
    let node = xml.doc.get_node(note).ok_or_else(lost)?;
    let p = xml.doc.get_node(paragraph).ok_or_else(lost)?;

    // The text as the layout counts it.
    let list = child_el(node, NS_HP, "subList").ok_or_else(lost)?;
    let parsed = section::parse_story(xml, list, &section.part, &loaded.header, &loaded.bins).map_err(diag::malformed)?;
    let mut logical = None;
    crate::export::walk_blocks(&parsed.blocks, &mut |block| {
        if let PBlock::Para(para) = block {
            if xml.key(p) == Some(para.key.as_str()) {
                logical = Some(LogicalParagraph::new(&flow_paragraph(para)));
            }
        }
    });
    let logical = logical.ok_or_else(|| diag::unsupported("the story paragraph holds an object and no text"))?;
    let length = logical.graphemes.len();
    if range.start > range.end || range.end as usize > length {
        return Err(DltError::invalid(format!("range {}..{} is outside paragraph {} of {length} characters", range.start, range.end, range.paragraph_id)));
    }
    let byte = |at: u32| logical.graphemes.get(at as usize).map_or(logical.text.len(), |grapheme| grapheme.logical.start);
    let (start, end) = (byte(range.start), byte(range.end));

    let mut items: Vec<(usize, usize, RunItem<'_>)> = Vec::new();
    let mut at = 0;
    for item in child_els(p, NS_HP, "run").into_iter().flat_map(run_items) {
        let length = match item {
            RunItem::Text(node) => node.text().unwrap_or("").len(),
            RunItem::Atom { .. } => OBJECT_REPLACEMENT.len_utf8(),
            RunItem::Hidden { node, .. } if section::story_field(node).is_some() => OBJECT_REPLACEMENT.len_utf8(),
            RunItem::SectionProps(_) | RunItem::Hidden { .. } => 0,
        };
        items.push((at, at + length, item));
        at += length;
    }
    if at != logical.text.len() {
        return Err(diag::unsupported("the story text is written in a form that cannot be edited"));
    }
    let is_text = |item: &RunItem<'_>| matches!(item, RunItem::Text(_));
    if items.iter().any(|(from, to, item)| *from < end && start < *to && !is_text(item)) {
        return Err(diag::unsupported("the range holds the number of the note, a page field, a tab, a line break or an object, which new text would remove"));
    }

    let texts = || items.iter().enumerate().filter(|(_, (_, _, item))| is_text(item)).map(|(i, (from, to, _))| (i, *from, *to));
    let host = if start < end { texts().find(|(_, from, to)| (*from..*to).contains(&start)) } else { None };
    let host = host.or_else(|| texts().find(|(_, from, to)| *from < start && start <= *to)).or_else(|| texts().find(|(_, from, _)| *from == start));
    let edits = &mut work.section_edits[index];
    let uncut = || diag::unsupported("the story text is written in a form that cannot be cut");
    for (i, from, to) in texts() {
        let new = if host.is_some_and(|(host, ..)| host == i) { text.as_str() } else { "" };
        let (cut, until) = (start.clamp(from, to), end.clamp(from, to));
        if cut == until && new.is_empty() {
            continue;
        }
        let RunItem::Text(node) = items[i].2 else { continue };
        let place = |at: usize| Some(xml.span(node).0 + inline::source_offset(xml.raw(node), at - from)?);
        edits.replace((place(cut).ok_or_else(uncut)?, place(until).ok_or_else(uncut)?), new);
    }
    if host.is_none() && !text.is_empty() {
        let markup = format!("<hp:t>{text}</hp:t>");
        match items.iter().rfind(|(_, to, _)| *to <= start) {
            Some((_, _, item)) => {
                let (place, markup) = inline::after(xml, *item, &markup)?;
                edits.insert(place, markup);
            }
            None => {
                let run = child_els(p, NS_HP, "run").into_iter().next().ok_or_else(|| diag::unsupported("the story paragraph has no text run"))?;
                let (place, before, after) = open(xml, run);
                edits.replace(place, format!("{before}{markup}{after}"));
            }
        }
    }
    child_els(p, NS_HP, "linesegarray").iter().for_each(|lines| edits.remove((lines.range().start, lines.range().end)));

    // The note is as high as its text, and the pages from its paragraph on can move.
    let outer = p.ancestors().filter(|n| is_el(*n, NS_HP, "p")).last().and_then(|p| xml.key(p));
    let block = section.blocks.iter().position(|block| Some(block.host_key()) == outer).ok_or_else(lost)?;
    work.rewrite(index, note);
    work.touch(index, block);
    work.change(&range.paragraph_id);
    Ok(())
}
