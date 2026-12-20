//! Word's Home > 클립보드 > 서식 복사 (Format Painter) as changes: what a press copies at a selection, and the operations that put
//! it on the next one. The desktop's button (`doc.format_painter`) and the created-document check share it.
//!
//! What Word carries (measured with `Selection.CopyFormat` / `PasteFormat`, bugs/docx-format-painter.md):
//! - a caret copies the formatting of the character at it and its paragraph's formatting; selected characters copy only the
//!   first one's character formatting; a whole paragraph copies its formatting and its first character's;
//! - selected characters of a paragraph take only the character formatting; a caret takes it on its word, and the paragraph
//!   formatting on its paragraph; a whole paragraph takes both;
//! - the paragraph formatting is the style with the direct properties (alignment, spacing, indents, list), and the character
//!   formatting replaces the target's: what the source does not have is removed, so the target looks as the source does;
//! - a painted list item joins the source's list and numbers on from it (the same `w:numId`, record 365).

use designllm_contracts::{FlowDocument, Operation, Paragraph, Style, StyleField, StylePatch, TextRange};

/// What one press of 서식 복사 copied.
#[derive(Clone, Debug)]
pub struct DocPaint {
    /// The character formatting: the source character's resolved run style.
    pub text: Style,
    /// The paragraph style (`None`: the default one) and paragraph format, when the source carries them.
    pub paragraph: Option<(Option<String>, designllm_contracts::ParagraphFormat)>,
    /// The source paragraph when the paragraph formatting is a list item's: the painted paragraph joins its list.
    pub list_of: Option<String>,
}

/// The run style of the character at `index` (the last one when past the end); `None` for a paragraph without text.
fn style_at(paragraph: &Paragraph, index: usize) -> Option<Style> {
    let logical = crate::LogicalParagraph::new(paragraph);
    let last = logical.graphemes.len().checked_sub(1)?;
    let grapheme = logical.graphemes.get(index.min(last))?;
    grapheme.pieces.first().and_then(|piece| paragraph.runs.get(piece.run)).map(|run| run.style.clone())
}

fn length(paragraph: &Paragraph) -> u32 {
    crate::LogicalParagraph::new(paragraph).graphemes.len() as u32
}

/// A range that covers all of its paragraph's text is the whole paragraph, mark included (the editor has no mark to select).
fn whole(range: &TextRange, length: u32) -> bool {
    range.start == 0 && range.end >= length && length > 0
}

/// The formatting 서식 복사 copies at `range`.
pub fn copy_paint(flow: &FlowDocument, range: &TextRange) -> Result<DocPaint, &'static str> {
    let paragraph = crate::find_paragraph(flow, &range.paragraph_id).ok_or("문단을 고르세요")?;
    let caret = range.start == range.end;
    // A caret takes the character before it (Word's insertion formatting); a selection its first character.
    let index = if caret { range.start.saturating_sub(1) } else { range.start } as usize;
    let text = style_at(paragraph, index)
        .or_else(|| paragraph.runs.first().map(|run| run.style.clone()))
        .or_else(|| flow.styles.get(paragraph.style_ref.as_deref().unwrap_or("Normal")).cloned())
        .unwrap_or_default();
    let carries_paragraph = caret || whole(range, length(paragraph));
    let list_of = (carries_paragraph && paragraph.format.list.is_some()).then(|| paragraph.id.clone());
    let paragraph = carries_paragraph.then(|| {
        let mut format = paragraph.format.clone();
        // The pitch of a proportional spacing is derived again from the percent.
        if format.line_spacing_percent.is_some() {
            format.line_spacing = 0;
        }
        (paragraph.style_ref.clone(), format)
    });
    Ok(DocPaint { text, paragraph, list_of })
}

/// The changes that put `paint` on `target`. Empty when the target has nothing to take (a caret off any word in a paragraph,
/// with no paragraph formatting copied).
pub fn paint_operations(
    flow: &FlowDocument,
    paint: &DocPaint,
    target: &TextRange,
    word_at: impl Fn(&Paragraph, u32) -> Option<(u32, u32)>,
) -> Result<Vec<Operation>, &'static str> {
    let paragraph = crate::find_paragraph(flow, &target.paragraph_id).ok_or("서식을 붙일 문단을 고르세요")?;
    let length = length(paragraph);
    let caret = target.start == target.end;
    let whole_paragraph = whole(target, length);
    let mut operations = Vec::new();
    let mut style = paragraph.style_ref.clone();
    if let Some((source_style, format)) = paint.paragraph.as_ref().filter(|_| caret || whole_paragraph) {
        if *source_style != paragraph.style_ref {
            // The default paragraph style is the one Word names Normal, whatever its id.
            let name = source_style.clone().unwrap_or_else(|| "Normal".into());
            operations.push(Operation::SetParagraphStyle { paragraph_id: paragraph.id.clone(), style: name });
            style = source_style.clone();
        }
        operations.push(Operation::SetParagraphFormat { paragraph_id: paragraph.id.clone(), format: format.clone() });
        // The list itself, as Word carries it: the source's, while the source is still that list item.
        let source = paint.list_of.as_deref().filter(|id| *id != paragraph.id).and_then(|id| crate::find_paragraph(flow, id));
        if let Some(source) = source.filter(|source| format.list.is_some() && source.format.list == format.list) {
            operations.push(Operation::JoinList { paragraph_id: paragraph.id.clone(), list_of: source.id.clone() });
        }
    }
    let characters = if caret {
        word_at(paragraph, target.start)
            .map(|(start, end)| TextRange { paragraph_id: paragraph.id.clone(), start, end })
    } else {
        Some(TextRange { paragraph_id: paragraph.id.clone(), start: target.start, end: target.end.min(length) })
    };
    if let Some(range) = characters.filter(|range| range.start < range.end) {
        let base = flow.styles.get(style.as_deref().unwrap_or("Normal"));
        let patch = text_patch(&paint.text, base);
        if patch != StylePatch::default() {
            operations.push(Operation::SetTextStyleRange { range, patch });
        }
    }
    Ok(operations)
}

/// The character formatting as a patch: a value the paragraph style gives is left to it, so that only differences are written,
/// as Word writes them; any other value is set. Without the style every value is set.
fn text_patch(source: &Style, base: Option<&Style>) -> StylePatch {
    let mut patch = StylePatch::default();
    let same = |field: StyleField, equal: bool, patch: &mut StylePatch| {
        if equal {
            patch.clear.insert(field);
        }
        !equal
    };
    if same(StyleField::FontFamily, base.is_some_and(|b| b.font_family == source.font_family), &mut patch) {
        patch.font_family = Some(source.font_family.clone());
    }
    // The East Asian face is a slot of its own (`w:eastAsia`), carried as Word carries it: set where it differs.
    match &source.east_asia_family {
        Some(face) if base.is_none_or(|b| b.east_asia_family.as_ref() != Some(face)) => patch.east_asia_family = Some(face.clone()),
        _ => {
            patch.clear.insert(StyleField::EastAsiaFamily);
        }
    }
    if same(StyleField::FontSize, base.is_some_and(|b| b.font_size == source.font_size), &mut patch) {
        patch.font_size = Some(source.font_size);
    }
    if same(StyleField::Color, base.is_some_and(|b| b.color.eq_ignore_ascii_case(&source.color)), &mut patch) {
        patch.color = Some(source.color.clone());
    }
    if same(StyleField::Bold, base.is_some_and(|b| b.bold == source.bold), &mut patch) {
        patch.bold = Some(source.bold);
    }
    if same(StyleField::Italic, base.is_some_and(|b| b.italic == source.italic), &mut patch) {
        patch.italic = Some(source.italic);
    }
    let underline = source.underline.unwrap_or(false);
    if same(StyleField::Underline, base.is_some_and(|b| b.underline.unwrap_or(false) == underline), &mut patch) {
        patch.underline = Some(underline);
    }
    let strike = source.strikethrough.unwrap_or(false);
    if same(StyleField::Strikethrough, base.is_some_and(|b| b.strikethrough.unwrap_or(false) == strike), &mut patch) {
        patch.strikethrough = Some(strike);
    }
    match source.baseline {
        Some(baseline) if base.is_none_or(|b| b.baseline != Some(baseline)) => patch.baseline = Some(baseline),
        _ => {
            patch.clear.insert(StyleField::Baseline);
        }
    }
    // The highlight is no style value: none clears it.
    if source.fill.eq_ignore_ascii_case(&Style::default().fill) {
        patch.clear.insert(StyleField::Fill);
    } else {
        patch.fill = Some(source.fill.clone());
    }
    patch
}
