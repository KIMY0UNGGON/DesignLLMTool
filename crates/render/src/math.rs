//! The OpenType MATH data DOCX equations need (`RenderProvider::math_font`, `ink_extent`, `math_variant`;
//! docs/office/word-math-model.md): the constants of the face a style names, the ink of shaped glyphs, and larger vertical variants
//! of a glyph (big operators, stretched delimiters).

use designllm_contracts::{MathFont, ShapedText, Style};
use ttf_parser::GlyphId;

use crate::fonts::{Face, FontBook};

fn named_face(book: &FontBook, style: &Style) -> Option<std::sync::Arc<Face>> {
    let candidate = book.resolve(&style.font_family, crate::requested_font_weight(style), style.italic)?;
    book.load(candidate).map(|id| book.face(id))
}

/// The MATH constants and the hhea line of the face `style` names; None when it has no MATH table.
pub(crate) fn math_font(book: &FontBook, style: &Style) -> Option<MathFont> {
    let face = named_face(book, style)?;
    let constants = face.ttf.tables().math?.constants?;
    let v = |value: ttf_parser::math::MathValue<'_>| i64::from(value.value);
    let hhea = face.ttf.tables().hhea;
    Some(MathFont {
        units_per_em: i64::from(face.units_per_em),
        ascender: i64::from(hhea.ascender),
        descender: -i64::from(hhea.descender),
        line_gap: i64::from(hhea.line_gap),
        script_percent_scale_down: i64::from(constants.script_percent_scale_down()),
        script_script_percent_scale_down: i64::from(constants.script_script_percent_scale_down()),
        delimited_sub_formula_min_height: i64::from(constants.delimited_sub_formula_min_height()),
        display_operator_min_height: i64::from(constants.display_operator_min_height()),
        math_leading: v(constants.math_leading()),
        axis_height: v(constants.axis_height()),
        accent_base_height: v(constants.accent_base_height()),
        subscript_shift_down: v(constants.subscript_shift_down()),
        subscript_top_max: v(constants.subscript_top_max()),
        subscript_baseline_drop_min: v(constants.subscript_baseline_drop_min()),
        superscript_shift_up: v(constants.superscript_shift_up()),
        superscript_bottom_min: v(constants.superscript_bottom_min()),
        superscript_baseline_drop_max: v(constants.superscript_baseline_drop_max()),
        sub_superscript_gap_min: v(constants.sub_superscript_gap_min()),
        superscript_bottom_max_with_subscript: v(constants.superscript_bottom_max_with_subscript()),
        space_after_script: v(constants.space_after_script()),
        upper_limit_gap_min: v(constants.upper_limit_gap_min()),
        upper_limit_baseline_rise_min: v(constants.upper_limit_baseline_rise_min()),
        lower_limit_gap_min: v(constants.lower_limit_gap_min()),
        lower_limit_baseline_drop_min: v(constants.lower_limit_baseline_drop_min()),
        fraction_numerator_shift_up: v(constants.fraction_numerator_shift_up()),
        fraction_numerator_display_style_shift_up: v(constants.fraction_numerator_display_style_shift_up()),
        fraction_denominator_shift_down: v(constants.fraction_denominator_shift_down()),
        fraction_denominator_display_style_shift_down: v(constants.fraction_denominator_display_style_shift_down()),
        fraction_numerator_gap_min: v(constants.fraction_numerator_gap_min()),
        fraction_num_display_style_gap_min: v(constants.fraction_num_display_style_gap_min()),
        fraction_rule_thickness: v(constants.fraction_rule_thickness()),
        fraction_denominator_gap_min: v(constants.fraction_denominator_gap_min()),
        fraction_denom_display_style_gap_min: v(constants.fraction_denom_display_style_gap_min()),
        stack_top_shift_up: v(constants.stack_top_shift_up()),
        stack_bottom_shift_down: v(constants.stack_bottom_shift_down()),
        stack_gap_min: v(constants.stack_gap_min()),
        overbar_vertical_gap: v(constants.overbar_vertical_gap()),
        overbar_rule_thickness: v(constants.overbar_rule_thickness()),
        overbar_extra_ascender: v(constants.overbar_extra_ascender()),
        radical_vertical_gap: v(constants.radical_vertical_gap()),
        radical_display_style_vertical_gap: v(constants.radical_display_style_vertical_gap()),
        radical_rule_thickness: v(constants.radical_rule_thickness()),
        radical_extra_ascender: v(constants.radical_extra_ascender()),
        radical_kern_before_degree: v(constants.radical_kern_before_degree()),
        radical_kern_after_degree: v(constants.radical_kern_after_degree()),
        radical_degree_bottom_raise_percent: i64::from(constants.radical_degree_bottom_raise_percent()),
    })
}

/// How far the glyph outlines of `shaped` reach above and below its baseline (EMU at `style.font_size`). Glyphs without an outline
/// (spaces) take no room; None when no glyph has one.
pub(crate) fn ink_extent(book: &FontBook, shaped: &ShapedText, style: &Style) -> Option<(i64, i64)> {
    let mut out: Option<(i64, i64)> = None;
    for glyph in &shaped.glyphs {
        let Some(face) = book.face_by_key(&glyph.font_key) else { continue };
        let Some(bbox) = face.ttf.glyph_bounding_box(GlyphId(glyph.glyph_id as u16)) else { continue };
        let upem = i64::from(face.units_per_em.max(1));
        let scale = |units: i16| crate::mul_div_round(i64::from(units), style.font_size, upem);
        let above = scale(bbox.y_max) - glyph.position.y;
        let below = -scale(bbox.y_min) + glyph.position.y;
        out = Some(out.map_or((above, below), |(a, b)| (a.max(above), b.max(below))));
    }
    out
}

/// The vertical MATH variant of the single glyph of `shaped` that first reaches `min_height` (EMU), else the largest; the glyph
/// itself when it has no variants. The shaped text keeps its face and grapheme, with the variant's glyph and advance.
pub(crate) fn variant(book: &FontBook, mut shaped: ShapedText, style: &Style, min_height: i64) -> Option<ShapedText> {
    let glyph = shaped.glyphs.first()?.clone();
    let face = book.face_by_key(&glyph.font_key)?;
    let upem = i64::from(face.units_per_em.max(1));
    let constructions = face.ttf.tables().math?.variants?.vertical_constructions;
    let construction = constructions.get(GlyphId(glyph.glyph_id as u16))?;
    let wanted = crate::mul_div_round(min_height, upem, style.font_size.max(1));
    let mut chosen = None;
    for v in construction.variants {
        chosen = Some(v.variant_glyph);
        if i64::from(v.advance_measurement) >= wanted {
            break;
        }
    }
    let chosen = chosen?;
    let advance = face.ttf.glyph_hor_advance(chosen).map(i64::from)?;
    let width = crate::mul_div_round(advance, style.font_size, upem);
    let first = &mut shaped.glyphs[0];
    first.glyph_id = u32::from(chosen.0);
    first.advance_x = width;
    shaped.glyphs.truncate(1);
    shaped.size.width = width;
    shaped.caret_x = vec![0, width];
    if let Some(rect) = shaped.grapheme_rects.first_mut() {
        rect.width = width;
    }
    shaped.grapheme_rects.truncate(1);
    Some(shaped)
}
