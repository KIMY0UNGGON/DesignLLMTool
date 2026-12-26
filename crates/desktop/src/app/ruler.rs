//! 보기 > 눈금자 (record 472, docs/office/word-ruler.md): Word's horizontal ruler over a Word document and its vertical ruler
//! at the left, for the page of the caret's paragraph (else the current page). The horizontal ruler counts characters of the
//! Normal style's font size from the left margin (ko-KR Word's default `Options.UseCharacterUnit`), a number every second one;
//! the vertical ruler counts centimetres from the top margin (`Options.MeasurementUnit` 1). The margins and the gaps between
//! columns are grey, the text white; the caret's body paragraph shows Word's indent markers: first line ▽ at the top, hanging
//! △ and left □ at the bottom, right △. A view setting only: the rulers take a strip of the board and nothing is saved.

use designllm_contracts::{ArtifactBody, Columns, FlowBlock, FlowDocument, PageSetup, ParagraphFormat, RenderPage, EMU_PER_PT};
use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke};

use crate::{app::DesktopApp, theme};

/// The rulers' thickness in points.
pub(super) const RULER: f32 = 18.0;
/// The character unit when the document has no Normal font size: ko-KR Word's Normal (맑은 고딕 10 pt).
const DEFAULT_CHAR_EMU: i64 = 10 * EMU_PER_PT;
const EMU_PER_CM: i64 = 360_000;

/// One ruler in page EMU along its axis: the page's extent, the white text spans, its ticks (place, number shown) and the
/// indent markers.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct RulerMarks {
    pub length: i64,
    pub text: Vec<(i64, i64)>,
    pub ticks: Vec<(i64, Option<u32>)>,
    pub markers: Vec<(Marker, i64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Marker {
    /// ▽ at the top: where the first line starts.
    FirstLine,
    /// △ at the bottom: where the other lines start.
    Hanging,
    /// □ under the hanging marker: the left indent (moves both).
    Left,
    /// △ at the bottom right: the right indent.
    Right,
}

/// The ticks from `zero` every `unit` both ways over 0..=`length`, a number on every `every`th one (not on zero).
fn ticks(length: i64, zero: i64, unit: i64, every: i64) -> Vec<(i64, Option<u32>)> {
    if unit <= 0 {
        return Vec::new();
    }
    let first = -(zero / unit);
    let last = (length - zero) / unit;
    (first..=last)
        .map(|k| (zero + k * unit, (k != 0 && k % every == 0).then(|| k.unsigned_abs() as u32)))
        .filter(|(at, _)| (0..=length).contains(at))
        .collect()
}

/// The white spans of the text columns between the left and right margins.
fn column_spans(setup: &PageSetup) -> Vec<(i64, i64)> {
    let (left, right) = (setup.margin_left, setup.size.width - setup.margin_right);
    let Columns { count, spacing, equal_width, widths, spacings, .. } = &setup.columns;
    if *count <= 1 || right <= left {
        return vec![(left, right)];
    }
    let n = *count as usize;
    let mut spans = Vec::with_capacity(n);
    if !equal_width && widths.len() == n {
        let mut x = left;
        for (i, width) in widths.iter().enumerate() {
            spans.push((x, x + width));
            x += width + spacings.get(i).copied().unwrap_or(0);
        }
        return spans;
    }
    let width = (right - left - spacing * (*count as i64 - 1)) / *count as i64;
    (0..n as i64).map(|i| (left + i * (width + spacing), left + i * (width + spacing) + width)).collect()
}

/// The horizontal ruler of a page set up as `setup`, counting characters of `char_emu`, with the markers of `paragraph`.
pub(super) fn horizontal(setup: &PageSetup, char_emu: i64, paragraph: Option<&ParagraphFormat>) -> RulerMarks {
    let right = setup.size.width - setup.margin_right;
    let markers = paragraph
        .map(|format| {
            let left = setup.margin_left + format.left_indent;
            vec![
                (Marker::FirstLine, left + format.indent),
                (Marker::Hanging, left),
                (Marker::Left, left),
                (Marker::Right, right - format.right_indent),
            ]
        })
        .unwrap_or_default();
    RulerMarks {
        length: setup.size.width,
        text: column_spans(setup),
        ticks: ticks(setup.size.width, setup.margin_left, char_emu, 2),
        markers,
    }
}

/// The vertical ruler of a page set up as `setup`: centimetres from the top margin, a number on each, half centimetres between.
pub(super) fn vertical(setup: &PageSetup) -> RulerMarks {
    RulerMarks {
        length: setup.size.height,
        text: vec![(setup.margin_top, setup.size.height - setup.margin_bottom)],
        ticks: ticks(setup.size.height, setup.margin_top, EMU_PER_CM / 2, 2)
            .into_iter()
            .map(|(at, number)| (at, number.map(|n| n / 2)))
            .collect(),
        markers: Vec::new(),
    }
}

/// The Normal style's font size (EMU), Word's character unit; ko-KR Word's 10 pt when the document has none.
pub(super) fn char_unit(document: &FlowDocument) -> i64 {
    document.styles.get("Normal").map(|style| style.font_size).filter(|size| *size > 0).unwrap_or(DEFAULT_CHAR_EMU)
}

/// The section a rendered page belongs to: its id is `{section}/page/{n}`.
fn section_of(page: &RenderPage) -> Option<&str> {
    page.id.split_once("/page/").map(|(section, _)| section)
}

impl DesktopApp {
    /// The rulers are drawn: 보기 > 눈금자 is on and the document is a Word or Hangul document.
    pub(super) fn ruler_shown(&self) -> bool {
        self.view_ref().ruler && self.active.as_ref().is_some_and(|active| super::story::story_kind(active.kind))
    }

    /// 탐색 창 is shown: the left sidebar is open on its 목차 tab (a Word document's headings).
    pub(super) fn navigation_pane_shown(&self) -> bool {
        self.view_ref().left_open && self.shown_left_tab() == super::board::LeftTab::Layers
    }

    /// The board without the ruler strips, and the strips (top, left), when the rulers are drawn.
    pub(super) fn ruler_split(&self, board: Rect) -> (Rect, Option<(Rect, Rect)>) {
        if !self.ruler_shown() || board.width() <= RULER * 2.0 || board.height() <= RULER * 2.0 {
            return (board, None);
        }
        let top = Rect::from_min_max(board.min, Pos2::new(board.right(), board.top() + RULER));
        let left = Rect::from_min_max(Pos2::new(board.left(), board.top() + RULER), Pos2::new(board.left() + RULER, board.bottom()));
        let rest = Rect::from_min_max(Pos2::new(board.left() + RULER, board.top() + RULER), board.max);
        (rest, Some((top, left)))
    }

    /// The page the rulers follow: the drawn page whose text holds the caret's paragraph, else the current page; with the
    /// caret's paragraph when it is a body paragraph of that page's section.
    fn ruler_page(&self, document: &FlowDocument) -> (u32, Option<String>, Option<ParagraphFormat>) {
        let caret = self.context.as_ref().and_then(|c| c.selection.text_range.as_ref()).map(|range| range.paragraph_id.clone());
        let holding = caret.as_ref().and_then(|id| {
            self.page_textures.iter().find_map(|(index, drawn)| {
                drawn.page.source_map.iter().any(|region| region.logical_range.as_ref().is_some_and(|r| &r.paragraph_id == id)).then_some(*index)
            })
        });
        let index = holding.unwrap_or(self.view_ref().page_index);
        let section = self.page_textures.get(&index).and_then(|drawn| section_of(&drawn.page).map(str::to_string));
        let section_blocks = document.sections.iter().find(|s| Some(&s.id) == section.as_ref()).or(document.sections.first());
        let format = caret.and_then(|id| {
            section_blocks?.blocks.iter().find_map(|block| match block {
                FlowBlock::Paragraph(p) if p.id == id => Some(p.format.clone()),
                _ => None,
            })
        });
        (index, section_blocks.map(|s| s.id.clone()), format)
    }

    /// Draws the rulers in their strips for the page the rulers follow.
    pub(super) fn draw_rulers(&self, painter: &Painter, palette: &theme::Palette, board: Rect, strips: (Rect, Rect)) {
        let Some(ArtifactBody::Flow(document)) = self.artifact.as_ref().map(|artifact| &artifact.body) else { return };
        let (index, section, format) = self.ruler_page(document);
        let Some(setup) = document.sections.iter().find(|s| Some(&s.id) == section.as_ref()).map(|s| &s.setup) else { return };
        let Some(active) = self.active.as_ref() else { return };
        let view = self.view_ref();
        let slots = crate::board::arrange(active.kind, &self.page_sizes(), view.zoom);
        let Some(slot) = slots.iter().find(|slot| slot.page_index == index) else { return };
        let page = crate::board::to_screen(slot.world, board.min + view.pan, view.zoom);
        let (top, left) = strips;
        painter.rect_filled(top, 0.0, palette.surface);
        painter.rect_filled(left, 0.0, palette.surface);
        let corner = Rect::from_min_max(Pos2::new(left.left(), top.top()), Pos2::new(left.right(), top.bottom()));
        painter.rect_filled(corner, 0.0, palette.surface);
        let along_x = horizontal(setup, char_unit(document), format.as_ref());
        draw_one(&painter.with_clip_rect(top), palette, &along_x, top, (page.left(), page.width()), true);
        draw_one(&painter.with_clip_rect(left), palette, &vertical(setup), left, (page.top(), page.height()), false);
        painter.line_segment([Pos2::new(top.left(), top.bottom() - 0.5), Pos2::new(top.right(), top.bottom() - 0.5)], Stroke::new(1.0, palette.line));
        painter.line_segment([Pos2::new(left.right() - 0.5, left.top()), Pos2::new(left.right() - 0.5, left.bottom())], Stroke::new(1.0, palette.line));
    }
}

/// Draws `marks` in `strip`: the page's extent along the axis is (`start`, `length`) on screen.
fn draw_one(painter: &Painter, palette: &theme::Palette, marks: &RulerMarks, strip: Rect, (start, length): (f32, f32), horizontal: bool) {
    if marks.length <= 0 {
        return;
    }
    let scale = length / marks.length as f32;
    let at = |emu: i64| start + emu as f32 * scale;
    let band = |from: f32, to: f32| {
        if horizontal {
            Rect::from_min_max(Pos2::new(from, strip.top() + 3.0), Pos2::new(to, strip.bottom() - 3.0))
        } else {
            Rect::from_min_max(Pos2::new(strip.left() + 3.0, from), Pos2::new(strip.right() - 3.0, to))
        }
    };
    painter.rect_filled(band(at(0), at(marks.length)), 0.0, palette.surface_3);
    for (from, to) in &marks.text {
        painter.rect_filled(band(at(*from), at(*to)), 0.0, Color32::WHITE);
    }
    let ink = palette.ink_2;
    let font = FontId::proportional(8.0);
    for (emu, number) in &marks.ticks {
        let p = at(*emu);
        let (cross, half) = if horizontal { (strip.center().y, strip.height()) } else { (strip.center().x, strip.width()) };
        match number {
            Some(n) => {
                let pos = if horizontal { Pos2::new(p, cross) } else { Pos2::new(cross, p) };
                painter.text(pos, Align2::CENTER_CENTER, n.to_string(), font.clone(), ink);
            }
            None => {
                let reach = half * 0.12;
                let (a, b) = if horizontal { (Pos2::new(p, cross - reach), Pos2::new(p, cross + reach)) } else { (Pos2::new(cross - reach, p), Pos2::new(cross + reach, p)) };
                painter.line_segment([a, b], Stroke::new(1.0, ink));
            }
        }
    }
    for (marker, emu) in &marks.markers {
        let x = at(*emu);
        let (top, bottom) = (strip.top() + 1.0, strip.bottom() - 1.0);
        let w = 4.0;
        let shape = match marker {
            Marker::FirstLine => Shape::convex_polygon(vec![Pos2::new(x - w, top), Pos2::new(x + w, top), Pos2::new(x, top + w + 1.0)], Color32::WHITE, Stroke::new(1.0, ink)),
            Marker::Hanging => Shape::convex_polygon(
                vec![Pos2::new(x, bottom - w - 5.0), Pos2::new(x + w, bottom - 5.0), Pos2::new(x - w, bottom - 5.0)],
                Color32::WHITE,
                Stroke::new(1.0, ink),
            ),
            Marker::Left => Shape::rect_stroke(Rect::from_min_max(Pos2::new(x - w, bottom - 5.0), Pos2::new(x + w, bottom)), 0.0, Stroke::new(1.0, ink), eframe::egui::StrokeKind::Inside),
            Marker::Right => Shape::convex_polygon(
                vec![Pos2::new(x, bottom - w - 1.0), Pos2::new(x + w, bottom), Pos2::new(x - w, bottom)],
                Color32::WHITE,
                Stroke::new(1.0, ink),
            ),
        };
        painter.add(shape);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::Size;

    fn a4() -> PageSetup {
        let mm = |v: i64| v * 36_000;
        PageSetup {
            size: Size { width: mm(210), height: mm(297) },
            margin_left: mm(25),
            margin_right: mm(25),
            margin_top: mm(30),
            margin_bottom: mm(30),
            ..PageSetup::default()
        }
    }

    #[test]
    fn the_horizontal_ruler_counts_characters_from_the_left_margin() {
        let setup = a4();
        let unit = 10 * EMU_PER_PT;
        let marks = horizontal(&setup, unit, None);
        assert_eq!(marks.text, vec![(setup.margin_left, setup.size.width - setup.margin_right)]);
        let zero = marks.ticks.iter().position(|(at, _)| *at == setup.margin_left).expect("a tick at the margin");
        assert_eq!(marks.ticks[zero].1, None, "no number on zero");
        assert_eq!(marks.ticks[zero + 1], (setup.margin_left + unit, None));
        assert_eq!(marks.ticks[zero + 2], (setup.margin_left + 2 * unit, Some(2)));
        assert_eq!(marks.ticks[zero - 2], (setup.margin_left - 2 * unit, Some(2)), "the margin counts outward");
        assert!(marks.ticks.iter().all(|(at, _)| (0..=setup.size.width).contains(at)));
        assert!(marks.markers.is_empty());
    }

    #[test]
    fn the_indent_markers_follow_the_paragraph() {
        let setup = a4();
        let format = ParagraphFormat { left_indent: 720 * 635, indent: -(360 * 635), right_indent: 360 * 635, ..ParagraphFormat::default() };
        let marks = horizontal(&setup, 10 * EMU_PER_PT, Some(&format));
        let right = setup.size.width - setup.margin_right;
        assert_eq!(
            marks.markers,
            vec![
                (Marker::FirstLine, setup.margin_left + 360 * 635),
                (Marker::Hanging, setup.margin_left + 720 * 635),
                (Marker::Left, setup.margin_left + 720 * 635),
                (Marker::Right, right - 360 * 635),
            ]
        );
    }

    #[test]
    fn columns_leave_their_gaps_grey() {
        let mut setup = a4();
        setup.columns = Columns { count: 2, spacing: 12 * 36_000, ..Columns::default() };
        let spans = horizontal(&setup, 10 * EMU_PER_PT, None).text;
        let width = (setup.size.width - setup.margin_left - setup.margin_right - 12 * 36_000) / 2;
        assert_eq!(spans, vec![(setup.margin_left, setup.margin_left + width), (setup.margin_left + width + 12 * 36_000, setup.margin_left + 2 * width + 12 * 36_000)]);
    }

    #[test]
    fn the_vertical_ruler_counts_centimetres_from_the_top_margin() {
        let setup = a4();
        let marks = vertical(&setup);
        assert_eq!(marks.text, vec![(setup.margin_top, setup.size.height - setup.margin_bottom)]);
        let zero = marks.ticks.iter().position(|(at, _)| *at == setup.margin_top).unwrap();
        assert_eq!(marks.ticks[zero + 1], (setup.margin_top + EMU_PER_CM / 2, None));
        assert_eq!(marks.ticks[zero + 2], (setup.margin_top + EMU_PER_CM, Some(1)));
        assert_eq!(marks.ticks[zero - 2], (setup.margin_top - EMU_PER_CM, Some(1)));
    }

    #[test]
    fn the_character_unit_is_the_normal_font_size() {
        let mut document = FlowDocument::default();
        assert_eq!(char_unit(&document), 10 * EMU_PER_PT);
        document.styles.insert("Normal".into(), designllm_contracts::Style { font_size: 11 * EMU_PER_PT, ..Default::default() });
        assert_eq!(char_unit(&document), 11 * EMU_PER_PT);
    }
}
