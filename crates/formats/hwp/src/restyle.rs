//! A paragraph's change to another paragraph style, by the rule measured in Hangul (docs/office/hangul-shape-model.md):
//! every value of the paragraph shape and of its character shapes that equals the old style's becomes the new style's, and
//! any other value is direct formatting and stays. The style the paragraph already has drops the direct formatting.
//! rhwp's own style command keeps or replaces whole shapes, so it is not used.
use rhwp::model::style::{CharShape, ParaShape};

fn pick<T: PartialEq + Clone>(own: &T, from: &T, to: &T) -> T {
    if own == from { to.clone() } else { own.clone() }
}

/// [`pick`] for each bit field (mask) of an attribute word; the bits outside `fields` are one field.
fn pick_bits(own: u32, from: u32, to: u32, fields: &[u32]) -> u32 {
    let rest = !fields.iter().fold(0, |all, mask| all | mask);
    fields.iter().chain([&rest]).fold(0, |out, mask| out | pick(&(own & mask), &(from & mask), &(to & mask)))
}

/// CHAR_SHAPE properties: italic, bold, underline kind and shape, outline, shadow, emboss, engrave, scripts, strikethrough
/// with its shape, emphasis mark, font space, kerning.
const CHAR_FIELDS: &[u32] = &[1, 1 << 1, 3 << 2, 0xF << 4, 7 << 8, 3 << 11, 1 << 13, 1 << 14, 3 << 15, 7 << 18 | 0xF << 26, 0xF << 21, 1 << 25, 1 << 30];
/// PARA_SHAPE properties 1 but the line spacing kind (bits 0-1): alignment, Latin and Hangul line breaking, grid, condensing,
/// widow control, keep with next, keep lines, page break before, vertical alignment, font line height, heading kind and
/// level, border connection and margins, tail shape.
const PARA_FIELDS: &[u32] = &[3, 7 << 2, 3 << 5, 1 << 7, 1 << 8, 0x7F << 9, 1 << 16, 1 << 17, 1 << 18, 1 << 19, 3 << 20, 1 << 22, 3 << 23, 7 << 25, 1 << 28, 1 << 29, 1 << 30];

pub fn char_shape(own: &CharShape, from: &CharShape, to: &CharShape) -> CharShape {
    let mut out = to.clone();
    out.raw_data = None;
    macro_rules! each { ($($f:ident),*) => { $(for k in 0..out.$f.len() { out.$f[k] = pick(&own.$f[k], &from.$f[k], &to.$f[k]); })* } }
    macro_rules! one { ($($f:ident),*) => { $(out.$f = pick(&own.$f, &from.$f, &to.$f);)* } }
    each!(font_ids, ratios, spacings, relative_sizes, char_offsets);
    one!(text_paint, base_size, italic, bold, underline_type, underline_shape, outline_type, shadow_type, shadow_offset_x, shadow_offset_y, text_color,
        underline_color, shade_color, shadow_color, border_fill_id, strike_color, emboss, engrave, emphasis_dot, kerning, use_font_space);
    // A strikethrough and its line shape, and the two scripts, are one value each.
    let strike = |c: &CharShape| (c.strikethrough, c.strike_shape);
    (out.strikethrough, out.strike_shape) = pick(&strike(own), &strike(from), &strike(to));
    let script = |c: &CharShape| (c.superscript, c.subscript);
    (out.superscript, out.subscript) = pick(&script(own), &script(from), &script(to));
    out.attr = pick_bits(own.attr, from.attr, to.attr, CHAR_FIELDS);
    out
}

pub fn para_shape(own: &ParaShape, from: &ParaShape, to: &ParaShape) -> ParaShape {
    let mut out = to.clone();
    out.raw_data = None;
    macro_rules! one { ($($f:ident),*) => { $(out.$f = pick(&own.$f, &from.$f, &to.$f);)* } }
    one!(margin_left, margin_right, indent, spacing_before, spacing_after, alignment, tab_def_id, numbering_id, border_fill_id, head_type, para_level, break_latin_word);
    for k in 0..4 { out.border_spacing[k] = pick(&own.border_spacing[k], &from.border_spacing[k], &to.border_spacing[k]); }
    out.attr1 = pick_bits(own.attr1, from.attr1, to.attr1, PARA_FIELDS);
    out.attr2 = pick_bits(own.attr2, from.attr2, to.attr2, &[3, 1 << 4, 1 << 5]);
    // The kind and the value of the line spacing are one value.
    let spacing = |p: &ParaShape| (p.line_spacing_type, p.line_spacing);
    let line = if spacing(own) == spacing(from) { to } else { own };
    (out.line_spacing_type, out.line_spacing, out.line_spacing_v2) = (line.line_spacing_type, line.line_spacing, line.line_spacing_v2);
    out.attr1 = out.attr1 & !3 | line.attr1 & 3;
    out.attr3 = pick_bits(own.attr3, from.attr3, to.attr3, &[0x1F]) & !0x1F | line.attr3 & 0x1F;
    out
}
