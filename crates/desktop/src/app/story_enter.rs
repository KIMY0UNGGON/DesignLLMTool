//! Enter, and Backspace at a paragraph's start / Delete at its end, in a Word paragraph's edit (record 386).
//!
//! Word's Enter ends the paragraph at the caret: the text after it goes to a new paragraph (`SplitParagraph`), and the caret
//! goes to its start. Shift+Enter stays a line break in the paragraph (`w:br`, the editor's own "\n"). Enter in an empty list
//! item takes it out of the list instead (Word's published rule: Enter twice ends a list). Backspace at the start of a
//! paragraph joins it to the paragraph before it in the same body or cell, Delete at the end joins the next one to it
//! (`MergeParagraphs`); the caret stays where the two texts meet.
//!
//! The key ends the edit as a caret key leaving the paragraph does (`story_caret`): once the edit's typing is saved the
//! change is sent as one change set (one undo step), and once its reply is in, the edit opens where the caret goes, with the
//! keys typed meanwhile.

use designllm_contracts::{ArtifactBody, ArtifactKind, FlowBlock, FlowDocument, Id, Operation, TextRange};
use eframe::egui::{self, Context};

use super::{inline_cell_nav::CellEditFollow, story_caret::StoryTarget, story_range_blocks::{block_id, floats_of, Floats}, DesktopApp};

/// The key that ends or joins the edited paragraph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ParagraphKey {
    /// Enter, replacing graphemes `start..end` (the selection; empty for a caret).
    Enter { start: u32, end: u32 },
    /// Backspace at the paragraph's start.
    Back,
    /// Delete at the paragraph's end.
    Forward,
    /// A paste of text with line breaks over graphemes `start..end` (`ParagraphEdit::pasted`).
    Paste { start: u32, end: u32 },
    /// Ctrl+X over graphemes `start..end`: the cut is kept for its paste (`ParagraphEdit::kept`) and the graphemes deleted, in one
    /// change set (record 411).
    Cut { start: u32, end: u32 },
}

/// What a paragraph key does once the edit has ended.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ParagraphEdit {
    pub(super) paragraph_id: String,
    /// The paragraph's text when the key was pressed: the change is not sent when the document's text is another.
    pub(super) text: String,
    pub(super) key: ParagraphKey,
    pub(super) page_index: u32,
    /// What a `ParagraphKey::Paste` inserts.
    pub(super) pasted: Option<super::story_clip::Pasted>,
    /// What a `ParagraphKey::Cut` keeps for its paste (`story_clip::keep_cut`); empty for a cut over typing not yet sent, kept
    /// once the typing is in (`send_paragraph_edit`, record 416).
    pub(super) kept: Vec<super::story_clip::Kept>,
}

fn paragraph_key(event: &egui::Event) -> Option<egui::Key> {
    match event {
        egui::Event::Key { key: key @ (egui::Key::Enter | egui::Key::Backspace | egui::Key::Delete), pressed: true, modifiers, .. }
            if !modifiers.shift && !modifiers.ctrl && !modifiers.alt && !modifiers.command && !modifiers.mac_cmd =>
        {
            Some(*key)
        }
        // Pasted text with a line break ends the paragraph at it (record 389): `Enter` stands for it here.
        egui::Event::Paste(text) if super::story_clip::breaks_paragraph(text) => Some(egui::Key::Enter),
        _ => None,
    }
}

/// The paragraphs right before and after paragraph `id` in its body or cell (`None` where a table or nothing is). A floating object
/// (`floats`) stands inside the paragraph before it, so it is not between two paragraphs.
fn neighbours(document: &FlowDocument, id: &str, floats: &Floats) -> Option<(Option<Id>, Option<Id>)> {
    fn find(blocks: &[FlowBlock], id: &str, floats: &Floats) -> Option<(Option<Id>, Option<Id>)> {
        let paragraph = |block: Option<&FlowBlock>| match block {
            Some(FlowBlock::Paragraph(p)) => Some(p.id.clone()),
            _ => None,
        };
        let fixed = |block: &&FlowBlock| !floats.contains_key(block_id(block));
        if let Some(index) = blocks.iter().position(|block| matches!(block, FlowBlock::Paragraph(p) if p.id == id)) {
            return Some((paragraph(blocks[..index].iter().rfind(fixed)), paragraph(blocks[index + 1..].iter().find(fixed))));
        }
        blocks.iter().find_map(|block| match block {
            FlowBlock::Table(table) => table.rows.iter().flatten().find_map(|cell| find(&cell.blocks, id, floats)),
            _ => None,
        })
    }
    document.sections.iter().find_map(|section| find(&section.blocks, id, floats))
}

fn grapheme_count(document: &FlowDocument, id: &str) -> Option<u32> {
    designllm_flow::tree::find_paragraph(document, id).map(|p| designllm_flow::LogicalParagraph::new(p).len())
}

/// The change a paragraph key makes, and where the caret goes after it. `None` when it does nothing (Backspace at the start
/// of the body's first paragraph) or the paragraph cannot be found. `joined(first, second)` tells whether paragraph `first`'s
/// mark is a tracked deletion, so that `second` goes on in its line: Word's Backspace right after such a mark only moves the
/// caret before it, and Delete right before it deletes the next character shown (measured in Word's default view,
/// `tests/word-oracle/paragraph_range_objects.py` tracked_backspace_after_deleted_mark, tracked_backspace_three_times,
/// tracked_delete_before_deleted_mark, 396).
pub(super) fn paragraph_change(document: &FlowDocument, floats: &Floats, edit: &ParagraphEdit, joined: &dyn Fn(&str, &str) -> bool) -> Option<(Vec<Operation>, StoryTarget)> {
    let id = edit.paragraph_id.as_str();
    let paragraph = designllm_flow::tree::find_paragraph(document, id)?;
    let (before, after) = neighbours(document, id, floats)?;
    let near_page = edit.page_index;
    let target = |paragraph_id: String, at: u32| StoryTarget::Paragraph { paragraph_id, at: Some(at), near_page };
    match edit.key {
        ParagraphKey::Enter { start, end } => {
            let length = designllm_flow::LogicalParagraph::new(paragraph).len();
            // Enter in an empty list item ends the list there.
            if length == 0 && paragraph.format.list.is_some() {
                let mut format = paragraph.format.clone();
                format.list = None;
                return Some((vec![Operation::SetParagraphFormat { paragraph_id: id.into(), format }], target(id.into(), 0)));
            }
            let mut operations = Vec::new();
            if start < end {
                operations.push(Operation::ReplaceText { range: TextRange { paragraph_id: id.into(), start, end }, text: String::new() });
            }
            // A text box's paragraphs are named by their place (record 434): the new one by the next.
            let new_paragraph_id = match super::story_box::parse_id(id) {
                Some((run, index)) => super::story_box::place_id(run, index + 1),
                None => designllm_contracts::new_id(),
            };
            operations.push(Operation::SplitParagraph { paragraph_id: id.into(), offset: start, new_paragraph_id: new_paragraph_id.clone() });
            Some((operations, target(new_paragraph_id, 0)))
        }
        ParagraphKey::Back => {
            let before = before?;
            let before_length = grapheme_count(document, &before)?;
            if joined(&before, id) {
                return Some((Vec::new(), target(before, before_length)));
            }
            // An empty first paragraph goes, and the edited one keeps its properties (measured). In a text box the joined
            // paragraph is named by the first one's place (record 434).
            let in_box = super::story_box::parse_id(id).is_some();
            let caret = if before_length == 0 && !in_box { target(id.into(), 0) } else { target(before.clone(), before_length) };
            Some((vec![Operation::MergeParagraphs { paragraph_id: before, next_id: id.into() }], caret))
        }
        ParagraphKey::Paste { start, end } => {
            let (operations, caret) = super::story_clip::paste_in_paragraph(document, id, start, end, edit.pasted.as_ref()?)?;
            Some((operations, target(caret.paragraph_id, caret.at)))
        }
        ParagraphKey::Cut { start, end } => {
            let mut operations = super::story_clip::keep_operations(&edit.kept);
            operations.push(Operation::ReplaceText { range: TextRange { paragraph_id: id.into(), start, end }, text: String::new() });
            Some((operations, target(id.into(), start)))
        }
        ParagraphKey::Forward => {
            let after = after?;
            let length = designllm_flow::LogicalParagraph::new(paragraph).len();
            if joined(id, &after) && grapheme_count(document, &after)? > 0 {
                let range = TextRange { paragraph_id: after.clone(), start: 0, end: 1 };
                return Some((vec![Operation::ReplaceText { range, text: String::new() }], target(id.into(), length)));
            }
            let caret = if length == 0 && super::story_box::parse_id(id).is_none() { target(after.clone(), 0) } else { target(id.into(), length) };
            Some((vec![Operation::MergeParagraphs { paragraph_id: id.into(), next_id: after }], caret))
        }
    }
}

/// The grapheme ranges of the results of Word's own fields in a paragraph, as the engine keeps them (`DOCX_FIELDS_KEY`, 410b).
fn field_results(artifact: &designllm_contracts::Artifact, paragraph_id: &str) -> Vec<std::ops::Range<u32>> {
    artifact
        .native
        .as_ref()
        .and_then(|native| native.preserved.get(designllm_contracts::DOCX_FIELDS_KEY))
        .and_then(|fields| fields.get(paragraph_id))
        .and_then(serde_json::Value::as_array)
        .map(|ranges| {
            ranges
                .iter()
                .filter_map(|range| Some(range.get(0)?.as_u64()? as u32..range.get(1)?.as_u64()? as u32))
                .collect()
        })
        .unwrap_or_default()
}

impl DesktopApp {
    /// Enter, or Backspace at the start / Delete at the end, in a Word paragraph's edit: taken out of `input` before the
    /// editor sees it, as a caret key leaving the paragraph is (`take_story_caret_move`). Only the frame's first key is taken;
    /// a paragraph key after other keys waits for the next frame with the keys after it. Returns whether the edit is ending.
    pub(super) fn take_story_paragraph_key(&mut self, ctx: &Context, input: &mut egui::RawInput) -> bool {
        let Some(session) = self.inline_text_edit.as_ref() else { return false };
        // An HWPX or HWP paragraph takes Enter, and Backspace at its start and Delete at its end, which join paragraphs (record
        // 412); a cut, a paste and the other Backspace and Delete stay the editor's.
        let hwpx = matches!(session.kind, ArtifactKind::Hwpx | ArtifactKind::Hwp);
        if (session.kind != ArtifactKind::Docx && !hwpx) || session.reservation_node_ids.len() > 1 || session.composing
            || session.conflict.is_some() || self.text_adapter.is_ime_active()
        {
            return false;
        }
        let (artifact_id, page_index, paragraph_id) = (session.artifact_id.clone(), session.page_index, session.node_id.clone());
        // A text box's paragraph takes Enter, Backspace and Delete (record 434); a cut or a paste stays the editor's.
        let in_box = super::story_box::parse_id(&paragraph_id).is_some();
        if in_box && input.events.iter().any(|event| matches!(event, egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_))) {
            return false;
        }
        if !hwpx && input.events.iter().any(|event| matches!(event, egui::Event::Copy | egui::Event::Cut)) {
            self.clip_inline_selection(ctx, &paragraph_id);
        }
        let Some(first_key) = input.events.iter().position(super::inline_cell_nav::is_keyboard) else { return false };
        // Ctrl+X as the frame's first key over a selection kept as this app's copy: the cut goes as one change set that keeps it
        // for its paste, so the links and pictures it takes come back (record 411).
        if !hwpx && matches!(input.events[first_key], egui::Event::Cut) {
            if let Some(clip) = self.story_clip.as_mut() {
                let range = clip.pieces.first().and_then(|piece| piece.source.as_ref()).map(|(range, _)| (range.start, range.end));
                if let Some((start, end)) = range.filter(|_| clip.pieces.len() == 1) {
                    let kept = super::story_clip::keep_cut(clip);
                    super::story_clip::copy_clip(ctx, clip);
                    let edit = ParagraphEdit { paragraph_id, text: self.text_draft.clone(), key: ParagraphKey::Cut { start, end }, page_index, pasted: None, kept };
                    self.send_story_key(ctx, input, first_key, artifact_id, edit);
                    return true;
                }
            } else if let Some((start, end, text)) = self.unsent_cut(ctx) {
                // The selection is in typing not yet sent (record 416): the typing goes first, and the cut is kept once it is in
                // (`send_paragraph_edit`). Its text goes on the clipboard now, as `copy_clip` would put it.
                ctx.copy_text(text);
                let edit = ParagraphEdit { paragraph_id, text: self.text_draft.clone(), key: ParagraphKey::Cut { start, end }, page_index, pasted: None, kept: Vec::new() };
                self.send_story_key(ctx, input, first_key, artifact_id, edit);
                return true;
            }
        }
        // A cut after other keys waits for the next frame, where it is the first key (record 416).
        let Some(at) = input.events.iter().enumerate().skip(first_key)
            .find(|(_, event)| self.story_paragraph_key(event).is_some() || (!hwpx && matches!(event, egui::Event::Cut)))
            .map(|(index, _)| index)
        else {
            return false;
        };
        if at > first_key {
            // The keys before it go to the editor on this frame; it and the keys after it on the next.
            let tail = input.events.split_off(at);
            let (keys, rest): (Vec<_>, Vec<_>) = tail.into_iter().partition(super::inline_cell_nav::is_keyboard);
            input.events.extend(rest);
            self.cell_nav_replay(keys);
            return false;
        }
        let Some(key) = self.story_paragraph_key(&input.events[at]) else { return false };
        // A paste without a line break is the editor's; one with a line break ends the paragraph as Enter does, in HWP and HWPX
        // too (record 480).
        if hwpx && matches!(&input.events[at], egui::Event::Paste(text) if !super::story_clip::breaks_paragraph(text)) {
            return false;
        }
        let Some((primary, secondary)) = egui::TextEdit::load_state(ctx, self.text_editor_id)
            .and_then(|state| state.cursor.char_range())
            .map(|range| (range.primary.index, range.secondary.index))
        else {
            return false;
        };
        let (low, high) = (primary.min(secondary), primary.max(secondary));
        let collapsed = low == high;
        let chars = self.text_draft.chars().count();
        let joins = (key == egui::Key::Backspace && collapsed && low == 0) || (key == egui::Key::Delete && collapsed && high >= chars);
        if hwpx && key != egui::Key::Enter && !joins {
            return false;
        }
        // Backspace right after a picture, a field or a note reference selects it, as Word does; the next Backspace deletes
        // it (measured, `tests/word-oracle/inline_object_keys.py`, record 410). Delete before one deletes it at once.
        if key == egui::Key::Backspace && collapsed && low > 0
            && self.text_draft.chars().nth(low - 1) == Some(designllm_flow::OBJECT_REPLACEMENT)
        {
            if let Some(caret) = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, low..low).map(|range| range.start) {
                self.text_adapter.set_selection_at_graphemes(ctx, self.text_editor_id, &self.text_draft, caret - 1, caret);
            }
            input.events.remove(at);
            return false;
        }
        // Word's own field is one piece at its edges (410b, measured): Backspace right after it selects it whole; Delete just
        // before it, or on its result's last character, deletes it whole (the editor deletes the selection, and the engine
        // the field with it). Inside the result both delete one character.
        if collapsed && matches!(key, egui::Key::Backspace | egui::Key::Delete) {
            let caret = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, low..low).map(|range| range.start);
            let fields = self.artifact.as_ref().map(|artifact| field_results(artifact, &paragraph_id)).unwrap_or_default();
            let field = caret.and_then(|caret| {
                fields.iter().filter(|field| match key {
                    egui::Key::Backspace => field.end == caret,
                    _ => field.start == caret || field.end == caret + 1,
                }).min_by_key(|field| field.start).cloned()
            });
            if let Some(field) = field {
                self.text_adapter.set_selection_at_graphemes(ctx, self.text_editor_id, &self.text_draft, field.start, field.end);
                if key == egui::Key::Backspace {
                    input.events.remove(at);
                }
                return false;
            }
        }
        let pasted = match &input.events[at] {
            egui::Event::Paste(text) => Some(super::story_clip::pasted(text, self.story_clip.as_ref(), Some(artifact_id.as_str()))),
            _ => None,
        };
        let key = match key {
            egui::Key::Enter if pasted.is_some() => {
                let Some(range) = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, low..high) else { return false };
                ParagraphKey::Paste { start: range.start, end: range.end }
            }
            egui::Key::Enter => {
                let Some(range) = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, low..high) else { return false };
                ParagraphKey::Enter { start: range.start, end: range.end }
            }
            egui::Key::Backspace if collapsed && low == 0 => ParagraphKey::Back,
            egui::Key::Delete if collapsed && high >= chars => ParagraphKey::Forward,
            _ => return false,
        };
        // Backspace in the body's first paragraph and Delete in its last do nothing, as in Word.
        let boxed = if in_box { self.artifact.as_ref().and_then(|artifact| super::story_box::box_document(artifact, &paragraph_id)) } else { None };
        let floats = self.artifact.as_ref().map(floats_of).unwrap_or_default();
        let ends = match (boxed.as_ref(), self.artifact.as_ref().map(|artifact| &artifact.body)) {
            (Some(document), _) => neighbours(document, &paragraph_id, &floats),
            (None, Some(ArtifactBody::Flow(document))) if !in_box => neighbours(document, &paragraph_id, &floats),
            _ => return false,
        };
        if let Some((before, after)) = ends {
            if (key == ParagraphKey::Back && before.is_none()) || (key == ParagraphKey::Forward && after.is_none()) {
                input.events.remove(at);
                return false;
            }
        }
        let edit = ParagraphEdit { paragraph_id, text: self.text_draft.clone(), key, page_index, pasted, kept: Vec::new() };
        self.send_story_key(ctx, input, at, artifact_id, edit);
        true
    }

    /// Ends the paragraph's edit with the key at `input.events[at]` as `edit`: the keys after it wait for the edit that opens
    /// where the caret goes.
    fn send_story_key(&mut self, ctx: &Context, input: &mut egui::RawInput, at: usize, artifact_id: String, edit: ParagraphEdit) {
        let rest = input.events.split_off(at + 1);
        input.events.pop();
        let (keys, pointer): (Vec<_>, Vec<_>) = rest.into_iter().partition(super::inline_cell_nav::is_keyboard);
        input.events.extend(pointer);
        self.story_reveal = true;
        self.story_goal_x = None;
        self.set_cell_follow(ctx, CellEditFollow::StoryEdit { artifact_id, edit });
        self.hold_keys(keys);
        self.finish_inline_text_edit();
    }

    /// A paragraph key, or a paste of this app's copy, which goes in with its formatting, links and pictures (record 395): taken
    /// as `Enter` (a paste) like a paste with line breaks.
    fn story_paragraph_key(&self, event: &egui::Event) -> Option<egui::Key> {
        paragraph_key(event).or_else(|| match event {
            egui::Event::Paste(text) if self.story_clip.as_ref().is_some_and(|clip| super::story_clip::is_clip_text(clip, text)) => Some(egui::Key::Enter),
            _ => None,
        })
    }

    /// Keeps the selection of the paragraph's edit as this app's copy (its characters with their formatting, and where they are)
    /// when Ctrl+C or Ctrl+X copies it; the editor puts its text on the clipboard. A selection in text not yet sent is not kept.
    fn clip_inline_selection(&mut self, ctx: &Context, paragraph_id: &str) {
        self.story_clip = None;
        let Some((primary, secondary)) = egui::TextEdit::load_state(ctx, self.text_editor_id)
            .and_then(|state| state.cursor.char_range())
            .map(|range| (range.primary.index, range.secondary.index))
        else {
            return;
        };
        let (low, high) = (primary.min(secondary), primary.max(secondary));
        let Some(range) = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, low..high).filter(|range| range.start < range.end) else { return };
        let Some(artifact) = self.artifact.as_ref() else { return };
        if super::doc_tree::inline_target_text(artifact, paragraph_id).as_deref() != Some(self.text_draft.as_str()) {
            return;
        }
        let ArtifactBody::Flow(document) = &artifact.body else { return };
        let ranges = [TextRange { paragraph_id: paragraph_id.to_owned(), start: range.start, end: range.end }];
        if let Some(mut clip) = super::story_clip::clip_of(document, &ranges) {
            clip.artifact_id = Some(artifact.id.clone());
            self.story_clip = Some(clip);
        }
    }

    /// The editor's selection as a cut whose characters the document does not have yet, the edit's typing not being sent
    /// (record 416): its graphemes and the text the clipboard gets (objects left out, as `story_clip::clip_of`). `None` for a
    /// caret, or when the document has the edit's text (the selection is kept as this app's copy then).
    fn unsent_cut(&self, ctx: &Context) -> Option<(u32, u32, String)> {
        let artifact = self.artifact.as_ref()?;
        let session = self.inline_text_edit.as_ref()?;
        if super::doc_tree::inline_target_text(artifact, &session.node_id).as_deref() == Some(self.text_draft.as_str()) {
            return None;
        }
        let range = egui::TextEdit::load_state(ctx, self.text_editor_id)?.cursor.char_range()?;
        let (low, high) = (range.primary.index.min(range.secondary.index), range.primary.index.max(range.secondary.index));
        let graphemes = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, low..high).filter(|range| range.start < range.end)?;
        let text = self.text_draft.chars().skip(low).take(high - low).filter(|c| *c != designllm_flow::OBJECT_REPLACEMENT).collect();
        Some((graphemes.start, graphemes.end, text))
    }

    /// Sends a paragraph key's change once its edit has ended. Returns the request's ticket, the revision it was sent
    /// against, and where the caret goes, or only where the caret goes when the key changes nothing; `None` when the
    /// document's paragraph is no longer the edited text.
    pub(super) fn send_paragraph_edit(&mut self, edit: &ParagraphEdit) -> Option<Result<(u64, u64, StoryTarget), StoryTarget>> {
        let artifact = self.artifact.as_ref()?;
        let ArtifactBody::Flow(body) = &artifact.body else { return None };
        if super::doc_tree::inline_target_text(artifact, &edit.paragraph_id).as_deref() != Some(edit.text.as_str()) {
            return None;
        }
        // A text box's paragraph finds its neighbours in the box (record 434).
        let boxed = super::story_box::parse_id(&edit.paragraph_id).and_then(|_| super::story_box::box_document(artifact, &edit.paragraph_id));
        let document = boxed.as_ref().unwrap_or(body);
        // A cut made over typing not yet sent is kept now that the typing is in (record 416).
        let mut kept_clip = None;
        let mut cut;
        let edit = match edit.key {
            ParagraphKey::Cut { start, end } if edit.kept.is_empty() => {
                let range = TextRange { paragraph_id: edit.paragraph_id.clone(), start, end };
                let mut clip = super::story_clip::clip_of(document, &[range])?;
                clip.artifact_id = Some(artifact.id.clone());
                cut = edit.clone();
                cut.kept = super::story_clip::keep_cut(&mut clip);
                kept_clip = Some(clip);
                &cut
            }
            _ => edit,
        };
        let tracking = self.tracks_changes();
        let (operations, target) = paragraph_change(document, &floats_of(artifact), edit, &|first, second| tracking && self.marks_deleted_between(document, first, second))?;
        if operations.is_empty() {
            return Some(Err(target));
        }
        if kept_clip.is_some() {
            self.story_clip = kept_clip;
        }
        let revision = self.context.as_ref()?.revision;
        let intents = super::kind_commands::intents_of(&operations);
        let ticket = self.enqueue_operations_for(operations, intents, super::state::PendingAction::Apply)?;
        Some(Ok((ticket, revision, target)))
    }

    /// Whether paragraph `second` goes on in the line where paragraph `first` ends, as the layout puts a paragraph after a mark
    /// deleted by a tracked change (word-layout-model.md §4.25; the mark may be the file's or a join's, 394): the caret boxes
    /// of `first`'s end and `second`'s start are on one drawn line at one place.
    fn marks_deleted_between(&self, document: &FlowDocument, first: &str, second: &str) -> bool {
        let Some(length) = grapheme_count(document, first) else { return false };
        let end = super::story_range::StoryPoint { paragraph_id: first.to_owned(), at: length };
        let start = super::story_range::StoryPoint { paragraph_id: second.to_owned(), at: 0 };
        match (self.story_point_box(&end), self.story_point_box(&start)) {
            (Some((page_a, line_a, box_a)), Some((page_b, line_b, box_b))) => {
                page_a == page_b && line_a.top == line_b.top && (box_a.x - box_b.x).abs() <= 12_700
            }
            _ => false,
        }
    }

    /// Whether the request `ticket` is still waiting for its reply.
    pub(super) fn request_pending(&self, ticket: u64) -> bool {
        self.pending.contains_key(&ticket)
    }
}
