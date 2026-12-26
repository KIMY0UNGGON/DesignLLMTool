//! The caret across a Word document's paragraphs (record 385), as Word moves it:
//!
//! - Left at a paragraph's start goes to the end of the paragraph before it, Right at its end to the start of the next one;
//!   Ctrl+Left and Ctrl+Right do the same at those edges (measured, `tests/word-oracle/story_word_moves.py`).
//! - Up on the editor's first row and Down on its last go to the line above or below on the laid-out page, at the same x
//!   (kept over a run of Up and Down), into table cells and out of them, and onto the page before or after.
//! - Ctrl+Home and Ctrl+End go to the start and the end of the body; PageUp and PageDown scroll one screen and put the caret
//!   on the line at the same place of the screen.
//! - Home, End, Ctrl+Left and Ctrl+Right inside a paragraph, and Up and Down between its rows, stay the editor's.
//!
//! The paragraph edit ends, and the edit of the paragraph the caret lands on opens once the board shows the current revision
//! (`CellEditFollow::Story`, the follow-up of `inline_cell_nav`). The keys typed meanwhile go to it. The caret is scrolled
//! into view after each key.
//!
//! Lines and x come from the page's source map (its text regions and grapheme boxes), so they are Word's lines, not the
//! editor's. Only the body's paragraphs take the caret: headers and footers are passed over.

use std::collections::{BTreeMap, HashMap, HashSet};

use designllm_contracts::{ArtifactBody, FlowBlock, FlowDocument, Rect as EmuRect, RenderPage};
use eframe::egui::{self, Context, Pos2, Rect, Vec2};

use super::{inline_cell_nav::CellEditFollow, story::body_paragraph_ids, DesktopApp};

/// Where a caret that leaves the edited paragraph lands, worked out once the edit has ended.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum StoryTarget {
    /// The paragraph, the caret at grapheme `at` (`None`: its end), on a drawn page that holds it; `near_page` is asked
    /// for while no drawn page does.
    Paragraph { paragraph_id: String, at: Option<u32>, near_page: u32 },
    /// The line of page `page_index` from (`x`, `y`) (page EMU): the nearest one below `y` (`toward` `Some(true)`), above it
    /// (`Some(false)`) or around it (`None`), the caret at `x`. With no such line the page after (or before) is looked at.
    Line { page_index: u32, x: i64, y: i64, toward: Option<bool> },
}

/// What a story follow-up can do on this frame.
pub(super) enum StoryResolved {
    /// Open the paragraph on the page with the caret at the grapheme; `caret` is its box on the page, to scroll to.
    Begin { paragraph_id: String, page_index: u32, at: u32, caret: Option<EmuRect> },
    /// The page it needs is not drawn yet (it has been asked for): try again with this target.
    Wait(StoryTarget),
    /// Nowhere to go.
    Drop,
}

/// A caret key that may leave the edited paragraph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StoryKey {
    Left,
    Right,
    Up,
    Down,
    DocStart,
    DocEnd,
    PageUp,
    PageDown,
}

/// The key, and whether Shift is held (the key then extends the selection, records 387 and 388).
fn story_key(event: &egui::Event) -> Option<(StoryKey, bool)> {
    let egui::Event::Key { key, pressed: true, modifiers, .. } = event else { return None };
    if modifiers.alt {
        return None;
    }
    let key = match (key, modifiers.ctrl || modifiers.command) {
        (egui::Key::ArrowLeft, _) => StoryKey::Left,
        (egui::Key::ArrowRight, _) => StoryKey::Right,
        (egui::Key::ArrowUp, false) => StoryKey::Up,
        (egui::Key::ArrowDown, false) => StoryKey::Down,
        (egui::Key::Home, true) => StoryKey::DocStart,
        (egui::Key::End, true) => StoryKey::DocEnd,
        (egui::Key::PageUp, false) => StoryKey::PageUp,
        (egui::Key::PageDown, false) => StoryKey::PageDown,
        _ => return None,
    };
    Some((key, modifiers.shift))
}

/// One laid-out line of a paragraph on a page (page EMU): its box and its graphemes' boxes by logical index.
#[derive(Clone, Debug)]
pub(super) struct TextLine {
    pub(super) paragraph_id: String,
    pub(super) top: i64,
    pub(super) bottom: i64,
    pub(super) left: i64,
    pub(super) right: i64,
    /// The first logical grapheme of the line (an empty line's place).
    pub(super) start: u32,
    pub(super) graphemes: Vec<(u32, EmuRect)>,
}

/// The text lines of `page` whose paragraph `keep` takes, in the page's order. A line is the source regions of one
/// paragraph at one top and height (one region per run on it).
pub(super) fn page_lines(page: &RenderPage, keep: impl Fn(&str) -> bool) -> Vec<TextLine> {
    let mut lines: Vec<TextLine> = Vec::new();
    for region in &page.source_map {
        let Some(range) = region.logical_range.as_ref().filter(|range| keep(&range.paragraph_id)) else { continue };
        let b = region.bounds;
        let (top, bottom) = (b.y, b.y.saturating_add(b.height));
        let at = lines.iter().position(|line| line.paragraph_id == range.paragraph_id && line.top == top && line.bottom == bottom);
        let line = match at {
            Some(at) => &mut lines[at],
            None => {
                lines.push(TextLine { paragraph_id: range.paragraph_id.clone(), top, bottom, left: b.x, right: b.x, start: range.start, graphemes: Vec::new() });
                lines.last_mut().expect("just pushed")
            }
        };
        line.left = line.left.min(b.x);
        line.right = line.right.max(b.x.saturating_add(b.width));
        line.start = line.start.min(range.start);
        for (offset, rect) in region.grapheme_rects.iter().enumerate() {
            line.graphemes.push((range.start + offset as u32, *rect));
        }
    }
    for line in &mut lines {
        line.graphemes.sort_by_key(|(index, _)| *index);
    }
    lines
}

/// The caret index on `line` nearest `x`: before the first grapheme whose middle is right of `x`, else after the last.
pub(super) fn grapheme_at(line: &TextLine, x: i64) -> u32 {
    line.graphemes.iter().find(|(_, rect)| x < rect.x + rect.width / 2).map(|(index, _)| *index)
        .or_else(|| line.graphemes.last().map(|(index, _)| index + 1))
        .unwrap_or(line.start)
}

/// The caret box at grapheme `at` on `line` (zero width), if the line holds that place.
pub(super) fn caret_box(line: &TextLine, at: u32) -> Option<EmuRect> {
    let height = line.bottom - line.top;
    if let Some((_, rect)) = line.graphemes.iter().find(|(index, _)| *index == at) {
        return Some(EmuRect { x: rect.x, y: line.top, width: 0, height });
    }
    if let Some((_, rect)) = line.graphemes.iter().find(|(index, _)| *index + 1 == at) {
        return Some(EmuRect { x: rect.x + rect.width, y: line.top, width: 0, height });
    }
    (line.graphemes.is_empty() && line.start == at).then_some(EmuRect { x: line.left, y: line.top, width: 0, height })
}

/// The table cell each paragraph of the body is in (the innermost one), by paragraph id.
pub(super) fn paragraph_cells(document: &FlowDocument) -> HashMap<String, String> {
    fn walk(blocks: &[FlowBlock], cell: Option<&str>, out: &mut HashMap<String, String>) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => {
                    if let Some(cell) = cell {
                        out.insert(p.id.clone(), cell.to_owned());
                    }
                }
                FlowBlock::Table(table) => table.rows.iter().flatten().for_each(|c| walk(&c.blocks, Some(&c.id), out)),
                FlowBlock::Image(_) | FlowBlock::Opaque { .. } => {}
            }
        }
    }
    let mut out = HashMap::new();
    document.sections.iter().for_each(|section| walk(&section.blocks, None, &mut out));
    out
}

/// The line toward `y` from (`x`, `y`) (see `StoryTarget::Line`). Lines whose column spans `x` come first (a table cell's
/// paragraph: the cell's frame; else the paragraph's frame), then the nearest in height, then in width. `cells` maps a
/// paragraph to its table cell (`paragraph_cells`).
pub(super) fn line_toward<'a>(
    lines: &'a [TextLine],
    frames: &BTreeMap<String, EmuRect>,
    cells: &HashMap<String, String>,
    x: i64,
    y: i64,
    toward: Option<bool>,
) -> Option<&'a TextLine> {
    lines
        .iter()
        .filter(|line| match toward {
            Some(true) => line.top >= y,
            Some(false) => line.bottom <= y,
            None => true,
        })
        .min_by_key(|line| {
            let column = cells.get(&line.paragraph_id).and_then(|cell| frames.get(cell)).or_else(|| frames.get(&line.paragraph_id));
            let (left, right) = column.map_or((line.left, line.right), |frame| (frame.x, frame.x + frame.width));
            let outside = if x < left { left - x } else if x > right { x - right } else { 0 };
            let vertical = match toward {
                Some(true) => line.top - y,
                Some(false) => y - line.bottom,
                None if (line.top..line.bottom).contains(&y) => 0,
                None => (line.top - y).abs().min((line.bottom - y).abs()),
            };
            (outside > 0, vertical, outside, line.top)
        })
}

/// The body's paragraphs the caret can enter, in document order: all of them, those with pictures, fields, links and note
/// references too (record 410).
fn editable_body_paragraphs(document: &FlowDocument) -> Vec<String> {
    body_paragraph_ids(document)
}

impl DesktopApp {
    /// The current drawn pages of the shown document, by index.
    pub(super) fn current_pages(&self) -> Vec<(u32, &super::board::PageTexture)> {
        let Some(active) = self.active.as_ref() else { return Vec::new() };
        let mut pages: Vec<_> = self
            .page_textures
            .iter()
            .filter(|(_, page)| page.artifact_id == active.id && page.revision == active.revision && !page.snapshot_id.is_empty())
            .map(|(index, page)| (*index, page))
            .collect();
        pages.sort_by_key(|(index, _)| *index);
        pages
    }

    /// The body's paragraphs that take the caret, as a set for the page lines.
    pub(super) fn story_paragraph_set(&self) -> Option<HashSet<String>> {
        let ArtifactBody::Flow(document) = &self.artifact.as_ref()?.body else { return None };
        Some(editable_body_paragraphs(document).into_iter().collect())
    }

    /// A Word paragraph edit's key that moves the caret out of the paragraph, taken out of `input` before the editor sees
    /// it, as a table cell's leaving key is (`take_inline_cell_navigation`): one per frame and only as the frame's first key;
    /// a later caret key waits for the next frame with the keys after it, and the keys after a taken key are held for the
    /// paragraph it opens. Returns whether the edit is ending.
    pub(super) fn take_story_caret_move(&mut self, ctx: &Context, input: &mut egui::RawInput) -> bool {
        let Some(session) = self.inline_text_edit.as_ref() else { return false };
        if !super::story::story_kind(session.kind) || session.reservation_node_ids.len() > 1 || session.composing
            || session.conflict.is_some() || self.text_adapter.is_ime_active()
        {
            return false;
        }
        let (artifact_id, page_index, paragraph_id) = (session.artifact_id.clone(), session.page_index, session.node_id.clone());
        if input.events.iter().any(|event| matches!(event, egui::Event::PointerButton { pressed: true, .. })) {
            self.story_goal_x = None;
        }
        let Some(first_key) = input.events.iter().position(super::inline_cell_nav::is_keyboard) else { return false };
        // Whatever the key, the caret is shown after it (`reveal_story_caret_in_editor`).
        self.story_reveal = true;
        if let Some(later) = input.events.iter().enumerate().skip(first_key + 1).find(|(_, event)| story_key(event).is_some()).map(|(index, _)| index) {
            let tail = input.events.split_off(later);
            let (keys, rest): (Vec<_>, Vec<_>) = tail.into_iter().partition(super::inline_cell_nav::is_keyboard);
            input.events.extend(rest);
            self.cell_nav_replay(keys);
        }
        let Some((key, extend)) = story_key(&input.events[first_key]) else {
            self.story_goal_x = None;
            return false;
        };
        // A selection does not grow out of a text box's paragraph (record 434): the editor's own move.
        if extend && super::story_box::parse_id(&paragraph_id).is_some() {
            return false;
        }
        if !matches!(key, StoryKey::Up | StoryKey::Down | StoryKey::PageUp | StoryKey::PageDown) {
            self.story_goal_x = None;
        }
        let Some((caret, anchor)) = egui::TextEdit::load_state(ctx, self.text_editor_id)
            .and_then(|state| state.cursor.char_range())
            .map(|range| (range.primary.index, range.secondary.index))
        else {
            return false;
        };
        let chars = self.text_draft.chars().count();
        let (first_row, last_row) = self.text_adapter.caret_row_edges(caret).unwrap_or_else(|| {
            let split = self.text_draft.char_indices().nth(caret).map_or(self.text_draft.len(), |(byte, _)| byte);
            (!self.text_draft[..split].contains('\n'), !self.text_draft[split..].contains('\n'))
        });
        // With Shift the selection grows from the caret, whatever is selected; without it a selection first collapses.
        let collapsed = caret == anchor || extend;
        let leaves = match key {
            StoryKey::Left => collapsed && caret == 0,
            StoryKey::Right => collapsed && caret >= chars,
            StoryKey::Up => first_row,
            StoryKey::Down => last_row,
            StoryKey::DocStart | StoryKey::DocEnd | StoryKey::PageUp | StoryKey::PageDown => true,
        };
        if !leaves {
            return false;
        }
        let grapheme = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, caret..caret).map_or(0, |range| range.start);
        let target = self.story_target(key, &paragraph_id, page_index, grapheme);
        if key == StoryKey::Down && !extend && target.as_ref().is_none_or(|target| matches!(self.resolve_story_target(target), StoryResolved::Drop)) {
            let end = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, chars..chars).map_or(0, |r| r.start);
            self.text_adapter.set_caret_at_grapheme(ctx, self.text_editor_id, &self.text_draft, Some(end));
            input.events.remove(first_key);
            return true;
        }
        let Some(target) = target else { return false };
        if let StoryTarget::Paragraph { paragraph_id: target, .. } = &target {
            // Ctrl+Home in the first paragraph, Ctrl+End in the last: the editor's own move.
            if *target == paragraph_id {
                return false;
            }
        }
        let rest = input.events.split_off(first_key + 1);
        input.events.pop();
        let (keys, pointer): (Vec<_>, Vec<_>) = rest.into_iter().partition(super::inline_cell_nav::is_keyboard);
        input.events.extend(pointer);
        if extend {
            let anchor = crate::grapheme::scalar_range_to_grapheme_range(&self.text_draft, anchor..anchor).map_or(0, |range| range.start);
            let anchor = super::story_range::StoryPoint { paragraph_id: paragraph_id.clone(), at: anchor };
            self.set_cell_follow(ctx, CellEditFollow::StoryExtend { artifact_id, anchor, target });
        } else {
            self.set_cell_follow(ctx, CellEditFollow::Story { artifact_id, target });
        }
        self.hold_keys(keys);
        self.finish_inline_text_edit();
        true
    }

    /// Where `key` takes the caret at grapheme `at` of `paragraph_id` (edited on `page_index`). `None` when it goes nowhere
    /// (Left in the body's first paragraph, Down on its last line).
    fn story_target(&mut self, key: StoryKey, paragraph_id: &str, page_index: u32, at: u32) -> Option<StoryTarget> {
        // In a text box the caret goes among the box's paragraphs and stays in the box, as in Word (record 434).
        if super::story_box::parse_id(paragraph_id).is_some() {
            let order = super::story_box::box_order(self.artifact.as_ref()?, paragraph_id)?;
            let here = order.iter().position(|id| id == paragraph_id)?;
            let target = |id: &String, at: Option<u32>| StoryTarget::Paragraph { paragraph_id: id.clone(), at, near_page: page_index };
            return match key {
                StoryKey::Left | StoryKey::Up => Some(target(order.get(here.checked_sub(1)?)?, None)),
                StoryKey::Right | StoryKey::Down => Some(target(order.get(here + 1)?, Some(0))),
                StoryKey::DocStart => Some(target(order.first()?, Some(0))),
                StoryKey::DocEnd => Some(target(order.last()?, None)),
                StoryKey::PageUp | StoryKey::PageDown => None,
            };
        }
        let ArtifactBody::Flow(document) = &self.artifact.as_ref()?.body else { return None };
        let order = editable_body_paragraphs(document);
        let here = order.iter().position(|id| id == paragraph_id);
        let last_page = (self.page_sizes().len() as u32).saturating_sub(1);
        match key {
            StoryKey::Left => {
                let before = order.get(here?.checked_sub(1)?)?.clone();
                Some(StoryTarget::Paragraph { paragraph_id: before, at: None, near_page: page_index })
            }
            StoryKey::Right => {
                let after = order.get(here? + 1)?.clone();
                Some(StoryTarget::Paragraph { paragraph_id: after, at: Some(0), near_page: page_index })
            }
            StoryKey::DocStart => Some(StoryTarget::Paragraph { paragraph_id: order.first()?.clone(), at: Some(0), near_page: 0 }),
            StoryKey::DocEnd => Some(StoryTarget::Paragraph { paragraph_id: order.last()?.clone(), at: None, near_page: last_page }),
            StoryKey::Up | StoryKey::Down => {
                let down = key == StoryKey::Down;
                // The paragraph's first line (Up) or last line (Down) on the drawn pages.
                let mut edge: Option<(u32, TextLine)> = None;
                for (index, page) in self.current_pages() {
                    for line in page_lines(&page.page, |id| id == paragraph_id) {
                        let better = edge.as_ref().is_none_or(|(at_page, kept)| {
                            if down { (index, line.top) > (*at_page, kept.top) } else { (index, line.top) < (*at_page, kept.top) }
                        });
                        if better {
                            edge = Some((index, line));
                        }
                    }
                }
                let (edge_page, edge_line) = edge?;
                let x = match self.story_goal_x {
                    Some(x) => x,
                    None => {
                        let pages = self.current_pages();
                        let x = pages
                            .iter()
                            .flat_map(|(_, page)| page_lines(&page.page, |id| id == paragraph_id))
                            .find_map(|line| caret_box(&line, at))
                            .map_or(edge_line.left, |caret| caret.x);
                        self.story_goal_x = Some(x);
                        x
                    }
                };
                let slack = (edge_line.bottom - edge_line.top) / 4;
                let y = if down { edge_line.bottom - slack } else { edge_line.top + slack };
                Some(StoryTarget::Line { page_index: edge_page, x, y, toward: Some(down) })
            }
            StoryKey::PageUp | StoryKey::PageDown => {
                let board = self.board_rect?;
                let rects = self.toolbox_page_rects()?;
                let sizes = self.page_sizes();
                // The caret on the screen: its box on the page, else the middle of the board.
                let caret = self.current_pages().iter().find_map(|(index, page)| {
                    let line = page_lines(&page.page, |id| id == paragraph_id).into_iter().find(|line| caret_box(line, at).is_some())?;
                    let caret = caret_box(&line, at)?;
                    let (_, rect) = rects.iter().find(|(page, _)| page == index)?;
                    Some(super::page_to_screen(caret, page.page.size, *rect).center())
                }).unwrap_or(board.center());
                let step = if key == StoryKey::PageDown { board.height() } else { -board.height() };
                let wanted = caret + Vec2::new(0.0, step);
                // The page at the wanted height (the nearest one when it falls between pages or past the last).
                let (page, rect) = rects.iter().copied().min_by(|(_, a), (_, b)| {
                    let distance = |r: &Rect| if wanted.y < r.top() { r.top() - wanted.y } else if wanted.y > r.bottom() { wanted.y - r.bottom() } else { 0.0 };
                    distance(a).total_cmp(&distance(b))
                })?;
                let size = *sizes.get(page as usize)?;
                let clamped = Pos2::new(wanted.x, wanted.y.clamp(rect.top(), rect.bottom()));
                let (x, y) = super::screen_to_page_emu(clamped, rect, size)?;
                // Word scrolls the document by a screen and keeps the caret where it was on the screen.
                self.view().pan.y -= step;
                Some(StoryTarget::Line { page_index: page, x, y, toward: None })
            }
        }
    }

    /// Works a story follow-up out against the drawn pages (see `StoryTarget`).
    pub(super) fn resolve_story_target(&mut self, target: &StoryTarget) -> StoryResolved {
        let Some(keep) = self.story_paragraph_set() else { return StoryResolved::Drop };
        let page_count = self.page_sizes().len() as u32;
        match target {
            StoryTarget::Paragraph { paragraph_id, at, near_page } => {
                let pages = self.current_pages();
                // The pages that hold the paragraph; its start is on the first, its end on the last.
                let holding: Vec<u32> = pages.iter().filter(|(_, page)| page.frames.contains_key(paragraph_id)).map(|(index, _)| *index).collect();
                let page_index = match at {
                    Some(0) => holding.first().copied(),
                    _ => holding.last().copied(),
                };
                let Some(page_index) = page_index else {
                    for page in near_page.saturating_sub(1)..=near_page.saturating_add(1).min(page_count.saturating_sub(1)) {
                        self.request_story_page(page);
                    }
                    return StoryResolved::Wait(target.clone());
                };
                let page = pages.iter().find(|(index, _)| *index == page_index).map(|(_, page)| &page.page);
                let lines = page.map(|page| page_lines(page, |id| id == paragraph_id)).unwrap_or_default();
                let end = lines.iter().map(|line| line.graphemes.last().map_or(line.start, |(index, _)| index + 1)).max().unwrap_or(0);
                let at = at.unwrap_or(u32::MAX);
                let caret = lines.iter().find_map(|line| caret_box(line, at.min(end)));
                StoryResolved::Begin { paragraph_id: paragraph_id.clone(), page_index, at, caret }
            }
            StoryTarget::Line { page_index, x, y, toward } => {
                let cells = match self.artifact.as_ref().map(|artifact| &artifact.body) {
                    Some(ArtifactBody::Flow(document)) => paragraph_cells(document),
                    _ => HashMap::new(),
                };
                let found = self.current_pages().into_iter().find(|(index, _)| index == page_index).map(|(_, page)| {
                    let lines = page_lines(&page.page, |id| keep.contains(id));
                    let line = line_toward(&lines, &page.frames, &cells, *x, *y, *toward).cloned();
                    (line, page.page.size.height)
                });
                let Some((line, _)) = found else {
                    self.request_story_page(*page_index);
                    return StoryResolved::Wait(target.clone());
                };
                if let Some(line) = line {
                    let at = grapheme_at(&line, *x);
                    let caret = caret_box(&line, at);
                    return StoryResolved::Begin { paragraph_id: line.paragraph_id, page_index: *page_index, at, caret };
                }
                // No line that way on this page: the next page's first line, or the previous page's last.
                let next = match toward {
                    Some(true) if page_index + 1 < page_count => page_index + 1,
                    Some(false) if *page_index > 0 => page_index - 1,
                    _ => return StoryResolved::Drop,
                };
                let y = if *toward == Some(true) { 0 } else { self.page_sizes().get(next as usize).map_or(i64::MAX, |size| size.height) };
                StoryResolved::Wait(StoryTarget::Line { page_index: next, x: *x, y, toward: *toward })
            }
        }
    }

    /// Asks for a page a story follow-up needs, at the resolution of the pages drawn.
    pub(super) fn request_story_page(&mut self, page_index: u32) {
        let dpi = self.page_textures.values().map(|page| page.dpi).max().unwrap_or(self.board_dpi);
        self.request_page(page_index, dpi);
    }

    /// Scrolls the board so that `caret` (page EMU) on page `page_index` is on screen.
    pub(super) fn reveal_story_caret(&mut self, page_index: u32, caret: Option<EmuRect>) {
        let (Some(board), Some(rects)) = (self.board_rect, self.toolbox_page_rects()) else { return };
        let Some((_, rect)) = rects.into_iter().find(|(index, _)| *index == page_index) else { return };
        let Some(size) = self.page_sizes().get(page_index as usize).copied() else { return };
        // Without the caret's box, the top of the page (a paragraph is opened there).
        let caret = caret.map_or_else(|| Rect::from_min_size(rect.min, Vec2::new(1.0, 1.0)), |caret| super::page_to_screen(caret, size, rect));
        self.reveal_screen_rect(board, caret);
    }

    /// Pans the board by the least that brings `rect` (screen) inside `board`, with a line's margin.
    fn reveal_screen_rect(&mut self, board: Rect, rect: Rect) {
        if !rect.is_finite() || board.height() <= 0.0 {
            return;
        }
        let margin = rect.height().clamp(4.0, board.height() / 4.0);
        let mut shift = Vec2::ZERO;
        if rect.bottom() > board.bottom() - margin {
            shift.y = board.bottom() - margin - rect.bottom();
        }
        if rect.top() + shift.y < board.top() + margin {
            shift.y = board.top() + margin - rect.top();
        }
        let side = margin.min(board.width() / 4.0);
        if rect.right() > board.right() - side {
            shift.x = board.right() - side - rect.right();
        }
        if rect.left() + shift.x < board.left() + side {
            shift.x = board.left() + side - rect.left();
        }
        if shift != Vec2::ZERO {
            self.view().pan += shift;
        }
    }

    /// After a key in a Word paragraph's edit, the editor's caret is scrolled into view (`output` is the editor's frame).
    pub(super) fn reveal_story_caret_in_editor(&mut self, ctx: &Context, output: &egui::text_edit::TextEditOutput) {
        if !std::mem::take(&mut self.story_reveal) || self.flow_uses_paragraph_editor() {
            return;
        }
        let Some(board) = self.board_rect else { return };
        let Some(range) = output.cursor_range else { return };
        let caret = output.galley.pos_from_cursor(range.primary).translate(output.galley_pos.to_vec2());
        let before = self.view_ref().pan;
        self.reveal_screen_rect(board, caret);
        if self.view_ref().pan != before {
            ctx.request_repaint();
        }
    }
}
