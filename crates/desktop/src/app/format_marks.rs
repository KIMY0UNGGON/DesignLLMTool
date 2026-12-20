//! 편집 기호 표시 (Word's Home > 단락 > Show/Hide ¶, Ctrl+*; record 382): the formatting marks of a Word document drawn
//! over its pages. ¶ ends each paragraph (¤ a table cell's last, the section break's label a section's last), · marks a
//! space, ° a no-break space, □ an ideographic space, → a tab, ↵ a line break, and a dotted line with its label a page
//! break. A view setting only: the marks sit over the places the layout already gave the text (the page's source map), so
//! nothing moves, and no render, export or save carries them.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use designllm_contracts::{ArtifactBody, ArtifactKind, FlowBlock, FlowDocument, Rect as EmuRect, RenderPage, SectionBreak};
use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, Vec2};

use crate::{app::DesktopApp, theme};

/// What ends a paragraph on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParagraphEnd {
    Paragraph,
    /// The last paragraph of a table cell (Word's end-of-cell mark).
    Cell,
    /// The last paragraph of a section that is not the document's last: how the next section starts.
    Section(SectionBreak),
}

/// One formatting mark, in page EMU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// A space (·), a no-break space (°), an ideographic space (□) or a tab (→), centred in the character's box.
    Space { kind: SpaceKind, rect: EmuRect },
    /// A line break (↵) at the left of its box.
    LineBreak { rect: EmuRect },
    /// ¶ or ¤ after the paragraph's last character, `rect` holding the line's height.
    End { cell: bool, rect: EmuRect },
    /// A page or section break: a dotted line (double for a section) with its label, from the break to the text's right edge.
    Break { label: &'static str, double: bool, rect: EmuRect, right: i64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpaceKind {
    Space,
    NoBreak,
    Ideographic,
    Tab,
}

/// Word's label of a section break (ko-KR): how the next section starts.
pub(crate) fn section_label(next: SectionBreak) -> &'static str {
    match next {
        SectionBreak::NextPage => "구역 나누기(다음 페이지)",
        SectionBreak::Continuous => "구역 나누기(이어서)",
        SectionBreak::EvenPage => "구역 나누기(짝수 페이지)",
        SectionBreak::OddPage => "구역 나누기(홀수 페이지)",
    }
}

pub(crate) const PAGE_BREAK_LABEL: &str = "페이지 나누기";

/// How each paragraph ends, and the right edge of its section's text (page width less the right margin), by paragraph id.
type Ends = BTreeMap<String, (ParagraphEnd, i64)>;

/// The marks of the pages drawn at one revision of one document (record 383). Working them out walks the document, so a
/// page's marks are kept until the revision changes instead of being worked out again every frame.
pub(super) struct MarksCache {
    artifact_id: String,
    revision: u64,
    ends: Ends,
    pages: HashMap<u32, Arc<[Mark]>>,
}

#[cfg(test)]
impl MarksCache {
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn page(&self, page_index: u32) -> Option<&Arc<[Mark]>> {
        self.pages.get(&page_index)
    }
}

/// How each paragraph of `document` ends, and the right edge of its section's text (page width less the right margin).
fn paragraph_ends(document: &FlowDocument) -> Ends {
    fn walk(blocks: &[FlowBlock], in_cell: bool, right: i64, out: &mut Ends) {
        for (index, block) in blocks.iter().enumerate() {
            match block {
                FlowBlock::Paragraph(p) => {
                    let end = if in_cell && index + 1 == blocks.len() { ParagraphEnd::Cell } else { ParagraphEnd::Paragraph };
                    out.insert(p.id.to_string(), (end, right));
                }
                FlowBlock::Table(table) => {
                    for cell in table.rows.iter().flatten() {
                        walk(&cell.blocks, true, right, out);
                    }
                }
                FlowBlock::Image(_) | FlowBlock::Opaque { .. } => {}
            }
        }
    }
    let mut out = BTreeMap::new();
    for (index, section) in document.sections.iter().enumerate() {
        let right = section.setup.size.width - section.setup.margin_right;
        walk(&section.blocks, false, right, &mut out);
        let next = document.sections.get(index + 1).map(|next| next.setup.section_break);
        let last = section.blocks.iter().rev().find_map(|block| match block {
            FlowBlock::Paragraph(p) => Some(p.id.to_string()),
            _ => None,
        });
        if let (Some(next), Some(last)) = (next, last) {
            out.insert(last, (ParagraphEnd::Section(next), right));
        }
    }
    out
}

/// The logical graphemes of each paragraph, as the source map counts them.
fn graphemes_of(document: &FlowDocument, paragraph_id: &str) -> Option<Vec<String>> {
    let paragraph = designllm_flow::tree::find_paragraph(document, paragraph_id)?;
    let logical = designllm_flow::LogicalParagraph::new(paragraph);
    Some(logical.graphemes.iter().map(|g| logical.text[g.logical.clone()].to_string()).collect())
}

/// The formatting marks of one rendered page of `document`.
#[cfg(test)]
pub(crate) fn marks_of(page: &RenderPage, document: &FlowDocument) -> Vec<Mark> {
    marks_with(page, document, &paragraph_ends(document))
}

/// The formatting marks of one rendered page of `document` whose paragraphs end as `ends`, from the page's source map: one
/// region per line and run, with the paragraph's grapheme range and a box per grapheme (an empty line has a zero-width
/// region with an empty range). Paragraphs that are not in the body (headers, footers, notes) have none.
fn marks_with(page: &RenderPage, document: &FlowDocument, ends: &Ends) -> Vec<Mark> {
    let mut texts: BTreeMap<&str, Option<Vec<String>>> = BTreeMap::new();
    let mut out = Vec::new();
    // The place of each paragraph's end seen on this page: the latest line wins.
    let mut end_at: BTreeMap<&str, EmuRect> = BTreeMap::new();
    for region in &page.source_map {
        let Some(range) = region.logical_range.as_ref() else { continue };
        let Some((paragraph_id, &(_, right))) = ends.get_key_value(range.paragraph_id.as_str()) else { continue };
        let paragraph_id = paragraph_id.as_str();
        let Some(graphemes) = texts.entry(paragraph_id).or_insert_with(|| graphemes_of(document, paragraph_id)).as_ref() else { continue };
        for (offset, index) in (range.start..range.end).enumerate() {
            let Some(rect) = region.grapheme_rects.get(offset).copied() else { break };
            let kind = match graphemes.get(index as usize).map(String::as_str) {
                Some(" ") => SpaceKind::Space,
                Some("\u{00A0}") => SpaceKind::NoBreak,
                Some("\u{3000}") => SpaceKind::Ideographic,
                Some("\t") => SpaceKind::Tab,
                Some("\n") => {
                    out.push(Mark::LineBreak { rect });
                    continue;
                }
                Some("\u{000C}") => {
                    out.push(Mark::Break { label: PAGE_BREAK_LABEL, double: false, rect, right });
                    continue;
                }
                _ => continue,
            };
            out.push(Mark::Space { kind, rect });
        }
        let len = graphemes.len() as u32;
        if range.end != len {
            continue;
        }
        let at = match range.end.checked_sub(range.start).filter(|n| *n > 0).and_then(|n| region.grapheme_rects.get(n as usize - 1)) {
            Some(last) => EmuRect { x: last.x + last.width, y: last.y, width: 0, height: last.height },
            None => EmuRect { x: region.bounds.x, y: region.bounds.y, width: 0, height: region.bounds.height },
        };
        let later = end_at.get(paragraph_id).is_none_or(|seen| (at.y, at.x) >= (seen.y, seen.x));
        if later && at.height > 0 {
            end_at.insert(paragraph_id, at);
        }
    }
    for (paragraph_id, rect) in end_at {
        let Some(&(end, right)) = ends.get(paragraph_id) else { continue };
        out.push(match end {
            ParagraphEnd::Paragraph => Mark::End { cell: false, rect },
            ParagraphEnd::Cell => Mark::End { cell: true, rect },
            ParagraphEnd::Section(next) => Mark::Break { label: section_label(next), double: true, rect, right },
        });
    }
    out
}

/// The ink of the marks: Word draws them in a muted blue, apart from the text.
const MARK_INK: Color32 = Color32::from_rgb(0x4A, 0x6F, 0xA5);

impl DesktopApp {
    /// Draws the formatting marks of the Word page at `page_index` over its artboard `rect`, when 편집 기호 표시 is on and
    /// the page drawn is of the document's current revision (the source map and the text then agree). The marks of a page
    /// are worked out once per revision (`MarksCache`).
    pub(super) fn draw_formatting_marks(&mut self, painter: &Painter, palette: &theme::Palette, page_index: u32, rect: Rect) {
        if !self.view_ref().formatting_marks || self.active.as_ref().is_none_or(|active| active.kind != ArtifactKind::Docx) {
            return;
        }
        let Some(artifact) = self.artifact.as_ref() else { return };
        let ArtifactBody::Flow(document) = &artifact.body else { return };
        let Some(drawn) = self.page_textures.get(&page_index) else { return };
        if artifact.revision != drawn.revision {
            return;
        }
        let page = &drawn.page;
        if page.size.width <= 0 || page.size.height <= 0 {
            return;
        }
        let stale = self.format_marks_cache.as_ref().is_none_or(|cache| cache.artifact_id != artifact.id || cache.revision != artifact.revision);
        if stale {
            let ends = paragraph_ends(document);
            self.format_marks_cache = Some(MarksCache { artifact_id: artifact.id.to_string(), revision: artifact.revision, ends, pages: HashMap::new() });
        }
        let Some(cache) = self.format_marks_cache.as_mut() else { return };
        let ends = &cache.ends;
        let marks = Arc::clone(cache.pages.entry(page_index).or_insert_with(|| marks_with(page, document, ends).into()));
        let (sx, sy) = (rect.width() / page.size.width as f32, rect.height() / page.size.height as f32);
        let to_screen = |r: &EmuRect| {
            Rect::from_min_size(
                Pos2::new(rect.left() + r.x as f32 * sx, rect.top() + r.y as f32 * sy),
                Vec2::new(r.width as f32 * sx, r.height as f32 * sy),
            )
        };
        let stroke = |height: f32| Stroke::new((height * 0.06).clamp(0.6, 1.5), MARK_INK);
        for mark in marks.iter().cloned() {
            match mark {
                Mark::Space { kind, rect: r } => {
                    let r = to_screen(&r);
                    if r.height() < 3.0 {
                        continue;
                    }
                    let c = r.center();
                    match kind {
                        SpaceKind::Space => {
                            painter.circle_filled(c, (r.height() * 0.05).clamp(0.7, 2.0), MARK_INK);
                        }
                        SpaceKind::NoBreak => {
                            painter.text(c, Align2::CENTER_CENTER, "°", FontId::proportional(r.height() * 0.6), MARK_INK);
                        }
                        SpaceKind::Ideographic => {
                            let side = (r.height() * 0.4).min(r.width().max(2.0));
                            painter.rect_stroke(Rect::from_center_size(c, Vec2::splat(side)), 0.0_f32, stroke(r.height()), eframe::egui::StrokeKind::Inside);
                        }
                        SpaceKind::Tab => {
                            let half = (r.height() * 0.3).min(r.width() / 2.0 - 1.0).max(2.0);
                            let head = half * 0.5;
                            let s = stroke(r.height());
                            painter.line_segment([c - Vec2::new(half, 0.0), c + Vec2::new(half, 0.0)], s);
                            painter.line_segment([c + Vec2::new(half, 0.0), c + Vec2::new(half - head, -head)], s);
                            painter.line_segment([c + Vec2::new(half, 0.0), c + Vec2::new(half - head, head)], s);
                        }
                    }
                }
                Mark::LineBreak { rect: r } => {
                    let r = to_screen(&r);
                    if r.height() < 3.0 {
                        continue;
                    }
                    // ↵: down from the top right, then left to an arrowhead.
                    let size = r.height() * 0.4;
                    let x = r.left() + 1.0;
                    let y = r.center().y;
                    let s = stroke(r.height());
                    painter.line_segment([Pos2::new(x + size, y - size * 0.6), Pos2::new(x + size, y + size * 0.3)], s);
                    painter.line_segment([Pos2::new(x + size, y + size * 0.3), Pos2::new(x, y + size * 0.3)], s);
                    painter.line_segment([Pos2::new(x, y + size * 0.3), Pos2::new(x + size * 0.35, y)], s);
                    painter.line_segment([Pos2::new(x, y + size * 0.3), Pos2::new(x + size * 0.35, y + size * 0.6)], s);
                }
                Mark::End { cell, rect: r } => {
                    let r = to_screen(&r);
                    if r.height() < 3.0 {
                        continue;
                    }
                    let glyph = if cell { "¤" } else { "¶" };
                    painter.text(Pos2::new(r.left() + 1.0, r.center().y), Align2::LEFT_CENTER, glyph, FontId::proportional(r.height() * 0.7), MARK_INK);
                }
                Mark::Break { label, double, rect: r, right } => {
                    let line = to_screen(&r);
                    if line.height() < 3.0 {
                        continue;
                    }
                    let right = rect.left() + right as f32 * sx;
                    let left = line.left() + 2.0;
                    if right <= left {
                        continue;
                    }
                    let y = line.center().y;
                    let s = Stroke::new(1.0_f32, MARK_INK);
                    let rows: &[f32] = if double { &[-1.5, 1.5] } else { &[0.0] };
                    for dy in rows {
                        painter.extend(Shape::dashed_line(&[Pos2::new(left, y + dy), Pos2::new(right, y + dy)], s, 2.0, 2.0));
                    }
                    let font = FontId::proportional((line.height() * 0.5).clamp(6.0, 14.0));
                    let text = crate::i18n::tr(label).into_owned();
                    let galley = painter.layout_no_wrap(text, font, MARK_INK);
                    let at = Pos2::new((left + right - galley.size().x) / 2.0, y - galley.size().y / 2.0);
                    if galley.size().x + 8.0 <= right - left {
                        painter.rect_filled(Rect::from_min_size(at - Vec2::new(3.0, 0.0), galley.size() + Vec2::new(6.0, 0.0)), 0.0_f32, palette.artboard);
                        painter.galley(at, galley, MARK_INK);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::{Paragraph, ParagraphFormat, PageSetup, Section, Size, SourceRegion, Table, TableCell, TextRange, TextRun};

    fn paragraph(id: &str, text: &str) -> FlowBlock {
        FlowBlock::Paragraph(Paragraph { id: id.into(), runs: vec![TextRun::new(format!("{id}-r"), text)], style_ref: None, format: ParagraphFormat::default() })
    }

    fn setup(section_break: SectionBreak) -> PageSetup {
        PageSetup { size: Size { width: 1000, height: 2000 }, margin_left: 100, margin_top: 100, margin_right: 150, margin_bottom: 100, section_break, columns: Default::default() }
    }

    /// One line of `paragraph_id` from `start`, a box of width 10 per grapheme from x = 100, at `y`.
    fn line(paragraph_id: &str, start: u32, end: u32, y: i64) -> SourceRegion {
        SourceRegion {
            node_id: format!("{paragraph_id}-r"),
            bounds: EmuRect { x: 100, y, width: 10 * i64::from(end - start), height: 40 },
            logical_range: Some(TextRange { paragraph_id: paragraph_id.into(), start, end }),
            grapheme_rects: (0..i64::from(end - start)).map(|i| EmuRect { x: 100 + 10 * i, y, width: 10, height: 40 }).collect(),
        }
    }

    fn page(source_map: Vec<SourceRegion>) -> RenderPage {
        let mut page: RenderPage = serde_json::from_value(serde_json::json!({"id": "p", "page_index": 0, "size": {"width": 1000, "height": 2000}, "primitives": [], "source_map": []})).unwrap();
        page.source_map = source_map;
        page
    }

    #[test]
    fn spaces_tabs_breaks_and_the_paragraph_end_are_marked_where_the_layout_put_them() {
        let document = FlowDocument {
            sections: vec![Section { id: "s".into(), setup: setup(SectionBreak::NextPage), blocks: vec![paragraph("a", "가 나\t다\n라\u{00A0}마\u{3000}"), paragraph("e", "")] }],
            styles: Default::default(),
        };
        // "가 나\t다\n" on the first line, "라 마　" on the second; the empty paragraph's line is a zero-width region.
        let mut empty = line("e", 0, 0, 200);
        empty.bounds.width = 0;
        let marks = marks_of(&page(vec![line("a", 0, 6, 100), line("a", 6, 10, 140), empty]), &document);
        let at = |x: i64, y: i64| EmuRect { x, y, width: 10, height: 40 };
        assert!(marks.contains(&Mark::Space { kind: SpaceKind::Space, rect: at(110, 100) }), "{marks:?}");
        assert!(marks.contains(&Mark::Space { kind: SpaceKind::Tab, rect: at(130, 100) }));
        assert!(marks.contains(&Mark::LineBreak { rect: at(150, 100) }));
        assert!(marks.contains(&Mark::Space { kind: SpaceKind::NoBreak, rect: at(110, 140) }));
        assert!(marks.contains(&Mark::Space { kind: SpaceKind::Ideographic, rect: at(130, 140) }));
        assert!(marks.contains(&Mark::End { cell: false, rect: EmuRect { x: 140, y: 140, width: 0, height: 40 } }), "¶ after the last character");
        assert!(marks.contains(&Mark::End { cell: false, rect: EmuRect { x: 100, y: 200, width: 0, height: 40 } }), "¶ of the empty paragraph");
        assert_eq!(marks.len(), 7);
    }

    #[test]
    fn a_cell_ends_with_its_mark_and_a_section_with_its_break_label() {
        let cell = TableCell { id: "c".into(), blocks: vec![paragraph("c1", "x"), paragraph("c2", "y")], column_span: 1, row_span: 1, fill: None, vertical_align: None, padding: Default::default() };
        let table = FlowBlock::Table(Table { id: "t".into(), column_widths: vec![500], rows: vec![vec![cell]], style: Default::default() });
        let document = FlowDocument {
            sections: vec![
                Section { id: "s1".into(), setup: setup(SectionBreak::NextPage), blocks: vec![table, paragraph("end1", "끝\u{000C}")] },
                Section { id: "s2".into(), setup: setup(SectionBreak::Continuous), blocks: vec![paragraph("last", "z")] },
            ],
            styles: Default::default(),
        };
        let marks = marks_of(&page(vec![line("c1", 0, 1, 100), line("c2", 0, 1, 140), line("end1", 0, 2, 200), line("last", 0, 1, 300)]), &document);
        let end = |x: i64, y: i64| EmuRect { x, y, width: 0, height: 40 };
        assert!(marks.contains(&Mark::End { cell: false, rect: end(110, 100) }), "a cell's first paragraph: ¶ {marks:?}");
        assert!(marks.contains(&Mark::End { cell: true, rect: end(110, 140) }), "its last: ¤");
        assert!(marks.contains(&Mark::Break { label: PAGE_BREAK_LABEL, double: false, rect: EmuRect { x: 110, y: 200, width: 10, height: 40 }, right: 850 }));
        assert!(marks.contains(&Mark::Break { label: "구역 나누기(이어서)", double: true, rect: end(120, 200), right: 850 }), "the next section starts on the same page");
        assert!(marks.contains(&Mark::End { cell: false, rect: end(110, 300) }), "the document's last paragraph: ¶");
    }

    #[test]
    fn a_paragraph_split_over_pages_gets_its_mark_on_the_page_with_its_end_only() {
        let document = FlowDocument {
            sections: vec![Section { id: "s".into(), setup: setup(SectionBreak::NextPage), blocks: vec![paragraph("a", "abcdef")] }],
            styles: Default::default(),
        };
        assert!(marks_of(&page(vec![line("a", 0, 3, 100)]), &document).is_empty());
        assert_eq!(marks_of(&page(vec![line("a", 3, 6, 100)]), &document).len(), 1);
    }

    /// Frame cost with the marks on and off for the Word file at `DESIGNLLM_MARKS_DOCX` (record 383). Run by name with
    /// `--ignored --nocapture`; prints the mean frame time of each and the cost of one `marks_of` pass per page drawn.
    #[test]
    #[ignore = "measurement: needs DESIGNLLM_MARKS_DOCX"]
    fn marks_frame_cost() {
        use crate::app::test_support::{Host, Window};
        use std::time::Instant;
        let Ok(path) = std::env::var("DESIGNLLM_MARKS_DOCX") else { return };
        let mut host = Host::start();
        let opened = host
            .call("artifact.open", serde_json::json!({ "request_id": designllm_contracts::new_id(), "actor": "test", "path": path, "kind": "docx" }))
            .expect("the file opens");
        let id = opened["id"].as_str().expect("an artifact id").to_owned();
        let mut window = Window::open_with_previews(&mut host, &id);
        window.app.screen = crate::app::Screen::Editor;
        window.settled_draw(&mut host, 1.0);
        const FRAMES: u32 = 60;
        let mean = |window: &mut Window, host: &mut Host| {
            for _ in 0..10 {
                window.frame(host, 1.0, Vec::new());
            }
            let start = Instant::now();
            for _ in 0..FRAMES {
                window.frame(host, 1.0, Vec::new());
            }
            start.elapsed().as_secs_f64() * 1000.0 / f64::from(FRAMES)
        };
        let off = mean(&mut window, &mut host);
        window.step(&mut host, "view.formatting_marks", serde_json::json!({})).expect("the marks show");
        window.settled_draw(&mut host, 1.0);
        let on = mean(&mut window, &mut host);
        let ArtifactBody::Flow(document) = host.artifact(&id).body else { panic!("a flowing document") };
        let pages: Vec<_> = window.app.page_textures.values().map(|texture| texture.page.clone()).collect();
        let start = Instant::now();
        let marks: usize = pages.iter().map(|page| marks_of(page, &document).len()).sum();
        let pass = start.elapsed().as_secs_f64() * 1000.0;
        let paragraphs = paragraph_ends(&document).len();
        eprintln!(
            "MARKS {path}: {paragraphs} paragraphs, {} pages drawn, {marks} marks; frame off {off:.3} ms, on {on:.3} ms, marks_of over the drawn pages {pass:.3} ms",
            pages.len()
        );
    }
}
