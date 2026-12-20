//! DOCX automatic multiple line spacing. Word sets the pitch of a multiple to its percentage of the natural single-line
//! height of the largest font on the line: the ascent, descent and line gap of that font, not its font size. The stored
//! pitch (`ParagraphFormat::line_spacing`) of such a paragraph is derived here from the metrics the renderer reports for
//! its text. The flow layout uses it for picture and document grid lines; a text line takes the multiple of its own single line
//! (docs/office/word-ealine-model.md §9).

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{DltResult, FlowBlock, FlowDocument, Id, Paragraph, RenderProvider, Style, TextRun};
use designllm_flow::line_spacing::percent_line_pitch;

use crate::line_metrics::WordLines;

/// Sets the pitch of every automatic multiple in `document`. `marks` gives the mark's run style of the paragraphs without runs
/// (`flow::LayoutOptions::mark_styles`).
pub(crate) fn derive_document(document: &mut FlowDocument, renderer: &dyn RenderProvider, marks: &BTreeMap<Id, Style>) -> DltResult<()> {
    derive_document_with(document, renderer, marks, &BTreeSet::new())
}

/// [`derive_document`] where the runs `hidden` (`flow::HiddenText::runs`) take no part: a paragraph whose runs are all hidden has
/// its mark's font.
pub(crate) fn derive_document_with(document: &mut FlowDocument, renderer: &dyn RenderProvider, marks: &BTreeMap<Id, Style>, hidden: &BTreeSet<Id>) -> DltResult<()> {
    for section in document.sections.iter_mut() {
        derive_blocks_with(&mut section.blocks, renderer, marks, hidden)?;
    }
    Ok(())
}

/// [`derive_document`] for the blocks of one part: a header or footer, or the content of a text box.
pub(crate) fn derive_blocks(blocks: &mut [FlowBlock], renderer: &dyn RenderProvider, marks: &BTreeMap<Id, Style>) -> DltResult<()> {
    derive_blocks_with(blocks, renderer, marks, &BTreeSet::new())
}

/// [`derive_blocks`] where the runs `hidden` take no part (see [`derive_document_with`]).
pub(crate) fn derive_blocks_with(blocks: &mut [FlowBlock], renderer: &dyn RenderProvider, marks: &BTreeMap<Id, Style>, hidden: &BTreeSet<Id>) -> DltResult<()> {
    for block in blocks.iter_mut() {
        match block {
            FlowBlock::Paragraph(p) => derive_paragraph(p, renderer, marks, hidden)?,
            FlowBlock::Table(table) => {
                for cell in table.rows.iter_mut().flatten() {
                    derive_blocks_with(&mut cell.blocks, renderer, marks, hidden)?;
                }
            }
            FlowBlock::Image(_) | FlowBlock::Opaque { .. } => {}
        }
    }
    Ok(())
}

/// The pitch of a paragraph with an automatic multiple: its percentage of the natural height of its largest font. The
/// largest runs are those of the largest font size; a paragraph without runs has its mark's font (`marks`, Word 16,
/// docs/office/word-layout-model.md §4.7), or the default font when it has none there. Hidden runs (`hidden`, §4.12) take no part,
/// and a paragraph whose runs are all hidden has its mark's font too.
fn derive_paragraph(p: &mut Paragraph, renderer: &dyn RenderProvider, marks: &BTreeMap<Id, Style>, hidden: &BTreeSet<Id>) -> DltResult<()> {
    let Some(percent) = p.format.line_spacing_percent else { return Ok(()) };
    let shown: Vec<&TextRun> = p.runs.iter().filter(|r| !hidden.contains(&r.id)).collect();
    let mut natural = if shown.is_empty() { natural_height("", marks.get(&p.id).unwrap_or(&Style::default()), renderer)? } else { 0 };
    let largest = shown.iter().map(|r| r.style.font_size).max();
    for run in shown.into_iter().filter(|r| Some(r.style.font_size) == largest) {
        // The text that the flow lays out for the run: a placeholder box has none.
        let placeholder = run.protected && (run.text.is_empty() || run.text == "\u{FFFC}");
        let text = if placeholder { "" } else { run.text.as_str() };
        natural = natural.max(natural_height(text, &run.style, renderer)?);
    }
    p.format.line_spacing = percent_line_pitch(natural, i64::from(percent));
    Ok(())
}

/// Word's single line height of `text` in `style`: the ascent, descent and line gap of the fonts that shape it.
fn natural_height(text: &str, style: &Style, renderer: &dyn RenderProvider) -> DltResult<i64> {
    let shaped = WordLines(renderer).shape_text(text, style)?;
    Ok(shaped.ascent + shaped.descent + shaped.line_gap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::{ParagraphFormat, TextRun, EMU_PER_PT};
    use designllm_render::Renderer;
    use std::path::PathBuf;

    fn renderer() -> Renderer {
        Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts")).unwrap()
    }

    fn paragraph(runs: Vec<TextRun>, percent: Option<u32>) -> Paragraph {
        Paragraph {
            id: "p1".into(),
            runs,
            style_ref: None,
            format: ParagraphFormat { line_spacing_percent: percent, ..ParagraphFormat::default() },
        }
    }

    #[test]
    fn an_automatic_multiple_is_its_percentage_of_the_natural_line_height() {
        let renderer = renderer();
        let mut run = TextRun::new("p1-a", "Natural line");
        run.style.font_size = 12 * EMU_PER_PT;
        let natural = natural_height("Natural line", &run.style, &renderer).unwrap();
        assert_ne!(natural, 12 * EMU_PER_PT, "the natural line height is not the font size");
        for percent in [115u32, 150, 200] {
            let mut p = paragraph(vec![run.clone()], Some(percent));
            derive_paragraph(&mut p, &renderer, &BTreeMap::new(), &BTreeSet::new()).unwrap();
            assert_eq!(p.format.line_spacing, percent_line_pitch(natural, i64::from(percent)), "{percent} percent");
            assert_ne!(p.format.line_spacing, percent_line_pitch(12 * EMU_PER_PT, i64::from(percent)), "not the font size rule");
        }
    }

    #[test]
    fn the_largest_font_of_the_paragraph_decides_and_a_paragraph_without_runs_has_the_default_font() {
        let renderer = renderer();
        let mut small = TextRun::new("p1-a", "small");
        small.style.font_size = 9 * EMU_PER_PT;
        let mut large = TextRun::new("p1-b", "large");
        large.style.font_size = 12 * EMU_PER_PT;
        let mut mixed = paragraph(vec![small, large.clone()], Some(150));
        derive_paragraph(&mut mixed, &renderer, &BTreeMap::new(), &BTreeSet::new()).unwrap();
        assert_eq!(mixed.format.line_spacing, percent_line_pitch(natural_height("large", &large.style, &renderer).unwrap(), 150));

        let mut empty = paragraph(Vec::new(), Some(150));
        derive_paragraph(&mut empty, &renderer, &BTreeMap::new(), &BTreeSet::new()).unwrap();
        assert_eq!(empty.format.line_spacing, percent_line_pitch(natural_height("", &Style::default(), &renderer).unwrap(), 150));
        assert!(empty.format.line_spacing > 0);

        // With its mark's style (Word 16, word-layout-model.md §4.7): a mark of 24 pt gives twice the 12 pt pitch's line.
        let mark = Style { font_size: 24 * EMU_PER_PT, ..Style::default() };
        let marks: BTreeMap<Id, Style> = [("p1".to_string(), mark.clone())].into_iter().collect();
        let mut marked = paragraph(Vec::new(), Some(150));
        derive_paragraph(&mut marked, &renderer, &marks, &BTreeSet::new()).unwrap();
        assert_eq!(marked.format.line_spacing, percent_line_pitch(natural_height("", &mark, &renderer).unwrap(), 150));
        assert!(marked.format.line_spacing > empty.format.line_spacing);
    }

    /// Hidden runs take no part in the pitch (§4.12): the shown run decides, and a paragraph of hidden runs has its mark's font.
    #[test]
    fn hidden_runs_take_no_part_in_the_pitch() {
        let renderer = renderer();
        let mut small = TextRun::new("p1-a", "small");
        small.style.font_size = 9 * EMU_PER_PT;
        let mut large = TextRun::new("p1-b", "large");
        large.style.font_size = 24 * EMU_PER_PT;
        let hidden: BTreeSet<Id> = ["p1-b".to_string()].into_iter().collect();
        let mut mixed = paragraph(vec![small.clone(), large.clone()], Some(150));
        derive_paragraph(&mut mixed, &renderer, &BTreeMap::new(), &hidden).unwrap();
        assert_eq!(mixed.format.line_spacing, percent_line_pitch(natural_height("small", &small.style, &renderer).unwrap(), 150));

        let mark = Style { font_size: 12 * EMU_PER_PT, ..Style::default() };
        let marks: BTreeMap<Id, Style> = [("p1".to_string(), mark.clone())].into_iter().collect();
        let mut only_hidden = paragraph(vec![large], Some(150));
        derive_paragraph(&mut only_hidden, &renderer, &marks, &hidden).unwrap();
        assert_eq!(only_hidden.format.line_spacing, percent_line_pitch(natural_height("", &mark, &renderer).unwrap(), 150));
    }

    #[test]
    fn a_paragraph_without_a_multiple_keeps_its_pitch() {
        let renderer = renderer();
        let mut p = paragraph(vec![TextRun::new("p1-a", "Exact")], None);
        p.format.line_spacing = 18 * EMU_PER_PT;
        derive_paragraph(&mut p, &renderer, &BTreeMap::new(), &BTreeSet::new()).unwrap();
        assert_eq!(p.format.line_spacing, 18 * EMU_PER_PT);
    }
}
