//! Word's Home > 클립보드 > 서식 복사 in a DOCX document. Pressing the button copies the formatting where the selection is; the
//! next place the user clicks or drags over takes it. A double click keeps the painter armed until Esc or another press.
//! The copied formatting and the changes it makes are `designllm_flow::painter`'s (bugs/docx-format-painter.md).

use super::*;
use designllm_flow::painter::{copy_paint, paint_operations, DocPaint};
use eframe::egui::Key;

#[derive(Clone, Debug)]
pub(super) struct DocPainter {
    pub(super) artifact_id: String,
    pub(super) paint: DocPaint,
    pub(super) sticky: bool,
    /// The pointer went down on the document (`Some(0)`), or came up there this many frames ago. The formatting goes on once the
    /// click's caret or the drag's range has reached the selection.
    pressed: Option<u8>,
}

impl DesktopApp {
    /// 서식 복사 pressed: copies the formatting at the selection (the caret's paragraph at least). `sticky` (a double click) keeps
    /// it for every later click until Esc; a plain press while the painter is armed turns it off, as in Word.
    pub(super) fn doc_painter_arm(&mut self, args: &Value) -> Result<(), String> {
        let sticky = args.get("sticky").and_then(Value::as_bool).unwrap_or(false);
        if !sticky && self.doc_painter.take().is_some() {
            return Ok(());
        }
        let artifact_id = self.active.as_ref().map(|active| active.id.clone()).ok_or("문서가 열려 있지 않습니다")?;
        let range = self.painter_selection().ok_or("서식을 복사할 곳을 고르세요")?;
        let ArtifactBody::Flow(flow) = &self.artifact.as_ref().ok_or("문서가 열려 있지 않습니다")?.body else {
            return Err("서식 복사는 문서에서만 됩니다".into());
        };
        let paint = copy_paint(flow, &range).map_err(str::to_owned)?;
        self.doc_painter = Some(DocPainter { artifact_id, paint, sticky, pressed: None });
        Ok(())
    }

    /// The selection as this window last chose it (the answer of the host may still be on its way); with paragraphs selected
    /// (모두 선택), the first of them, whose formatting Word copies.
    fn painter_selection(&self) -> Option<TextRange> {
        match &self.local_selection {
            Some(selection) => selection.text_range.clone(),
            None => self.context.as_ref().and_then(|context| context.selection.text_range.clone()),
        }
        .or_else(|| self.story_first_range())
    }

    /// Puts the copied formatting on every paragraph of `paragraph_ids` as one change (Ctrl+A with 서식 복사 armed, as in Word).
    pub(super) fn doc_paint_paragraphs(&mut self, paragraph_ids: &[String]) -> Result<(), String> {
        let painter = self.doc_painter.clone().ok_or("서식 복사가 켜져 있지 않습니다")?;
        if !painter.sticky {
            self.doc_painter = None;
        }
        let ArtifactBody::Flow(flow) = &self.artifact.as_ref().ok_or("문서가 열려 있지 않습니다")?.body else {
            return Err("서식 복사는 문서에서만 됩니다".into());
        };
        let mut operations = Vec::new();
        for target in paragraph_ids.iter().filter_map(|id| super::story::whole_paragraph(flow, id)) {
            operations.extend(paint_operations(flow, &painter.paint, &target, super::ribbon::docx_word_at).map_err(str::to_owned)?);
        }
        if operations.is_empty() {
            return Ok(());
        }
        self.kind_change(operations)
    }

    /// Puts the copied formatting on `target`. A single-use painter is spent.
    pub(super) fn doc_paint(&mut self, target: &TextRange) -> Result<(), String> {
        let painter = self.doc_painter.clone().ok_or("서식 복사가 켜져 있지 않습니다")?;
        if !painter.sticky {
            self.doc_painter = None;
        }
        let ArtifactBody::Flow(flow) = &self.artifact.as_ref().ok_or("문서가 열려 있지 않습니다")?.body else {
            return Err("서식 복사는 문서에서만 됩니다".into());
        };
        let operations = paint_operations(flow, &painter.paint, target, super::ribbon::docx_word_at).map_err(str::to_owned)?;
        if operations.is_empty() {
            return Ok(());
        }
        self.kind_change(operations)
    }

    /// Each frame of the board while the painter is armed: a press on the board starts a gesture, its release ends it, and two
    /// frames later (the click's caret answered, the drag's range published) the selection takes the formatting. Esc, another
    /// document, or a document closed turns the painter off.
    pub(super) fn tick_doc_painter(&mut self, ctx: &Context, board: Rect) {
        let Some(painter) = self.doc_painter.as_ref() else { return };
        if self.active.as_ref().is_none_or(|active| active.id != painter.artifact_id) || ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.doc_painter = None;
            return;
        }
        let (pressed, released, at, hover) = ctx.input(|input| {
            (input.pointer.primary_pressed(), input.pointer.primary_released(), input.pointer.interact_pos(), input.pointer.hover_pos())
        });
        let hit_pending = self.pending.values().any(|pending| matches!(pending.action, PendingAction::HitTest { .. }));
        let Some(painter) = self.doc_painter.as_mut() else { return };
        if hover.is_some_and(|at| board.contains(at)) {
            ctx.set_cursor_icon(egui::CursorIcon::Copy);
        }
        painter.pressed = match painter.pressed {
            _ if pressed && at.is_some_and(|at| board.contains(at)) => Some(u8::from(released)),
            Some(0) => Some(u8::from(released)),
            Some(frames) if frames < 3 || hit_pending => Some(frames.saturating_add(1).min(3)),
            Some(_) => {
                painter.pressed = None;
                if let Some(target) = self.painter_selection() {
                    if let Err(message) = self.doc_paint(&target) {
                        self.set_error(message);
                    }
                }
                return;
            }
            None => None,
        };
        if painter.pressed.is_some() {
            ctx.request_repaint();
        }
    }
}
