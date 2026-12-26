//! Word's Review > Changes, one change at a time (record 493): 적용, 적용 안 함, 이전 and 다음.
//!
//! As Word 16 does it (measured, docs/office/word-review-model.md 8.3): 적용 and 적용 안 함 resolve the selected characters'
//! changes, or the change at the caret, and select the next change; with no change there they only select the next one. 다음
//! selects the first change from the selection's end on, 이전 the last one before its start, and both go round at the document's
//! ends.
//!
//! The document's text does not hold deleted text, so a deletion is a caret here. [`Reviewed`] remembers which change these
//! commands selected, and while the selection is still that one, the change is resolved by its id. Outside the body, a notice
//! identifies the change and the body selection stays empty.

use std::collections::HashMap;

use designllm_contracts::{ArtifactBody, FlowDocument, Operation, TextRange, DOCX_REVISIONS_KEY};
use eframe::egui::Context;
use serde_json::Value;

use super::inline_cell_nav::CellEditFollow;
use super::kind_commands::intents_of;
use super::state::PendingAction;
use super::story::body_paragraph_ids;
use super::story_caret::{StoryResolved, StoryTarget};
use super::story_range::StoryPoint;
use super::DesktopApp;

/// A place in the body: the paragraph's index and a grapheme.
type Place = (usize, u32);

/// The engine lists all stories in Word's ribbon order (model §6). Only body points are Flow coordinates.
struct Change {
    id: String,
    kind: String,
    text: String,
    story: String,
    author: String,
    body: Option<BodySpan>,
}

struct BodySpan {
    start: StoryPoint,
    end: StoryPoint,
    /// `start` and `end` in document order.
    at: (Place, Place),
}

/// The change these commands selected, with the selection they made for it.
#[derive(Clone, Debug)]
pub(super) struct Reviewed {
    artifact_id: String,
    revision: u64,
    id: String,
    focus: ReviewFocus,
}

#[derive(Clone, Debug)]
enum ReviewFocus {
    Body(StoryPoint, StoryPoint),
    /// The notice identifying the focused story until another selection takes its place.
    Outside(String),
}

/// What 적용, 이전 and 다음 start from: the selection when the command ran.
#[derive(Clone, Debug, Default)]
pub(super) struct ReviewFrom {
    /// The selected characters of each paragraph; one empty range is a caret, none is no selection in the text.
    ranges: Vec<TextRange>,
    /// The change the selection stands for (`Reviewed`), or the one the command names.
    change: Option<String>,
}

/// A step that waits for the paragraph's edit to end, or for the host's answer (`CellEditFollow::Review`).
#[derive(Clone, Debug)]
pub(super) enum ReviewStep {
    Resolve { accept: bool, from: ReviewFrom },
    Move { forward: bool, from: ReviewFrom },
    /// The change was sent as request `ticket` against `revision`: then the change `next`, or the first one from `from` on.
    Resolved { ticket: u64, revision: u64, from: ReviewFrom, next: Option<String> },
    /// Opens the selected change's paragraph. `pages` are the pages that may hold it (first, one past the last).
    Show { start: StoryPoint, end: StoryPoint, pages: (u32, u32), generation: u64 },
}

fn listed_changes(document: &FlowDocument, list: Option<&Value>) -> Vec<Change> {
    let order: HashMap<String, usize> = body_paragraph_ids(document).into_iter().enumerate().map(|(index, id)| (id, index)).collect();
    let point = |value: &Value| {
        let paragraph_id = value.get(0)?.as_str()?.to_owned();
        let at = u32::try_from(value.get(1)?.as_u64()?).ok()?;
        Some(((*order.get(&paragraph_id)?, at), StoryPoint { paragraph_id, at }))
    };
    let body_span = |change: &Value| {
        let (from, start) = point(change.get("start")?)?;
        let (to, end) = point(change.get("end")?)?;
        Some(BodySpan { start, end, at: (from, to) })
    };
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|change| {
            let field = |name: &str| change.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
            let story = field("story");
            let body = if story == "body" { body_span(change) } else { None };
            Some(Change { id: change.get("id")?.as_str()?.to_owned(), kind: field("kind"), text: field("text"), story, author: field("author"), body })
        })
        .collect()
}

fn change_notice(change: &Change) -> String {
    let story = match change.story.as_str() {
        "header" => "머리글",
        "footer" => "바닥글",
        "text_box" => "글상자",
        "footnote" => "각주",
        "endnote" => "미주",
        "comment" => "메모",
        "body" => "본문",
        _ => "기타 영역",
    };
    let kind = match change.kind.as_str() {
        "insertion" => "삽입",
        "deletion" => "삭제",
        "moved_from" => "이동 전",
        "moved_to" => "이동 후",
        "cell_insertion" => "셀 삽입",
        "cell_deletion" => "셀 삭제",
        "format" | "paragraph_format" | "section_format" | "table_format" | "numbering" => "서식",
        _ => "기타",
    };
    let author = change.author.trim();
    let author = if author.is_empty() { "작성자 미상".into() } else { super::truncate(author, 24) };
    let snippet = super::truncate(change.text.trim(), 48).replace(['\n', '\r', '\t'], " ");
    let label = format!("{story} 변경({kind}, {author})");
    if snippet.is_empty() { label } else { format!("{label}: \"{snippet}\"") }
}

/// Whether a selection from `start` to `end` touches the change: a caret touches the character after it.
fn touches(change: &Change, start: Place, end: Place) -> bool {
    let Some(body) = &change.body else { return false };
    let (from, to) = body.at;
    match (start == end, from == to) {
        (true, true) => from == start,
        (true, false) => from <= start && start < to,
        (false, true) => start < from && from < end,
        (false, false) => from < end && start < to,
    }
}

/// The change to select after (`forward`) or before the selection from `start` to `end`, which is the change `current` when these
/// commands made it.
fn neighbour(changes: &[Change], current: Option<usize>, start: Place, end: Place, forward: bool) -> Option<usize> {
    let last = changes.len().checked_sub(1)?;
    Some(match (current, forward) {
        (Some(index), true) => if index == last { 0 } else { index + 1 },
        (Some(index), false) => index.checked_sub(1).unwrap_or(last),
        (None, true) => changes.iter().position(|change| change.body.as_ref().is_none_or(|body| body.at.0 >= end)).unwrap_or(0),
        (None, false) => changes.iter().rposition(|change| change.body.as_ref().is_some_and(|body| body.at.0 < start)).unwrap_or(last),
    })
}

impl DesktopApp {
    fn review_changes(&self) -> Vec<Change> {
        let Some(artifact) = self.artifact.as_ref() else { return Vec::new() };
        let ArtifactBody::Flow(document) = &artifact.body else { return Vec::new() };
        listed_changes(document, artifact.native.as_ref().and_then(|native| native.preserved.get(DOCX_REVISIONS_KEY)))
    }

    /// Whether there is an individual change to go to (이전, 다음, 적용 and 적용 안 함 are on).
    pub(super) fn has_review_changes(&self) -> bool {
        let list = self.artifact.as_ref().and_then(|artifact| artifact.native.as_ref()).and_then(|native| native.preserved.get(DOCX_REVISIONS_KEY));
        list.and_then(Value::as_array).is_some_and(|changes| !changes.is_empty())
    }

    /// The id of the document's first tracked change.
    #[cfg(test)]
    pub(super) fn first_revision(&self) -> String {
        self.review_changes().first().expect("a tracked change").id.clone()
    }

    /// A new selection cancels the outside focus. Keep any later notice (e.g. a save error).
    pub(super) fn leave_outside_review(&mut self) {
        let Some(Reviewed { focus: ReviewFocus::Outside(text), .. }) = &self.reviewed else { return };
        if self.notices.current(std::time::Instant::now()).is_some_and(|notice| notice.text == *text) {
            self.notices.clear_transient();
        }
        self.reviewed = None;
    }

    /// The selection the next review command starts from.
    fn review_from(&self) -> ReviewFrom {
        let ranges = match self.selected_paragraphs().is_empty() {
            false => self.story_text_ranges(),
            true => {
                let selection = self.local_selection.as_ref().or(self.context.as_ref().map(|context| &context.selection));
                self.edited_selection().or_else(|| selection.and_then(|selection| selection.text_range.clone())).into_iter().collect()
            }
        };
        let (Some(reviewed), Some(active)) = (self.reviewed.as_ref(), self.active.as_ref()) else { return ReviewFrom { ranges, change: None } };
        let selected = match &reviewed.focus {
            ReviewFocus::Body(start, end) => ranges.first().zip(ranges.last()).is_some_and(|(first, last)| {
                (first.paragraph_id.as_str(), first.start) == (start.paragraph_id.as_str(), start.at)
                    && (last.paragraph_id.as_str(), last.end) == (end.paragraph_id.as_str(), end.at)
            }),
            ReviewFocus::Outside(_) => ranges.is_empty(),
        };
        let current = selected && active.id == reviewed.artifact_id && active.revision == reviewed.revision;
        ReviewFrom { ranges, change: current.then(|| reviewed.id.clone()) }
    }

    /// The characters selected in the paragraph being edited. The window's selection has only the caret of the edit's last change.
    fn edited_selection(&self) -> Option<TextRange> {
        self.edit_selection(self.exit_ctx.as_ref()?)
    }

    /// The characters selected in the paragraph being edited, from the editor's state in `ctx`.
    pub(super) fn edit_selection(&self, ctx: &Context) -> Option<TextRange> {
        let session = self.inline_text_edit.as_ref()?;
        let cursor = eframe::egui::TextEdit::load_state(ctx, self.text_editor_id)?.cursor.char_range()?;
        let (one, other) = (cursor.primary.index, cursor.secondary.index);
        let range = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, one.min(other)..one.max(other))?;
        Some(TextRange { paragraph_id: session.node_id.clone(), start: range.start, end: range.end })
    }

    /// `doc.revision`: accepts or rejects the change `revision_id`, else the selection's, and selects the next one.
    pub(super) fn resolve_revision(&mut self, accept: bool, revision_id: Option<String>) -> Result<(), String> {
        let mut from = self.review_from();
        if let Some(id) = revision_id {
            from.change = Some(id);
        } else if !self.has_review_changes() {
            return Err("문서에 변경 내용이 없습니다".into());
        }
        self.start_review(ReviewStep::Resolve { accept, from })
    }

    /// `doc.revision_next` and `doc.revision_previous`: selects the change after or before the selection.
    pub(super) fn move_to_revision(&mut self, forward: bool) -> Result<(), String> {
        if !self.has_review_changes() {
            return Err("문서에 변경 내용이 없습니다".into());
        }
        let from = self.review_from();
        self.start_review(ReviewStep::Move { forward, from })
    }

    /// Runs `step` now, or once the paragraph's edit has ended.
    fn start_review(&mut self, step: ReviewStep) -> Result<(), String> {
        let Some(artifact_id) = self.active.as_ref().map(|active| active.id.clone()) else { return Err("작업물을 아직 읽는 중입니다".into()) };
        self.finish_inline_text_edit();
        let ready = self.inline_text_edit.is_none() && self.synced_revision(&artifact_id).is_some();
        let step = if ready { self.review_step(None, step)?.map(|(step, _)| step) } else { Some(step) };
        if let (Some(step), Some(ctx)) = (step, self.exit_ctx.clone()) {
            self.set_cell_follow(&ctx, CellEditFollow::Review { artifact_id, step });
        }
        Ok(())
    }

    /// Does one step of a review command. The step to do on a later frame, if any, and whether this one got further.
    pub(super) fn review_step(&mut self, ctx: Option<&Context>, step: ReviewStep) -> Result<Option<(ReviewStep, bool)>, String> {
        let changes = self.review_changes();
        let order = |app: &Self| -> HashMap<String, usize> {
            match app.artifact.as_ref().map(|artifact| &artifact.body) {
                Some(ArtifactBody::Flow(document)) => body_paragraph_ids(document).into_iter().enumerate().map(|(index, id)| (id, index)).collect(),
                _ => HashMap::new(),
            }
        };
        // The selection in document order: its start and its end; the document's start without one.
        let span = |app: &Self, from: &ReviewFrom| -> Option<(Place, Place)> {
            let (Some(first), Some(last)) = (from.ranges.first(), from.ranges.last()) else { return Some(((0, 0), (0, 0))) };
            let order = order(app);
            Some(((*order.get(&first.paragraph_id)?, first.start), (*order.get(&last.paragraph_id)?, last.end)))
        };
        match step {
            ReviewStep::Move { forward, from } => {
                let (start, end) = span(self, &from).unwrap_or_default();
                let current = from.change.as_ref().and_then(|id| changes.iter().position(|change| change.id == *id));
                Ok(neighbour(&changes, current, start, end, forward).and_then(|index| self.select_change(&changes[index])))
            }
            ReviewStep::Resolve { accept, from } => {
                let (start, end) = span(self, &from).ok_or("본문에서 변경 내용을 고르세요")?;
                let current = from.change.as_ref().and_then(|id| changes.iter().position(|change| change.id == *id));
                let next = neighbour(&changes, current, start, end, true).map(|index| &changes[index]);
                if from.change.is_none() && (from.ranges.is_empty() || !changes.iter().any(|change| touches(change, start, end))) {
                    // Word: with no change at the caret the command only goes to the next one.
                    return Ok(next.and_then(|change| self.select_change(change)));
                }
                // The change that follows a resolved change; after a selection, the rest of a change cut by it comes first.
                let next = next.filter(|change| from.change.as_ref().is_some_and(|id| change.id != *id)).map(|change| change.id.clone());
                let operation = match &from.change {
                    Some(id) => Operation::ResolveRevision { accept, revision_id: Some(id.clone()), ranges: Vec::new() },
                    None => Operation::ResolveRevision { accept, revision_id: None, ranges: from.ranges.clone() },
                };
                let revision = self.active.as_ref().map_or(0, |active| active.revision);
                let operations = vec![operation];
                let intents = intents_of(&operations);
                let ticket = self.enqueue_operations_for(operations, intents, PendingAction::Apply).ok_or("작업물을 아직 읽는 중입니다")?;
                Ok(Some((ReviewStep::Resolved { ticket, revision, from, next }, true)))
            }
            ReviewStep::Resolved { ticket, .. } if self.request_pending(ticket) => Ok(Some((step, false))),
            ReviewStep::Resolved { revision, from, next, .. } => {
                let resolved = self.active.as_ref().is_some_and(|active| active.revision > revision);
                if resolved && !changes.is_empty() {
                    let named = next.and_then(|id| changes.iter().position(|change| change.id == id));
                    let index = named.or_else(|| neighbour(&changes, None, (0, 0), span(self, &from)?.0, true)).unwrap_or(0);
                    return Ok(self.select_change(&changes[index]));
                }
                // Refused, or no change left: the selection stays where it was.
                let known = order(self);
                let kept = from.ranges.first().zip(from.ranges.last()).filter(|(first, last)| {
                    known.contains_key(&first.paragraph_id) && known.contains_key(&last.paragraph_id)
                });
                Ok(kept.map(|(first, last)| {
                    let start = StoryPoint { paragraph_id: first.paragraph_id.clone(), at: first.start };
                    let end = if resolved { start.clone() } else { StoryPoint { paragraph_id: last.paragraph_id.clone(), at: last.end } };
                    (ReviewStep::Show { start, end, pages: (0, u32::MAX), generation: self.selection_generation }, true)
                }))
            }
            // The user may have moved to another story while a body page was being drawn.
            ReviewStep::Show { generation, .. } if generation != self.selection_generation => Ok(None),
            ReviewStep::Show { start, end, pages, generation } => {
                let Some(ctx) = ctx else { return Ok(Some((ReviewStep::Show { start, end, pages, generation }, false))) };
                let near_page = match self.find_story_page(&end.paragraph_id, pages) {
                    Some(Ok(page)) => page,
                    Some(Err(left)) => return Ok(Some((ReviewStep::Show { start, end, pages: left, generation }, left != pages))),
                    None => return Ok(None),
                };
                let target = StoryTarget::Paragraph { paragraph_id: end.paragraph_id.clone(), at: Some(end.at), near_page };
                match self.resolve_story_target(&target) {
                    StoryResolved::Begin { page_index, caret, .. } => {
                        self.set_story_range(ctx, start, end, page_index);
                        self.focus_page(page_index);
                        self.reveal_story_caret(page_index, caret);
                        Ok(None)
                    }
                    StoryResolved::Wait(_) => Ok(Some((ReviewStep::Show { start, end, pages, generation }, false))),
                    StoryResolved::Drop => Ok(None),
                }
            }
        }
    }

    /// Selects `change` and says what it is when the page does not show it; the step that opens its paragraph.
    fn select_change(&mut self, change: &Change) -> Option<(ReviewStep, bool)> {
        let focus = match &change.body {
            Some(body) => {
                self.select_story(body.start.clone(), body.end.clone());
                ReviewFocus::Body(body.start.clone(), body.end.clone())
            }
            None => {
                self.story_range = None;
                self.select_clear();
                let text = change_notice(change);
                self.notices.info(text.clone(), std::time::Instant::now());
                ReviewFocus::Outside(text)
            }
        };
        self.reviewed = self.active.as_ref().map(|active| Reviewed {
            artifact_id: active.id.clone(),
            revision: active.revision,
            id: change.id.clone(),
            focus,
        });
        let body = change.body.as_ref()?;
        let name = match change.kind.as_str() {
            "deletion" | "moved_from" => Some(format!("{}: {}", crate::i18n::tr("삭제한 글"), change.text.trim_end_matches('\n'))),
            "format" | "paragraph_format" | "section_format" | "table_format" | "numbering" => Some(crate::i18n::tr("서식 변경").to_string()),
            "cell_insertion" => Some(crate::i18n::tr("삽입한 셀").to_string()),
            "cell_deletion" => Some(crate::i18n::tr("삭제한 셀").to_string()),
            _ => None,
        };
        if let Some(name) = name {
            self.notices.info(name, std::time::Instant::now());
        }
        Some((ReviewStep::Show { start: body.start.clone(), end: body.end.clone(), pages: (0, u32::MAX), generation: self.selection_generation }, true))
    }

    /// The drawn page that holds the body paragraph `id`. Until it is drawn, `pages` (first, one past the last) narrowed by the
    /// paragraphs on the pages drawn so far, the likeliest of them asked for. `None` when no page holds the paragraph.
    fn find_story_page(&mut self, id: &str, pages: (u32, u32)) -> Option<Result<u32, (u32, u32)>> {
        let Some(ArtifactBody::Flow(document)) = self.artifact.as_ref().map(|artifact| &artifact.body) else { return None };
        let order: HashMap<String, usize> = body_paragraph_ids(document).into_iter().enumerate().map(|(index, id)| (id, index)).collect();
        let wanted = *order.get(id)?;
        let count = self.page_sizes().len() as u32;
        let (mut first, mut end) = (pages.0, pages.1.min(count));
        let mut behind = None;
        for (index, page) in self.current_pages() {
            if page.frames.contains_key(id) {
                return Some(Ok(index));
            }
            let held = page.frames.keys().filter_map(|id| order.get(id).copied());
            let (low, high) = held.fold((usize::MAX, None), |(low, high), at| (low.min(at), high.max(Some(at))));
            match high {
                Some(high) if high < wanted => {
                    first = first.max(index + 1);
                    behind = Some((index, high));
                }
                Some(_) if low > wanted => end = end.min(index),
                // The page shows no paragraph of the body, or the paragraph has no place of its own: another page may.
                _ if index == first => first += 1,
                _ if index + 1 == end => end -= 1,
                _ => {}
            }
        }
        if first >= end {
            return None;
        }
        // As many paragraphs a page as on the pages before.
        let guess = match behind {
            Some((page, high)) => page + 1 + ((wanted - high) * (page as usize + 1) / (high + 1)) as u32,
            None => first,
        };
        let page = guess.clamp(first, end - 1);
        self.request_story_page(page);
        Some(Err((first, end)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(id: &str, start: Place, end: Place) -> Change {
        let point = |place: Place| StoryPoint { paragraph_id: format!("p{}", place.0), at: place.1 };
        let body = Some(BodySpan { start: point(start), end: point(end), at: (start, end) });
        Change { id: id.into(), kind: "insertion".into(), text: String::new(), story: "body".into(), author: String::new(), body }
    }

    /// Word's steps on G22 (docs/office/word-review-one.jsonl, `walk`): changes at 2–5, 10–13 and 18–23 of one paragraph.
    #[test]
    fn next_and_previous_go_where_word_goes() {
        let changes = [change("a", (0, 2), (0, 5)), change("b", (0, 10), (0, 13)), change("c", (0, 18), (0, 23))];
        for (start, end, next, previous) in [
            (0, 0, 0, 2), (2, 2, 0, 2), (3, 3, 1, 0), (2, 5, 1, 2), (5, 5, 1, 0), (7, 7, 1, 0),
            (10, 10, 1, 0), (11, 11, 2, 1), (10, 13, 2, 0), (18, 23, 0, 1), (24, 24, 0, 2),
        ] {
            assert_eq!(neighbour(&changes, None, (0, start), (0, end), true), Some(next), "next from {start}-{end}");
            assert_eq!(neighbour(&changes, None, (0, start), (0, end), false), Some(previous), "previous from {start}-{end}");
        }
        assert_eq!(neighbour(&[], None, (0, 0), (0, 0), true), None);
    }

    /// A deletion and the insertion after it start at one place: the change selected last tells them apart.
    #[test]
    fn the_change_selected_last_is_passed() {
        let changes = [change("del", (0, 2), (0, 2)), change("ins", (0, 2), (0, 5))];
        let at = (0, 2);
        assert_eq!(neighbour(&changes, None, at, at, true), Some(0));
        assert_eq!(neighbour(&changes, Some(0), at, at, true), Some(1));
        assert_eq!(neighbour(&changes, Some(1), at, (0, 5), true), Some(0));
        assert_eq!(neighbour(&changes, Some(1), at, (0, 5), false), Some(0));
        assert_eq!(neighbour(&changes, Some(0), at, at, false), Some(1));
    }

    #[test]
    fn a_caret_beyond_the_body_changes_enters_other_stories_in_ribbon_order() {
        let mut changes = vec![change("document:1", (0, 2), (0, 3))];
        let list = serde_json::json!([
            {"id":"header1:1", "story":"header", "start":["word/header1.xml#p0", 0], "end":["word/header1.xml#p0", 2]},
            {"id":"endnotes:1", "story":"endnote"}
        ]);
        changes.extend(listed_changes(&FlowDocument::default(), Some(&list)));
        assert_eq!(neighbour(&changes, None, (0, 4), (0, 4), true), Some(1));
        assert_eq!(neighbour(&changes, None, (0, 0), (0, 0), false), Some(2));
        assert_eq!(neighbour(&changes, Some(2), (0, 0), (0, 0), true), Some(0));
        assert!(!touches(&changes[1], (0, 0), (0, 4)));
    }

    #[test]
    fn a_revision_in_a_comment_is_identified_even_without_body_coordinates() {
        let list = serde_json::json!([{"id":"comments:1", "story":"comment", "kind":"insertion", "text":"확인"}]);
        let changes = listed_changes(&FlowDocument::default(), Some(&list));
        assert_eq!(change_notice(&changes[0]), "메모 변경(삽입, 작성자 미상): \"확인\"");
    }

    #[test]
    fn a_caret_touches_the_character_after_it() {
        let insertion = change("ins", (0, 2), (0, 5));
        assert!(touches(&insertion, (0, 2), (0, 2)) && touches(&insertion, (0, 4), (0, 4)) && !touches(&insertion, (0, 5), (0, 5)));
        assert!(touches(&insertion, (0, 4), (1, 0)) && !touches(&insertion, (0, 5), (0, 8)) && !touches(&insertion, (0, 0), (0, 2)));
        let deletion = change("del", (0, 2), (0, 2));
        assert!(touches(&deletion, (0, 2), (0, 2)) && touches(&deletion, (0, 1), (0, 3)) && !touches(&deletion, (0, 2), (0, 5)));
    }
}
