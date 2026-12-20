//! 모두 선택 (Word's Home > 편집 > 선택 > 모두 선택, Ctrl+A; record 384): the whole body of a Word document is selected, its
//! paragraphs (table cells' too) as the selection's nodes, and the formatting commands act on every one of them. Headers,
//! footers and notes are other stories and stay out, as in Word.

use std::{collections::HashSet, sync::Arc};

use designllm_contracts::{ArtifactBody, ArtifactKind, FlowBlock, FlowDocument, Selection, TextRange};
use eframe::egui::{Color32, Painter, Pos2, Rect, Vec2};

use crate::app::DesktopApp;

/// The selected paragraphs the board shades, kept while the selection stays (revision, count, first and last id), so a
/// frame does not gather them again for every page.
pub(super) struct StoryShade {
    key: (u64, usize, String, String),
    ids: Arc<HashSet<String>>,
}

/// Every paragraph of the body in document order, table cells' too.
pub(super) fn body_paragraph_ids(document: &FlowDocument) -> Vec<String> {
    fn walk(blocks: &[FlowBlock], out: &mut Vec<String>) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => out.push(p.id.clone()),
                FlowBlock::Table(table) => table.rows.iter().flatten().for_each(|cell| walk(&cell.blocks, out)),
                FlowBlock::Image(_) | FlowBlock::Opaque { .. } => {}
            }
        }
    }
    let mut out = Vec::new();
    document.sections.iter().for_each(|section| walk(&section.blocks, &mut out));
    out
}

/// The whole of a paragraph, in the logical graphemes the text commands count.
pub(super) fn whole_paragraph(document: &FlowDocument, paragraph_id: &str) -> Option<TextRange> {
    let paragraph = designllm_flow::tree::find_paragraph(document, paragraph_id)?;
    let end = designllm_flow::LogicalParagraph::new(paragraph).graphemes.len() as u32;
    Some(TextRange { paragraph_id: paragraph_id.to_owned(), start: 0, end })
}

/// Whether documents of `kind` have the story editing of their body's paragraphs: the caret and selections across
/// paragraphs, 모두 선택. Word documents, and Hangul documents (HWPX, HWP; record 439).
pub(super) fn story_kind(kind: ArtifactKind) -> bool {
    matches!(kind, ArtifactKind::Docx | ArtifactKind::Hwpx | ArtifactKind::Hwp)
}

/// Whether documents of `kind` are Hangul's, whose keys over a selection follow Hangul (`story_range::hangul_range_change`).
pub(super) fn hangul_kind(kind: ArtifactKind) -> bool {
    matches!(kind, ArtifactKind::Hwpx | ArtifactKind::Hwp)
}

impl DesktopApp {
    /// Whether the selection is paragraphs of a Word or Hangul document (모두 선택) rather than characters or an object. Cheap enough for
    /// every frame: it looks at the selection's first node only.
    pub(super) fn story_selected(&self) -> bool {
        if self.active.as_ref().is_none_or(|active| !story_kind(active.kind)) {
            return false;
        }
        let Some(selection) = self.context.as_ref().map(|context| &context.selection) else { return false };
        let Some(first) = selection.node_ids.first().filter(|_| selection.text_range.is_none()) else { return false };
        matches!(self.artifact.as_ref().map(|artifact| &artifact.body), Some(ArtifactBody::Flow(document))
            if designllm_flow::tree::find_paragraph(document, first).is_some())
    }

    /// The paragraphs the selection holds (모두 선택), in document order; empty when the selection is not paragraphs.
    pub(super) fn selected_paragraphs(&self) -> Vec<String> {
        if !self.story_selected() {
            return Vec::new();
        }
        let (Some(context), Some(ArtifactBody::Flow(document))) = (self.context.as_ref(), self.artifact.as_ref().map(|a| &a.body)) else {
            return Vec::new();
        };
        let chosen: HashSet<&str> = context.selection.node_ids.iter().map(String::as_str).collect();
        body_paragraph_ids(document).into_iter().filter(|id| chosen.contains(id.as_str())).collect()
    }

    /// The first selected paragraph as a whole: what the controls show, and what 서식 복사 copies, when paragraphs are selected.
    pub(super) fn story_first_range(&self) -> Option<TextRange> {
        if !self.story_selected() {
            return None;
        }
        self.story_text_ranges().into_iter().next()
    }

    /// 모두 선택: selects every paragraph of the body. An open paragraph edit ends first; when it still has a change on its
    /// way, the selection follows once the document has it (`resume_select_all`). With 서식 복사 armed, the whole body takes
    /// the copied formatting, as Ctrl+A does in Word.
    pub(super) fn select_all_text(&mut self) -> Result<(), String> {
        if self.active.as_ref().is_none_or(|active| !story_kind(active.kind)) {
            return Err("모두 선택은 Word·한글 문서에서만 됩니다".into());
        }
        if self.inline_text_edit.is_some() {
            self.finish_inline_text_edit();
            if self.inline_text_edit.is_some() {
                self.select_all_pending = true;
                return Ok(());
            }
        }
        let ArtifactBody::Flow(document) = &self.artifact.as_ref().ok_or("문서를 아직 읽는 중입니다")?.body else {
            return Err("모두 선택은 Word·한글 문서에서만 됩니다".into());
        };
        let ids = body_paragraph_ids(document);
        if ids.is_empty() {
            return Err("고를 문단이 없습니다".into());
        }
        if self.doc_painter.is_some() {
            return self.doc_paint_paragraphs(&ids);
        }
        self.story_range = None;
        self.set_selection(Selection { node_ids: ids, text_range: None });
        Ok(())
    }

    /// A 모두 선택 that waited for an open paragraph edit runs once the edit has ended and the document is current.
    pub(super) fn resume_select_all(&mut self) {
        if self.select_all_pending && self.inline_text_edit.is_none() {
            self.select_all_pending = false;
            if let Err(message) = self.select_all_text() {
                self.set_error(message);
            }
        }
    }

    /// The selected paragraphs drawn over the page at `page_index` as Word draws a selection: each line of their text
    /// shaded, and a paragraph's empty line as wide as a space. Drawn from the page's source map, so nothing moves.
    pub(super) fn draw_story_selection(&mut self, painter: &Painter, page_index: u32, rect: Rect, colour: Color32) {
        if !self.story_selected() {
            return;
        }
        let (Some(context), Some(artifact)) = (self.context.as_ref(), self.artifact.as_ref()) else { return };
        let Some(drawn) = self.page_textures.get(&page_index).filter(|drawn| drawn.revision == artifact.revision) else { return };
        let page = &drawn.page;
        if page.size.width <= 0 || page.size.height <= 0 {
            return;
        }
        let (sx, sy) = (rect.width() / page.size.width as f32, rect.height() / page.size.height as f32);
        let fill = colour.gamma_multiply(0.28);
        // A selection across paragraphs: its characters only (record 387).
        if let Some(range) = self.story_range.as_ref().filter(|range| range.ids_are(&context.selection.node_ids)) {
            let ArtifactBody::Flow(document) = &artifact.body else { return };
            let ranges = super::story_range::range_texts(document, &range.anchor, &range.focus);
            for b in super::story_range::shade_boxes(page, &ranges) {
                let at = Rect::from_min_size(Pos2::new(rect.left() + b.x as f32 * sx, rect.top() + b.y as f32 * sy), Vec2::new(b.width as f32 * sx, b.height as f32 * sy));
                painter.rect_filled(at, 0.0_f32, fill);
            }
            return;
        }
        let ids = &context.selection.node_ids;
        let key = (artifact.revision, ids.len(), ids.first().cloned().unwrap_or_default(), ids.last().cloned().unwrap_or_default());
        if self.story_shade.as_ref().is_none_or(|shade| shade.key != key) {
            self.story_shade = Some(StoryShade { key, ids: Arc::new(ids.iter().cloned().collect()) });
        }
        let Some(chosen) = self.story_shade.as_ref().map(|shade| Arc::clone(&shade.ids)) else { return };
        for region in &page.source_map {
            let Some(range) = region.logical_range.as_ref().filter(|range| chosen.contains(&range.paragraph_id)) else { continue };
            let b = &region.bounds;
            let height = b.height as f32 * sy;
            let width = if range.start == range.end { (height * 0.3).max(3.0_f32) } else { b.width as f32 * sx };
            let at = Rect::from_min_size(Pos2::new(rect.left() + b.x as f32 * sx, rect.top() + b.y as f32 * sy), Vec2::new(width, height));
            painter.rect_filled(at, 0.0_f32, fill);
        }
    }
}
