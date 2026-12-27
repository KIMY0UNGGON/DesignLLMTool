//! A selection across a Word document's paragraphs (record 387): from an anchor to a focus, each a grapheme of a body
//! paragraph. Shift with a caret key at the edge of a paragraph's edit starts it (`take_story_caret_move`); Shift with the
//! caret keys moves its focus; a plain caret key ends it with the caret at its start or end, as in Word.
//!
//! The selection's nodes are the paragraphs it touches (as 모두 선택's are, record 384), so the paragraph commands act on all
//! of them; the character commands act on the selected characters only (`story_text_ranges`). It is shaded from the page's
//! source map. A 모두 선택 is the range from the body's start to its end.

use std::collections::HashMap;

use designllm_contracts::{ArtifactBody, FlowDocument, Operation, Rect as EmuRect, RenderPage, Selection, TextPosition, TextRange};
use eframe::egui::{self, Context, Pos2};

use super::story::{body_paragraph_ids, whole_paragraph};
use super::story_caret::{caret_box, page_lines, StoryResolved, StoryTarget};
use super::story_range_blocks::{floats_of, Floats};
use super::DesktopApp;

/// A place between graphemes of a body paragraph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StoryPoint {
    pub(super) paragraph_id: String,
    pub(super) at: u32,
}

/// The selection across paragraphs. `ids` are the selection's nodes it set: it holds while the selection is those.
#[derive(Clone, Debug)]
pub(super) struct StoryRange {
    pub(super) anchor: StoryPoint,
    pub(super) focus: StoryPoint,
    ids: Vec<String>,
}

impl StoryRange {
    /// Whether the selection's nodes are still the ones this range set.
    pub(super) fn ids_are(&self, nodes: &[String]) -> bool {
        self.ids == nodes
    }
}

fn grapheme_count(document: &FlowDocument, id: &str) -> u32 {
    designllm_flow::tree::find_paragraph(document, id).map_or(0, |p| designllm_flow::LogicalParagraph::new(p).len())
}

/// The two points in document order.
fn ordered<'a>(order: &HashMap<String, usize>, a: &'a StoryPoint, b: &'a StoryPoint) -> (&'a StoryPoint, &'a StoryPoint) {
    let key = |p: &StoryPoint| (order.get(&p.paragraph_id).copied().unwrap_or(usize::MAX), p.at);
    if key(a) <= key(b) { (a, b) } else { (b, a) }
}

fn body_order(document: &FlowDocument) -> (Vec<String>, HashMap<String, usize>) {
    let ids = body_paragraph_ids(document);
    let order = ids.iter().enumerate().map(|(index, id)| (id.clone(), index)).collect();
    (ids, order)
}

/// The characters from `anchor` to `focus`, one range per paragraph, in document order (a paragraph wholly inside is whole).
pub(super) fn range_texts(document: &FlowDocument, anchor: &StoryPoint, focus: &StoryPoint) -> Vec<TextRange> {
    let (ids, order) = body_order(document);
    let (start, end) = ordered(&order, anchor, focus);
    let (Some(&first), Some(&last)) = (order.get(&start.paragraph_id), order.get(&end.paragraph_id)) else { return Vec::new() };
    ids[first..=last]
        .iter()
        .map(|id| {
            let length = grapheme_count(document, id);
            let from = if *id == start.paragraph_id { start.at.min(length) } else { 0 };
            let to = if *id == end.paragraph_id { end.at.min(length) } else { length };
            TextRange { paragraph_id: id.clone(), start: from, end: to }
        })
        .collect()
}

/// The boxes (page EMU) that shade `ranges` on `page`: the selected graphemes of each line, and a space's width for a line
/// with none whose paragraph mark is selected (every selected paragraph but the last).
pub(super) fn shade_boxes(page: &RenderPage, ranges: &[TextRange]) -> Vec<EmuRect> {
    let by_id: HashMap<&str, (usize, &TextRange)> = ranges.iter().enumerate().map(|(index, range)| (range.paragraph_id.as_str(), (index, range))).collect();
    let mut boxes = Vec::new();
    for line in page_lines(page, |id| by_id.contains_key(id)) {
        let Some(&(index, range)) = by_id.get(line.paragraph_id.as_str()) else { continue };
        let chosen: Vec<&EmuRect> = line.graphemes.iter().filter(|(at, _)| (range.start..range.end).contains(at)).map(|(_, rect)| rect).collect();
        let height = line.bottom - line.top;
        if let (Some(first), Some(last)) = (chosen.first(), chosen.last()) {
            boxes.push(EmuRect { x: first.x, y: line.top, width: last.x + last.width - first.x, height });
        } else if line.graphemes.is_empty() && index + 1 < ranges.len() {
            boxes.push(EmuRect { x: line.left, y: line.top, width: (height * 3 / 10).max(1), height });
        }
    }
    boxes
}

/// A key on a selection across paragraphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RangeKey {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
    PageUp,
    PageDown,
}

fn range_key(event: &egui::Event) -> Option<(RangeKey, bool)> {
    let egui::Event::Key { key, pressed: true, modifiers, .. } = event else { return None };
    if modifiers.alt {
        return None;
    }
    let ctrl = modifiers.ctrl || modifiers.command;
    let key = match (key, ctrl) {
        (egui::Key::ArrowLeft, false) => RangeKey::Left,
        (egui::Key::ArrowRight, false) => RangeKey::Right,
        (egui::Key::ArrowUp, false) => RangeKey::Up,
        (egui::Key::ArrowDown, false) => RangeKey::Down,
        (egui::Key::Home, false) => RangeKey::LineStart,
        (egui::Key::End, false) => RangeKey::LineEnd,
        (egui::Key::Home, true) => RangeKey::DocStart,
        (egui::Key::End, true) => RangeKey::DocEnd,
        (egui::Key::PageUp, false) => RangeKey::PageUp,
        (egui::Key::PageDown, false) => RangeKey::PageDown,
        _ => return None,
    };
    Some((key, modifiers.shift))
}

/// What a key or text does to the selected text (record 388).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RangeEdit {
    /// Typing (or an input method's commit): the text replaces the selection.
    Type(String),
    /// Delete.
    Delete,
    /// Backspace: as Delete, but over table cells (396).
    Back,
    /// Enter: the selection goes and the paragraph ends there.
    Enter,
}

fn range_edit(event: &egui::Event) -> Option<RangeEdit> {
    match event {
        egui::Event::Text(text) | egui::Event::Ime(egui::ImeEvent::Commit(text)) if !text.is_empty() => Some(RangeEdit::Type(text.clone())),
        egui::Event::Key { key: egui::Key::Delete, pressed: true, modifiers, .. } if !modifiers.alt => Some(RangeEdit::Delete),
        egui::Event::Key { key: egui::Key::Backspace, pressed: true, modifiers, .. } if !modifiers.alt => Some(RangeEdit::Back),
        egui::Event::Key { key: egui::Key::Enter, pressed: true, modifiers, .. } if !modifiers.ctrl && !modifiers.command && !modifiers.alt && !modifiers.shift => {
            Some(RangeEdit::Enter)
        }
        _ => None,
    }
}

fn grapheme_len(text: &str) -> u32 {
    use unicode_segmentation::UnicodeSegmentation;
    text.graphemes(true).count() as u32
}

/// The selection's start and end in document order, and whether it is the whole body. A selection that ends at a
/// paragraph's start (not the body's whole) ends at the end of the paragraph before it.
pub(super) fn range_bounds(document: &FlowDocument, anchor: &StoryPoint, focus: &StoryPoint) -> (StoryPoint, StoryPoint, bool) {
    let (ids, order) = body_order(document);
    let (start, end) = ordered(&order, anchor, focus);
    let (start, mut end) = (start.clone(), end.clone());
    let whole = ids.first() == Some(&start.paragraph_id) && start.at == 0
        && ids.last() == Some(&end.paragraph_id) && end.at >= grapheme_count(document, &end.paragraph_id);
    if !whole && end.at == 0 && end.paragraph_id != start.paragraph_id {
        let before = order.get(&end.paragraph_id).and_then(|index| index.checked_sub(1)).and_then(|index| ids.get(index)).cloned();
        if let Some(before) = before {
            end = StoryPoint { at: grapheme_count(document, &before), paragraph_id: before };
        }
    }
    (start, end, whole)
}

/// The change that `edit` over the selection from `anchor` to `focus` makes, as Word makes it (measured:
/// `tests/word-oracle/paragraph_range_edit.py`), and where the caret goes after it. Over paragraphs of one body or cell:
/// - typing and Enter remove the selected text and the paragraphs inside it and join the first and the last paragraph,
///   which keeps the first one's properties, or the last one's when the selection begins at the first one's start; Enter
///   then ends the paragraph at the caret;
/// - Delete and Backspace remove the same text and paragraphs but leave the first and the last paragraph apart;
/// - a selection that ends at a paragraph's start leaves that paragraph (its mark before it stays).
///
/// Over the whole body (모두 선택) every block but the body's last paragraph goes; that paragraph keeps its properties when
/// typed over, and loses its direct ones when deleted.
///
/// With track changes on (`tracking`), Delete and Backspace join the first and the last paragraph as well: Word marks the
/// first one's mark deleted (measured, `tests/word-oracle/paragraph_tracked_join.py` range_delete, 394).
pub(super) fn range_change(document: &FlowDocument, anchor: &StoryPoint, focus: &StoryPoint, edit: &RangeEdit, tracking: bool) -> Result<(Vec<Operation>, StoryPoint), String> {
    let (start, end, whole) = range_bounds(document, anchor, focus);
    if whole {
        return whole_body_change(document, edit, tracking);
    }
    let typed = match edit {
        RangeEdit::Type(text) => text.clone(),
        RangeEdit::Delete | RangeEdit::Back | RangeEdit::Enter => String::new(),
    };
    let replace = |id: &str, from: u32, to: u32, text: &str| Operation::ReplaceText {
        range: TextRange { paragraph_id: id.to_owned(), start: from, end: to },
        text: text.to_owned(),
    };
    // A replacement of nothing by nothing is left out.
    let changes = |operation: &Operation| !matches!(operation, Operation::ReplaceText { range, text } if range.start == range.end && text.is_empty());
    let split = |id: &str, at: u32| Operation::SplitParagraph {
        paragraph_id: id.to_owned(),
        offset: at,
        new_paragraph_id: designllm_contracts::new_id(),
    };
    if start.paragraph_id == end.paragraph_id {
        let mut operations: Vec<Operation> = vec![replace(&start.paragraph_id, start.at, end.at, &typed)].into_iter().filter(changes).collect();
        let caret = StoryPoint { paragraph_id: start.paragraph_id.clone(), at: start.at + grapheme_len(&typed) };
        if *edit == RangeEdit::Enter {
            let operation = split(&start.paragraph_id, start.at);
            let Operation::SplitParagraph { new_paragraph_id, .. } = &operation else { unreachable!() };
            let caret = StoryPoint { paragraph_id: new_paragraph_id.clone(), at: 0 };
            operations.push(operation);
            return Ok((operations, caret));
        }
        return Ok((operations, caret));
    }
    match super::story_range_blocks::block_run(document, &start.paragraph_id, &end.paragraph_id) {
        Some(run) => run_change(&start, &end, &run, edit, tracking, false),
        None => super::story_range_blocks::across_tables(document, &start, &end, edit, tracking),
    }
}

/// The change over `run`, the blocks from `start`'s paragraph to `end`'s in one body or cell (see `range_change`). The blocks
/// inside go: paragraphs, and tables and pictures as Word removes them with the selection (measured,
/// `tests/word-oracle/paragraph_range_objects.py` table_between, picture_between, 396), the last first so that a paragraph is
/// never removed in front of a table that is still there. A section break inside goes with its paragraph and the sections
/// join (sections_across). `join_always`: Delete joins too (a selection Word widens to the end of a table, before_into_cell).
pub(super) fn run_change(
    start: &StoryPoint,
    end: &StoryPoint,
    run: &super::story_range_blocks::BlockRun,
    edit: &RangeEdit,
    tracking: bool,
    join_always: bool,
) -> Result<(Vec<Operation>, StoryPoint), String> {
    let middles = &run.blocks[1..run.blocks.len() - 1];
    if tracking && (run.crosses_sections || middles.iter().any(|block| !block.paragraph)) {
        return Err("변경 추적 중에는 표·그림이나 구역 나누기가 낀 선택을 아직 지우거나 덮어쓸 수 없습니다".into());
    }
    let typed = match edit {
        RangeEdit::Type(text) => text.clone(),
        RangeEdit::Delete | RangeEdit::Back | RangeEdit::Enter => String::new(),
    };
    let replace = |id: &str, from: u32, to: u32, text: &str| Operation::ReplaceText {
        range: TextRange { paragraph_id: id.to_owned(), start: from, end: to },
        text: text.to_owned(),
    };
    let changes = |operation: &Operation| !matches!(operation, Operation::ReplaceText { range, text } if range.start == range.end && text.is_empty());
    let mut operations: Vec<Operation> =
        vec![replace(&start.paragraph_id, start.at, run.first_length, ""), replace(&end.paragraph_id, 0, end.at, "")].into_iter().filter(changes).collect();
    // With track changes on the paragraphs stay, their marks deleted: in document order, as before (394).
    let removed: Vec<&super::story_range_blocks::BlockRef> = if tracking { middles.iter().collect() } else { middles.iter().rev().collect() };
    for middle in removed {
        operations.push(Operation::RemoveNode { node_id: middle.id.clone() });
    }
    if matches!(edit, RangeEdit::Delete | RangeEdit::Back) && !tracking && !join_always {
        return Ok((operations, StoryPoint { paragraph_id: start.paragraph_id.clone(), at: start.at }));
    }
    // The join keeps the first paragraph, or the last one when nothing of the first is left (`MergeParagraphs`). With track
    // changes on the paragraphs inside stay, their marks deleted, so the first is joined to the one right after it.
    let next = if tracking { run.blocks[1].id.clone() } else { end.paragraph_id.clone() };
    operations.push(Operation::MergeParagraphs { paragraph_id: start.paragraph_id.clone(), next_id: next });
    let kept = if start.at == 0 { end.paragraph_id.clone() } else { start.paragraph_id.clone() };
    if !typed.is_empty() {
        operations.push(replace(&kept, start.at, start.at, &typed));
    }
    if *edit == RangeEdit::Enter {
        let new_paragraph_id = designllm_contracts::new_id();
        operations.push(Operation::SplitParagraph { paragraph_id: kept, offset: start.at, new_paragraph_id: new_paragraph_id.clone() });
        return Ok((operations, StoryPoint { paragraph_id: new_paragraph_id, at: 0 }));
    }
    Ok((operations, StoryPoint { paragraph_id: kept, at: start.at + grapheme_len(&typed) }))
}

/// The change `edit` over the selection from `anchor` to `focus` makes in a Hangul document (HWPX, HWP), as Hangul makes it
/// (measured: `tests/hangul-oracle/range_keys.py`, record 439), and where the caret goes. Every key removes the selected
/// text and joins the first and the last paragraph, the ones inside going with it: Delete and Backspace join as typing does
/// (Word leaves the two apart), and a selection that ends at a paragraph's start joins that paragraph too. The paragraph left
/// keeps the first one's shapes, or the last one's when nothing of the first is left (모두 선택 too). Typed text goes in where
/// the selection began; Enter then splits there. The joins go one by one from the first paragraph (`MergeParagraphs`, which
/// keeps the first paragraph, or the next one when the first has no text left), so no paragraph is removed any other way. A
/// table or picture inside the selection goes with its paragraph, as Hangul removes it (measured:
/// `tests/hangul-oracle/range_objects.py`, record 451): `RemoveNode` before the joins. A section break inside it is refused. A
/// floating object (`floats`) that stands in the first paragraph before the selection stays there; one that is selected is refused,
/// for the engine cannot take it out of its paragraph (record 488).
pub(super) fn hangul_range_change(document: &FlowDocument, floats: &Floats, anchor: &StoryPoint, focus: &StoryPoint, edit: &RangeEdit) -> Result<(Vec<Operation>, StoryPoint), String> {
    let (_, order) = body_order(document);
    let (start, end) = ordered(&order, anchor, focus);
    let typed = match edit {
        RangeEdit::Type(text) => text.clone(),
        RangeEdit::Delete | RangeEdit::Back | RangeEdit::Enter => String::new(),
    };
    let replace = |id: &str, from: u32, to: u32, text: &str| Operation::ReplaceText {
        range: TextRange { paragraph_id: id.to_owned(), start: from, end: to },
        text: text.to_owned(),
    };
    let mut operations = Vec::new();
    let kept = if start.paragraph_id == end.paragraph_id {
        if start.at < end.at || !typed.is_empty() {
            operations.push(replace(&start.paragraph_id, start.at, end.at, &typed));
        }
        start.paragraph_id.clone()
    } else {
        let run = super::story_range_blocks::block_run(document, &start.paragraph_id, &end.paragraph_id)
            .ok_or("한글 문서에서는 표 칸을 넘는 선택을 아직 지우거나 덮어쓸 수 없습니다")?;
        if run.crosses_sections {
            return Err("한글 문서에서는 구역 나누기가 낀 선택을 아직 지우거나 덮어쓸 수 없습니다".into());
        }
        if run.blocks.iter().any(|block| !block.paragraph && !block.object) {
            return Err("한글 문서에서는 읽기만 하는 개체가 낀 선택을 지우거나 덮어쓸 수 없습니다".into());
        }
        const FLOATING: &str = "한글 문서에서는 떠 있는 표나 그림이 낀 선택을 아직 지우거나 덮어쓸 수 없습니다";
        if floats.values().any(|(host, at)| *host == end.paragraph_id && *at < end.at) {
            return Err(FLOATING.into());
        }
        // The selected text goes first, from the end, and the tables and pictures inside with it; then the paragraphs
        // join from the first.
        if end.at > 0 {
            operations.push(replace(&end.paragraph_id, 0, end.at, ""));
        }
        for middle in run.blocks[1..run.blocks.len() - 1].iter().rev() {
            if let Some((host, at)) = floats.get(&middle.id) {
                if *host == start.paragraph_id && *at < start.at {
                    continue;
                }
                return Err(FLOATING.into());
            }
            if middle.object {
                operations.push(Operation::RemoveNode { node_id: middle.id.clone() });
                continue;
            }
            let length = grapheme_count(document, &middle.id);
            if length > 0 {
                operations.push(replace(&middle.id, 0, length, ""));
            }
        }
        if start.at < run.first_length {
            operations.push(replace(&start.paragraph_id, start.at, run.first_length, ""));
        }
        let mut first = start.paragraph_id.clone();
        let mut empty = start.at == 0;
        for block in run.blocks[1..].iter().filter(|block| block.paragraph) {
            operations.push(Operation::MergeParagraphs { paragraph_id: first.clone(), next_id: block.id.clone() });
            if empty {
                first = block.id.clone();
                empty = block.id != end.paragraph_id;
            }
        }
        if !typed.is_empty() {
            operations.push(replace(&first, start.at, start.at, &typed));
        }
        first
    };
    if *edit == RangeEdit::Enter {
        let new_paragraph_id = designllm_contracts::new_id();
        operations.push(Operation::SplitParagraph { paragraph_id: kept, offset: start.at, new_paragraph_id: new_paragraph_id.clone() });
        return Ok((operations, StoryPoint { paragraph_id: new_paragraph_id, at: 0 }));
    }
    Ok((operations, StoryPoint { paragraph_id: kept, at: start.at + grapheme_len(&typed) }))
}

/// Text pasted over the selection from `anchor` to `focus` in a Hangul document: the selection goes as typing over it takes
/// it (`hangul_range_change`), and each line of `text` after the first starts a paragraph, as Enter would (not measured:
/// Hangul's paste needs the clipboard). The caret goes after the last line.
pub(super) fn hangul_paste_over_range(document: &FlowDocument, floats: &Floats, anchor: &StoryPoint, focus: &StoryPoint, text: &str) -> Result<(Vec<Operation>, StoryPoint), String> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let (mut operations, caret) = hangul_range_change(document, floats, anchor, focus, &RangeEdit::Type(lines.concat()))?;
    let start = caret.at - grapheme_len(&lines.concat());
    // Where each line ends in the joined paragraph; the splits go from the last, each new paragraph after the edited one.
    let mut ends = Vec::with_capacity(lines.len());
    let mut offset = start;
    for line in &lines {
        offset += grapheme_len(line);
        ends.push(offset);
    }
    let ids: Vec<String> = (0..lines.len()).map(|index| if index == 0 { caret.paragraph_id.clone() } else { designllm_contracts::new_id() }).collect();
    for index in (0..lines.len() - 1).rev() {
        operations.push(Operation::SplitParagraph { paragraph_id: caret.paragraph_id.clone(), offset: ends[index], new_paragraph_id: ids[index + 1].clone() });
    }
    let last = lines.len() - 1;
    let at = if last == 0 { caret.at } else { grapheme_len(lines[last]) };
    Ok((operations, StoryPoint { paragraph_id: ids[last].clone(), at }))
}

/// 모두 선택 typed over, deleted or replaced by Enter. In a document of several sections the section breaks go with their
/// paragraphs and the one section left has the last one's page setup (measured, paragraph_range_objects.py sections_all, 396).
fn whole_body_change(document: &FlowDocument, edit: &RangeEdit, tracking: bool) -> Result<(Vec<Operation>, StoryPoint), String> {
    use designllm_contracts::FlowBlock;
    if tracking && document.sections.len() > 1 {
        return Err("변경 추적 중에는 구역이 여럿인 문서의 모두 선택을 아직 지우거나 덮어쓸 수 없습니다".into());
    }
    let blocks: Vec<&FlowBlock> = document.sections.iter().flat_map(|section| &section.blocks).collect();
    let Some(FlowBlock::Paragraph(last)) = blocks.last() else {
        return Err("본문이 문단으로 끝나지 않아 모두 선택을 지울 수 없습니다".into());
    };
    // From the end, so a table goes before the paragraph in front of it (whose mark Word keeps before a table).
    let mut operations: Vec<Operation> = blocks[..blocks.len() - 1]
        .iter()
        .rev()
        .map(|block| super::story_range_blocks::block_id(block).to_owned())
        .map(|node_id| Operation::RemoveNode { node_id })
        .collect();
    let length = designllm_flow::LogicalParagraph::new(last).len();
    let typed = match edit {
        RangeEdit::Type(text) => text.clone(),
        RangeEdit::Delete | RangeEdit::Back | RangeEdit::Enter => String::new(),
    };
    if length > 0 || !typed.is_empty() {
        operations.push(Operation::ReplaceText { range: TextRange { paragraph_id: last.id.clone(), start: 0, end: length }, text: typed.clone() });
    }
    match edit {
        RangeEdit::Delete | RangeEdit::Back => {
            // Deleted, the paragraph keeps its style and loses its direct properties (measured).
            let style = last.style_ref.clone().or_else(|| document.styles.contains_key("Normal").then(|| "Normal".to_owned()));
            if let Some(style) = style {
                operations.push(Operation::SetParagraphStyle { paragraph_id: last.id.clone(), style });
            }
            Ok((operations, StoryPoint { paragraph_id: last.id.clone(), at: 0 }))
        }
        RangeEdit::Enter => {
            let new_paragraph_id = designllm_contracts::new_id();
            operations.push(Operation::SplitParagraph { paragraph_id: last.id.clone(), offset: 0, new_paragraph_id: new_paragraph_id.clone() });
            Ok((operations, StoryPoint { paragraph_id: new_paragraph_id, at: 0 }))
        }
        RangeEdit::Type(_) => Ok((operations, StoryPoint { paragraph_id: last.id.clone(), at: grapheme_len(&typed) })),
    }
}

impl DesktopApp {
    /// The selection across paragraphs, while the selection is still the one it set; a 모두 선택 is the whole body.
    pub(super) fn story_range(&self) -> Option<StoryRange> {
        if self.inline_text_edit.is_some() || self.active.as_ref().is_none_or(|active| !super::story::story_kind(active.kind)) {
            return None;
        }
        // The range holds while the selection is the one it set: the host's, or the one asked for and not answered yet.
        let asked = self.local_selection.as_ref().map(|selection| &selection.node_ids);
        if let Some(range) = self.story_range.as_ref().filter(|range| {
            self.context.as_ref().is_some_and(|context| context.selection.node_ids == range.ids) || asked == Some(&range.ids)
        }) {
            return Some(range.clone());
        }
        if !self.story_selected() {
            return None;
        }
        let nodes = &self.context.as_ref()?.selection.node_ids;
        let ArtifactBody::Flow(document) = &self.artifact.as_ref()?.body else { return None };
        let ids = self.selected_paragraphs();
        let (first, last) = (ids.first()?.clone(), ids.last()?.clone());
        let end = grapheme_count(document, &last);
        Some(StoryRange { anchor: StoryPoint { paragraph_id: first, at: 0 }, focus: StoryPoint { paragraph_id: last, at: end }, ids: nodes.clone() })
    }

    /// The characters the character commands act on when paragraphs are selected: the selection's own across paragraphs,
    /// else every selected paragraph whole.
    pub(super) fn story_text_ranges(&self) -> Vec<TextRange> {
        let Some(ArtifactBody::Flow(document)) = self.artifact.as_ref().map(|artifact| &artifact.body) else { return Vec::new() };
        match self.story_range() {
            Some(range) => range_texts(document, &range.anchor, &range.focus),
            None => self.selected_paragraphs().iter().filter_map(|id| whole_paragraph(document, id)).collect(),
        }
    }

    /// Selects from `anchor` to `focus`. Within one paragraph that is the paragraph's edit with those characters selected.
    pub(super) fn set_story_range(&mut self, ctx: &Context, anchor: StoryPoint, focus: StoryPoint, page_index: u32) {
        let Some(ArtifactBody::Flow(document)) = self.artifact.as_ref().map(|artifact| &artifact.body) else { return };
        let clamp = |p: StoryPoint| StoryPoint { at: p.at.min(grapheme_count(document, &p.paragraph_id)), ..p };
        let (anchor, focus) = (clamp(anchor), clamp(focus));
        if anchor.paragraph_id == focus.paragraph_id {
            self.story_range = None;
            let position = TextPosition { paragraph_id: focus.paragraph_id.clone(), grapheme_index: focus.at, trailing: false };
            if self.begin_inline_text_edit(ctx, &focus.paragraph_id, page_index, Some(position)) {
                self.text_adapter.set_selection_at_graphemes(ctx, self.text_editor_id, &self.text_draft, anchor.at, focus.at);
            }
            return;
        }
        self.select_story(anchor, focus);
    }

    /// Makes the characters from `anchor` to `focus` the selection, without opening an edit.
    pub(super) fn select_story(&mut self, anchor: StoryPoint, focus: StoryPoint) {
        let Some(ArtifactBody::Flow(document)) = self.artifact.as_ref().map(|artifact| &artifact.body) else { return };
        let mut ranges = range_texts(document, &anchor, &focus);
        if anchor.paragraph_id == focus.paragraph_id {
            self.story_range = None;
            self.set_selection(Selection { node_ids: Vec::new(), text_range: ranges.pop() });
            return;
        }
        let ids: Vec<String> = ranges.into_iter().map(|range| range.paragraph_id).collect();
        self.story_range = Some(StoryRange { anchor, focus, ids: ids.clone() });
        self.set_selection(Selection { node_ids: ids, text_range: None });
    }

    /// Where a command inserts: the selection in one paragraph, else the end of the selection over several paragraphs, as an empty
    /// range. `None` without a selection in the text.
    pub(super) fn insertion_range(&self) -> Option<TextRange> {
        let selection = &self.context.as_ref()?.selection;
        if let Some(range) = &selection.text_range {
            return Some(range.clone());
        }
        let Some(ArtifactBody::Flow(document)) = self.artifact.as_ref().map(|artifact| &artifact.body) else { return None };
        let at_end = |paragraph_id: &str, at: u32| TextRange { paragraph_id: paragraph_id.to_owned(), start: at, end: at };
        if let Some(range) = self.story_range.as_ref().filter(|range| range.ids_are(&selection.node_ids)) {
            let (_, order) = body_order(document);
            let (_, end) = ordered(&order, &range.anchor, &range.focus);
            return Some(at_end(&end.paragraph_id, end.at));
        }
        let last = selection.node_ids.iter().rev().find(|id| designllm_flow::tree::find_paragraph(document, id).is_some())?;
        Some(at_end(last, grapheme_count(document, last)))
    }

    /// The floating objects of the document shown.
    pub(super) fn floats(&self) -> Floats {
        self.artifact.as_ref().map(floats_of).unwrap_or_default()
    }

    /// Whether the Word document shown tracks changes (Review > Track Changes).
    pub(super) fn tracks_changes(&self) -> bool {
        self.artifact
            .as_ref()
            .and_then(|artifact| artifact.native.as_ref())
            .and_then(|native| native.preserved.get(designllm_contracts::DOCX_TRACK_REVISIONS_KEY))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    /// Sends `edit` over `range` as one change set (one undo step); once it is in, the edit opens at the caret with `keys`.
    fn send_range_edit(&mut self, ctx: &Context, document: &FlowDocument, range: &StoryRange, edit: &RangeEdit, keys: Vec<egui::Event>) {
        let hangul = self.active.as_ref().is_some_and(|active| super::story::hangul_kind(active.kind));
        let change = if hangul {
            hangul_range_change(document, &self.floats(), &range.anchor, &range.focus, edit)
        } else {
            range_change(document, &range.anchor, &range.focus, edit, self.tracks_changes())
        };
        self.send_range_change(ctx, document, range, change, keys);
    }

    /// Sends a change over `range` (see `send_range_edit`).
    fn send_range_change(
        &mut self,
        ctx: &Context,
        document: &FlowDocument,
        range: &StoryRange,
        change: Result<(Vec<Operation>, StoryPoint), String>,
        keys: Vec<egui::Event>,
    ) {
        let (operations, caret) = match change {
            Ok(change) => change,
            Err(message) => {
                self.set_error(message);
                return;
            }
        };
        let (Some(artifact_id), Some(revision)) = (self.active.as_ref().map(|active| active.id.clone()), self.context.as_ref().map(|context| context.revision))
        else {
            return;
        };
        let page = self.story_point_box(&range.focus).map_or(self.page_index, |(page, _, _)| page);
        let intents = super::kind_commands::intents_of(&operations);
        let Some(ticket) = self.enqueue_operations_for(operations, intents, super::state::PendingAction::Apply) else { return };
        let (_, order) = body_order(document);
        let start = ordered(&order, &range.anchor, &range.focus).0.clone();
        let fallback = StoryTarget::Paragraph { paragraph_id: start.paragraph_id, at: Some(start.at), near_page: page };
        let target = StoryTarget::Paragraph { paragraph_id: caret.paragraph_id, at: Some(caret.at), near_page: page };
        self.story_range = None;
        self.story_goal_x = None;
        self.set_cell_follow(ctx, super::inline_cell_nav::CellEditFollow::StoryApplied { artifact_id, ticket, revision, target, fallback });
        self.hold_keys(keys);
    }

    /// The page drawn that holds grapheme `at` of the paragraph, and its line's caret box there.
    pub(super) fn story_point_box(&self, point: &StoryPoint) -> Option<(u32, super::story_caret::TextLine, EmuRect)> {
        self.current_pages().into_iter().find_map(|(index, page)| {
            page_lines(&page.page, |id| id == point.paragraph_id).into_iter().find_map(|line| caret_box(&line, point.at).map(|caret| (index, line, caret)))
        })
    }

    /// The place in the body's text nearest the screen point `pos` on the drawn pages (the line there, the grapheme under it).
    pub(super) fn story_point_at(&mut self, pos: Pos2) -> Option<(u32, StoryPoint)> {
        let rects = self.toolbox_page_rects()?;
        let sizes = self.page_sizes();
        let distance = |r: &egui::Rect| {
            let dy = if pos.y < r.top() { r.top() - pos.y } else if pos.y > r.bottom() { pos.y - r.bottom() } else { 0.0 };
            let dx = if pos.x < r.left() { r.left() - pos.x } else if pos.x > r.right() { pos.x - r.right() } else { 0.0 };
            dy * 4.0 + dx
        };
        let (page, rect) = rects.iter().copied().min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))?;
        let size = *sizes.get(page as usize)?;
        let clamped = Pos2::new(pos.x.clamp(rect.left(), rect.right()), pos.y.clamp(rect.top(), rect.bottom()));
        let (x, y) = super::screen_to_page_emu(clamped, rect, size)?;
        match self.resolve_story_target(&StoryTarget::Line { page_index: page, x, y, toward: None }) {
            StoryResolved::Begin { paragraph_id, at, .. } => Some((page, StoryPoint { paragraph_id, at })),
            StoryResolved::Wait(_) | StoryResolved::Drop => None,
        }
    }

    /// Shift+click on a selection across paragraphs: its focus goes to the point clicked (Word). Returns whether it was taken.
    pub(super) fn take_story_shift_click(&mut self, ctx: &Context, pos: Pos2) -> bool {
        if !ctx.input(|input| input.modifiers.shift) {
            return false;
        }
        let Some(range) = self.story_range() else { return false };
        let Some((page, focus)) = self.story_point_at(pos) else { return false };
        self.story_goal_x = None;
        self.set_story_range(ctx, range.anchor, focus, page);
        true
    }

    /// Keeps where the primary button went down while it is down (`story_press`), from the frame's events.
    pub(super) fn note_story_press(&mut self, input: &egui::RawInput) {
        for event in &input.events {
            if let egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } = event {
                self.story_press = pressed.then_some(*pos);
            }
        }
    }

    /// The body paragraph whose frame holds the screen point `pos` on the drawn pages (the innermost, for a table cell's).
    fn paragraph_under(&self, pos: Pos2) -> Option<String> {
        let keep = self.story_paragraph_set()?;
        let rects = self.toolbox_page_rects()?;
        rects.iter().find_map(|(index, rect)| {
            let page = self.page_textures.get(index)?;
            page.frames
                .iter()
                .filter(|(id, frame)| keep.contains(*id) && super::page_to_screen(**frame, page.page.size, *rect).contains(pos))
                .min_by_key(|(_, frame)| frame.width.saturating_mul(frame.height))
                .map(|(id, _)| id.clone())
        })
    }

    /// A drag with the primary button over a Word document's text selects from where it began to the pointer, across
    /// paragraphs (Word): a drag that begins on a paragraph that is not edited, or in a paragraph's edit and leaves the
    /// paragraph. Within one paragraph it is that paragraph's edit with the characters selected. The selection follows the
    /// pointer until the button is released.
    pub(super) fn drive_story_drag(&mut self, ctx: &Context, input: &egui::RawInput) {
        if self.active.as_ref().is_none_or(|active| !super::story::story_kind(active.kind)) || !self.screen_is_editor() {
            self.story_drag = None;
            return;
        }
        let released = input.events.iter().any(|event| matches!(event,
            egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. }));
        let pos = input.events.iter().rev().find_map(|event| match event {
            egui::Event::PointerMoved(pos) => Some(*pos),
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, .. } => Some(*pos),
            _ => None,
        });
        let session = self.inline_text_edit.as_ref()
            .filter(|session| super::story::story_kind(session.kind) && session.reservation_node_ids.len() <= 1 && !session.composing)
            .map(|session| (session.artifact_id.clone(), session.node_id.clone(), session.page_index));
        let editing_other = self.inline_text_edit.is_some() && session.is_none();
        if editing_other || self.text_adapter.is_ime_active() {
            self.story_drag = None;
            return;
        }
        if self.story_drag.is_none() {
            let (Some(origin), Some(pos)) = (self.story_press, pos) else { return };
            if (pos - origin).length() < 4.0 {
                return;
            }
            let anchor = match &session {
                // A drag in the edit: the editor selects within its paragraph; once the pointer leaves it, the selection
                // goes on from the editor's anchor.
                Some((_, paragraph_id, _)) => {
                    if self.paragraph_under(origin).as_ref() != Some(paragraph_id) || self.paragraph_under(pos).as_ref() == Some(paragraph_id) {
                        return;
                    }
                    let Some(anchor) = egui::TextEdit::load_state(ctx, self.text_editor_id).and_then(|state| state.cursor.char_range()) else { return };
                    let anchor = anchor.secondary.index;
                    let at = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, anchor..anchor).map_or(0, |range| range.start);
                    StoryPoint { paragraph_id: paragraph_id.clone(), at }
                }
                None => {
                    if self.view_ref().tool != super::board::Tool::Select || self.cell_follow_pending() {
                        return;
                    }
                    let Some(paragraph_id) = self.paragraph_under(origin) else { return };
                    let Some((_, anchor)) = self.story_point_at(origin).filter(|(_, point)| point.paragraph_id == paragraph_id) else { return };
                    anchor
                }
            };
            self.story_drag = Some(anchor);
        }
        let Some(anchor) = self.story_drag.clone() else { return };
        // Held above or below the board, the board scrolls toward the pointer, faster the farther it is (Word).
        let pos = pos.or_else(|| ctx.input(|i| i.pointer.latest_pos()));
        if let (Some(at), Some(board)) = (pos, self.board_rect) {
            let beyond = if at.y < board.top() { at.y - board.top() } else if at.y > board.bottom() { at.y - board.bottom() } else { 0.0 };
            if beyond != 0.0 {
                self.view().pan.y -= beyond.signum() * (beyond.abs() * 0.5).clamp(4.0, 40.0);
                ctx.request_repaint();
            }
        }
        if let Some((page, focus)) = pos.and_then(|pos| self.story_point_at(pos)) {
            match &session {
                Some((_, paragraph_id, _)) if *paragraph_id == focus.paragraph_id && anchor.paragraph_id == focus.paragraph_id => {
                    self.text_adapter.set_selection_at_graphemes(ctx, self.text_editor_id, &self.text_draft, anchor.at, focus.at);
                }
                Some((artifact_id, _, page_index)) => {
                    let target = StoryTarget::Paragraph { paragraph_id: focus.paragraph_id, at: Some(focus.at), near_page: *page_index };
                    self.set_cell_follow(ctx, super::inline_cell_nav::CellEditFollow::StoryExtend { artifact_id: artifact_id.clone(), anchor, target });
                    self.finish_inline_text_edit();
                }
                None if self.cell_follow_pending() => {}
                None => {
                    if self.story_range().is_none_or(|range| range.anchor != anchor || range.focus != focus) {
                        self.set_story_range(ctx, anchor, focus, page);
                    }
                }
            }
        }
        if released {
            self.story_drag = None;
        }
    }

    /// Shift+click off a Word paragraph's edit: the selection goes across paragraphs from the editor's anchor to the point
    /// clicked. Returns whether the click was taken (the edit is ending).
    pub(super) fn take_story_shift_click_in_edit(&mut self, ctx: &Context, pos: Pos2) -> bool {
        let Some(session) = self.inline_text_edit.as_ref() else { return false };
        if !super::story::story_kind(session.kind) || session.reservation_node_ids.len() > 1 || !ctx.input(|input| input.modifiers.shift) {
            return false;
        }
        let (artifact_id, paragraph_id, page_index) = (session.artifact_id.clone(), session.node_id.clone(), session.page_index);
        let Some((_, focus)) = self.story_point_at(pos) else { return false };
        let Some(anchor) = egui::TextEdit::load_state(ctx, self.text_editor_id).and_then(|state| state.cursor.char_range()).map(|range| range.secondary.index)
        else {
            return false;
        };
        let anchor = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, anchor..anchor).map_or(0, |range| range.start);
        let anchor = StoryPoint { paragraph_id, at: anchor };
        let target = StoryTarget::Paragraph { paragraph_id: focus.paragraph_id, at: Some(focus.at), near_page: page_index };
        self.story_goal_x = None;
        self.set_cell_follow(ctx, super::inline_cell_nav::CellEditFollow::StoryExtend { artifact_id, anchor, target });
        self.finish_inline_text_edit();
        true
    }

    /// Where a caret key takes the focus of a selection across paragraphs (`None`: nowhere, or a page it needs is not drawn).
    fn moved_focus(&mut self, document: &FlowDocument, focus: &StoryPoint, key: RangeKey) -> Option<StoryPoint> {
        let (ids, order) = body_order(document);
        let here = *order.get(&focus.paragraph_id)?;
        let length = grapheme_count(document, &focus.paragraph_id);
        let point = |paragraph_id: &String, at: u32| StoryPoint { paragraph_id: paragraph_id.clone(), at };
        match key {
            RangeKey::Left if focus.at > 0 => Some(point(&focus.paragraph_id, focus.at.min(length) - 1)),
            RangeKey::Left => ids.get(here.checked_sub(1)?).map(|before| point(before, grapheme_count(document, before))),
            RangeKey::Right if focus.at < length => Some(point(&focus.paragraph_id, focus.at + 1)),
            RangeKey::Right => ids.get(here + 1).map(|after| point(after, 0)),
            RangeKey::DocStart => ids.first().map(|first| point(first, 0)),
            RangeKey::DocEnd => ids.last().map(|last| point(last, grapheme_count(document, last))),
            RangeKey::LineStart | RangeKey::LineEnd => {
                let (_, line, _) = self.story_point_box(focus)?;
                let at = if key == RangeKey::LineStart { line.start } else { line.graphemes.last().map_or(line.start, |(index, _)| index + 1) };
                Some(point(&focus.paragraph_id, at))
            }
            RangeKey::PageUp | RangeKey::PageDown => {
                // A screen up or down, the focus at the same place on the screen (Word).
                let board = self.board_rect?;
                let (page, _, caret) = self.story_point_box(focus)?;
                let rect = self.toolbox_page_rects()?.into_iter().find(|(index, _)| *index == page)?.1;
                let size = *self.page_sizes().get(page as usize)?;
                let at = super::page_to_screen(caret, size, rect).center();
                let step = if key == RangeKey::PageDown { board.height() } else { -board.height() };
                self.view().pan.y -= step;
                self.story_point_at(at).map(|(_, point)| point)
            }
            RangeKey::Up | RangeKey::Down => {
                let down = key == RangeKey::Down;
                let (page_index, line, caret) = self.story_point_box(focus)?;
                let x = *self.story_goal_x.get_or_insert(caret.x);
                let slack = (line.bottom - line.top) / 4;
                let y = if down { line.bottom - slack } else { line.top + slack };
                match self.resolve_story_target(&StoryTarget::Line { page_index, x, y, toward: Some(down) }) {
                    StoryResolved::Begin { paragraph_id, at, .. } => Some(StoryPoint { paragraph_id, at }),
                    // The line is on a page not drawn yet (it has been asked for): the key is lost, as a key Word cannot
                    // follow is.
                    StoryResolved::Wait(_) | StoryResolved::Drop => None,
                }
            }
        }
    }

    /// The keys on a selection across paragraphs, taken before the board's shortcuts see them: Shift with a caret key moves
    /// its focus; a plain caret key ends it in its paragraph's edit (Left and Up at its start, Right and Down at its end; Up
    /// and Down then move a line from there). Typing, Delete, Backspace and Enter replace it (record 388); Ctrl+C copies it,
    /// Ctrl+X cuts it and Ctrl+V pastes over it (record 389). Returns whether a key was taken.
    pub(super) fn take_story_range_keys(&mut self, ctx: &Context, input: &mut egui::RawInput) -> bool {
        if self.native_kind(ctx).is_none() { return false; }
        let Some(kind) = self.active.as_ref().map(|active| active.kind).filter(|kind| super::story::story_kind(*kind)) else { return false };
        let hangul = super::story::hangul_kind(kind);
        let Some(mut range) = self.story_range() else { return false };
        let Some(document) = self.artifact.as_ref().and_then(|artifact| match &artifact.body {
            ArtifactBody::Flow(document) => Some(document.clone()),
            _ => None,
        }) else {
            return false;
        };
        let mut taken = false;
        let mut moved = false;
        let mut index = 0;
        while index < input.events.len() {
            let event = &input.events[index];
            if matches!(event, egui::Event::Copy) {
                // The copy keeps the selection; the keys after it go on acting on it.
                input.events.remove(index);
                self.copy_story_range(ctx, &document, &range);
                taken = true;
                continue;
            }
            if matches!(event, egui::Event::Cut | egui::Event::Paste(_)) {
                let event = input.events.remove(index);
                let rest = input.events.split_off(index);
                let (keys, pointer): (Vec<_>, Vec<_>) = rest.into_iter().partition(super::inline_cell_nav::is_keyboard);
                input.events.extend(pointer);
                let change = match event {
                    egui::Event::Paste(text) if hangul => hangul_paste_over_range(&document, &self.floats(), &range.anchor, &range.focus, &text),
                    _ if hangul => {
                        self.copy_story_range(ctx, &document, &range);
                        hangul_range_change(&document, &self.floats(), &range.anchor, &range.focus, &RangeEdit::Delete)
                    }
                    egui::Event::Paste(text) => {
                        let pasted = super::story_clip::pasted(&text, self.story_clip.as_ref(), self.artifact.as_ref().map(|artifact| artifact.id.as_str()));
                        super::story_clip::paste_over_range(&document, &range.anchor, &range.focus, &pasted)
                    }
                    _ => {
                        self.copy_story_range(ctx, &document, &range);
                        let kept = super::story_clip::keep_operations(&self.story_clip.as_mut().map(super::story_clip::keep_cut).unwrap_or_default());
                        range_change(&document, &range.anchor, &range.focus, &RangeEdit::Delete, self.tracks_changes())
                            .map(|(operations, caret)| (kept.into_iter().chain(operations).collect(), caret))
                    }
                };
                self.send_range_change(ctx, &document, &range, change, keys);
                return true;
            }
            if let Some(edit) = range_edit(event) {
                // The edit goes as one change; the keys after it wait for the edit that opens at the caret.
                let rest = input.events.split_off(index + 1);
                input.events.pop();
                let (keys, pointer): (Vec<_>, Vec<_>) = rest.into_iter().partition(super::inline_cell_nav::is_keyboard);
                input.events.extend(pointer);
                if moved {
                    self.story_range = Some(StoryRange { ids: range.ids.clone(), ..range.clone() });
                }
                self.send_range_edit(ctx, &document, &range, &edit, keys);
                return true;
            }
            let Some((key, shift)) = range_key(event) else {
                index += 1;
                continue;
            };
            taken = true;
            if !matches!(key, RangeKey::Up | RangeKey::Down) {
                self.story_goal_x = None;
            }
            if shift {
                input.events.remove(index);
                if let Some(focus) = self.moved_focus(&document, &range.focus, key) {
                    range.focus = focus;
                    moved = true;
                }
                continue;
            }
            // A plain caret key: the edit opens at the selection's start or end, and Up/Down go on from there.
            let rest = input.events.split_off(index);
            let mut rest = rest.into_iter();
            let pressed = rest.next().expect("the key");
            let (_, order) = body_order(&document);
            let (start, end) = ordered(&order, &range.anchor, &range.focus);
            let at = if matches!(key, RangeKey::Left | RangeKey::Up | RangeKey::LineStart | RangeKey::DocStart | RangeKey::PageUp) { start.clone() } else { end.clone() };
            let page = self.story_point_box(&at).map_or(self.page_index, |(page, _, _)| page);
            let mut replay = Vec::new();
            if !matches!(key, RangeKey::Left | RangeKey::Right) {
                replay.push(pressed);
            }
            let (keys, pointer): (Vec<_>, Vec<_>) = rest.partition(super::inline_cell_nav::is_keyboard);
            input.events.extend(pointer);
            replay.extend(keys);
            self.story_range = None;
            self.set_story_range(ctx, at.clone(), at, page);
            if !replay.is_empty() {
                self.cell_nav_replay(replay);
            }
            return true;
        }
        if moved {
            let page = self.story_point_box(&range.focus).map_or(self.page_index, |(page, _, _)| page);
            if let Some((page, _, caret)) = self.story_point_box(&range.focus) {
                self.reveal_story_caret(page, Some(caret));
            }
            self.set_story_range(ctx, range.anchor.clone(), range.focus.clone(), page);
        }
        taken
    }
}
