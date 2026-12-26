//! Native language slots for Hangul layout. Run font sizes always hold the unscaled base size.
use designllm_contracts::{Id, Paragraph};
use designllm_flow::character_spacing::CharShape;
use rhwp::model::document::Document;
use rhwp::model::paragraph::Paragraph as RParagraph;
use std::collections::BTreeMap;

fn shape_of(document: &Document, id: u32) -> CharShape {
    let Some(shape) = document.doc_info.char_shapes.get(id as usize) else { return CharShape::default() };
    let percent = |value: u8| if value == 0 { 100 } else { i64::from(value) };
    CharShape { ratio: shape.ratios.map(percent), size: shape.relative_sizes.map(percent), offset: shape.char_offsets.map(i64::from) }
}

pub(crate) fn lay(document: &Document, paragraph: &mut Paragraph, native: &RParagraph, shapes: &mut BTreeMap<Id, CharShape>) {
    let chars = native.text.chars().count();
    let mut at = 0;
    let mut resized = false;
    for run in &mut paragraph.runs {
        let id = native.char_shape_id_at(at.min(chars.saturating_sub(1))).unwrap_or(0);
        let shape = shape_of(document, id);
        // Older workspace snapshots already multiplied the Hangul slot into font_size and line pitch.
        if shape.size[0] != 100 && run.style.char_rel_size_percent.is_none() {
            let base = crate::project::hu(i64::from(document.doc_info.char_shapes[id as usize].base_size)).max(1);
            if run.style.font_size != base {
                run.style.font_size = base;
                resized = true;
            }
        }
        if shape != CharShape::default() {
            shapes.insert(run.id.clone(), shape);
        }
        if !run.protected {
            at += run.text.chars().count();
        }
    }
    if resized {
        let largest = |text_only: bool| paragraph.runs.iter().filter(|r| !text_only || !r.protected).map(|r| r.style.font_size).max();
        if let Some(size) = largest(true).or_else(|| largest(false)) {
            paragraph.format.line_spacing = crate::project::paragraph_format_of(document, native.para_shape_id, size).line_spacing;
        }
    }
}
