//! Glyph outlines as path commands, for text a format draws as a shape (DOCX VML WordArt, word-layout-model.md §4.31).
use crate::fonts::FontBook;
use designllm_contracts::{PathCommand, ShapedText, Style};
use ttf_parser::GlyphId;

/// The outlines of the glyphs of `shaped` (shaped in `style`) at `style.font_size`: EMU from the pen's start on the baseline, y
/// down, each glyph at its shaped position. Quadratic curves become the cubic curves they are. Glyphs without an outline (spaces)
/// add nothing; None when a glyph's face is not loaded.
pub(crate) fn glyph_outlines(book: &FontBook, shaped: &ShapedText, style: &Style) -> Option<Vec<PathCommand>> {
    let mut out = Vec::new();
    for glyph in &shaped.glyphs {
        let face = book.face_by_key(&glyph.font_key)?;
        let scale = style.font_size as f64 / f64::from(face.units_per_em.max(1));
        let mut sink = Sink { out: &mut out, scale, scale_x: scale * crate::char_scale_x(style), x: glyph.position.x as f64, y: glyph.position.y as f64, last: (0.0, 0.0) };
        face.ttf.outline_glyph(GlyphId(glyph.glyph_id as u16), &mut sink);
    }
    Some(out)
}

/// Collects one glyph's outline (font units, y up) as commands in EMU at its pen position (y down).
struct Sink<'a> {
    out: &'a mut Vec<PathCommand>,
    scale: f64,
    scale_x: f64,
    x: f64,
    y: f64,
    /// The current point, font units.
    last: (f32, f32),
}

impl Sink<'_> {
    fn at(&self, x: f32, y: f32) -> (i64, i64) { ((self.x + f64::from(x) * self.scale_x).round() as i64, (self.y - f64::from(y) * self.scale).round() as i64) }
}

impl ttf_parser::OutlineBuilder for Sink<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x1, y1) = self.at(x, y);
        self.out.push(PathCommand::MoveTo { x: x1, y: y1 });
        self.last = (x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x1, y1) = self.at(x, y);
        self.out.push(PathCommand::LineTo { x: x1, y: y1 });
        self.last = (x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (x0, y0) = self.last;
        let c1 = self.at(x0 + (x1 - x0) * 2.0 / 3.0, y0 + (y1 - y0) * 2.0 / 3.0);
        let c2 = self.at(x + (x1 - x) * 2.0 / 3.0, y + (y1 - y) * 2.0 / 3.0);
        let end = self.at(x, y);
        self.out.push(PathCommand::CubicTo { x1: c1.0, y1: c1.1, x2: c2.0, y2: c2.1, x: end.0, y: end.1 });
        self.last = (x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (c1, c2, end) = (self.at(x1, y1), self.at(x2, y2), self.at(x, y));
        self.out.push(PathCommand::CubicTo { x1: c1.0, y1: c1.1, x2: c2.0, y2: c2.1, x: end.0, y: end.1 });
        self.last = (x, y);
    }
    fn close(&mut self) { self.out.push(PathCommand::Close); }
}
