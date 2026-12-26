//! The headers, footers, page numbers and notes of a native document for the shared page layout
//! (`designllm_flow::page_stories`, docs/office/hangul-page-stories-model.md). They are drawn, not edited.
use crate::project::{self, Assets, IdMap, LocKind};
use designllm_contracts::{DltResult, FlowBlock, FlowDocument, Id, StrokeDash, EMU_PER_HWPUNIT, EMU_PER_MM};
use designllm_flow::page_stories::{
    Control as StoryControl, ControlKind, Edge, FieldKind, LineLength, Note, NoteKind, NoteLine, NoteShape, NumberKind, NumberShape, Numbering, PageNumber, PageStories, Pages, SectionStories, Side,
    Story, VerticalAlign,
};
use designllm_flow::{HangulLayout, LogicalParagraph};
use rhwp::model::control::{AutoNumber, AutoNumberType, Control, PageNumberPos, PageStartsOn};
use rhwp::model::document::Document;
use rhwp::model::footnote::{FootnoteNumbering, FootnotePlacement, FootnoteShape};
use rhwp::model::header_footer::HeaderFooterApply;
use rhwp::model::paragraph::Paragraph;
use std::collections::BTreeMap;

/// Whether the layout draws all of the text `paragraphs` of a note of `kind`, or of a header or a footer (None): text, tables,
/// pictures, and the automatic numbers it knows. The projection reports the others as losses.
pub(crate) fn drawn_whole(paragraphs: &[Paragraph], kind: Option<NoteKind>) -> bool {
    paragraphs.iter().flat_map(|p| &p.controls).all(|control| match control {
        Control::Table(table) => table.cells.iter().all(|cell| drawn_whole(&cell.paragraphs, kind)),
        Control::AutoNumber(number) => field_kind(number, kind).is_some(),
        Control::Picture(_) => true,
        other => project::role(other) == project::Role::Hidden,
    })
}

/// What the automatic number shows in a note of `kind`, or in a header or a footer (None). The page numbers of a note's text are not
/// known when the notes are laid out.
fn field_kind(number: &AutoNumber, kind: Option<NoteKind>) -> Option<FieldKind> {
    match (number.number_type, kind) {
        (AutoNumberType::Page, None) => Some(FieldKind::Page),
        (AutoNumberType::TotalPage, None) => Some(FieldKind::TotalPages),
        (AutoNumberType::Footnote, Some(NoteKind::Foot)) | (AutoNumberType::Endnote, Some(NoteKind::End)) => Some(FieldKind::Note),
        _ => None,
    }
}

/// The native paragraph at `path` under `paragraphs`: its index, and for each table it is in the control, cell and paragraph.
pub(crate) fn paragraph_in<'a>(paragraphs: &'a [Paragraph], path: &[usize]) -> Option<&'a Paragraph> {
    let (&index, mut rest) = path.split_first()?;
    let mut paragraph = paragraphs.get(index)?;
    while let Some((&[control, cell, index], after)) = rest.split_first_chunk() {
        let Control::Table(table) = paragraph.controls.get(control)? else { return None };
        paragraph = table.cells.get(cell)?.paragraphs.get(index)?;
        rest = after;
    }
    Some(paragraph)
}

/// Whether a paragraph's Korean text breaks at spaces only (어절), not between letters (글자): bit 7 of its shape's first attribute.
pub(crate) fn keeps_words(document: &Document, paragraph: &Paragraph) -> bool {
    document.doc_info.para_shapes.get(paragraph.para_shape_id as usize).is_some_and(|shape| shape.attr1 & (1 << 7) == 0)
}

/// The stories of `document`. `body` is its projection with the ids `ids`.
pub(crate) fn read(document: &Document, body: &FlowDocument, ids: &IdMap, assets: &dyn designllm_contracts::AssetStore) -> DltResult<PageStories> {
    let mut texts = BTreeMap::new();
    designllm_flow::tree::for_each_paragraph(body, |p| drop(texts.insert(p.id.clone(), LogicalParagraph::new(p))));
    let reader = Reader { document, ids, texts, assets };
    let mut sections = Vec::new();
    for (s, section) in document.sections.iter().enumerate() {
        let Some(id) = ids.id_at(LocKind::Section, &[s]) else { continue };
        let def = &section.section_def;
        let mut found = Found { controls: Vec::new(), starts_on: match def.page_num_type { 1 => Pages::Even, 2 => Pages::Odd, _ => Pages::Both } };
        for (index, paragraph) in section.paragraphs.iter().enumerate() {
            reader.controls(paragraph, &[s, index], &mut found)?;
        }
        sections.push(SectionStories {
            section: id.clone(),
            header: hu(def.page_def.margin_header),
            footer: hu(def.page_def.margin_footer),
            hide_first_header: def.hide_header,
            hide_first_footer: def.hide_footer,
            hide_first_page_number: def.flags & (1 << 5) != 0,
            start_page: u32::from(def.page_num),
            starts_on: found.starts_on,
            footnotes: note_shape(&def.footnote_shape),
            endnotes: note_shape(&def.endnote_shape),
            controls: found.controls,
        });
    }
    let first = |number: u16| u32::from(number.max(1));
    let properties = &document.doc_properties;
    let number_style = document.doc_info.styles.iter().find(|style| style.local_name == "쪽 번호" || style.english_name == "Page Number");
    Ok(PageStories {
        first_page: first(properties.page_start_num),
        first_footnote: first(properties.footnote_start_num),
        first_endnote: first(properties.endnote_start_num),
        page_number_style: number_style.map(|style| project::char_style(document, u32::from(style.char_shape_id))),
        sections,
    })
}

struct Reader<'a> {
    document: &'a Document,
    ids: &'a IdMap,
    /// The text of each paragraph of the body.
    texts: BTreeMap<Id, LogicalParagraph>,
    assets: &'a dyn designllm_contracts::AssetStore,
}

struct Found {
    controls: Vec<StoryControl>,
    starts_on: Pages,
}

impl Reader<'_> {
    /// The controls of the body paragraph at `path` and of the tables in it.
    fn controls(&self, paragraph: &Paragraph, path: &[usize], found: &mut Found) -> DltResult<()> {
        let text = self.ids.id_at(LocKind::Paragraph, path);
        let child = |k: usize| [path, &[k]].concat();
        // A paragraph that only holds an object has no block of its own.
        let block = text.or_else(|| {
            (0..paragraph.controls.len()).find_map(|k| [LocKind::Table, LocKind::Image, LocKind::Opaque].into_iter().find_map(|kind| self.ids.id_at(kind, &child(k))))
        });
        let positions = paragraph.control_text_positions();
        let atoms = project::atoms_of(paragraph);
        for (k, control) in paragraph.controls.iter().enumerate() {
            let at = child(k);
            if let Control::Table(table) = control {
                for (c, cell) in table.cells.iter().enumerate() {
                    for (index, inner) in cell.paragraphs.iter().enumerate() {
                        self.controls(inner, &[at.as_slice(), &[c, index]].concat(), found)?;
                    }
                }
                continue;
            }
            if let Control::PageNumCtrl(starts) = control {
                found.starts_on = match starts.page_starts_on { PageStartsOn::Both => Pages::Both, PageStartsOn::Even => Pages::Even, PageStartsOn::Odd => Pages::Odd };
                continue;
            }
            let (Some(block), Some(kind)) = (block, self.control_kind(control, &at)?) else { continue };
            // The characters and the atoms before the control.
            let before = positions.get(k).copied().unwrap_or(0) + atoms.iter().filter(|(_, atom)| *atom < k).count();
            let offset = text.and_then(|id| self.texts.get(id)).map_or(0, |text| {
                let mut chars = 0;
                text.graphemes.iter().take_while(|g| {
                    chars += text.text[g.logical.clone()].chars().count();
                    chars <= before
                }).count()
            });
            found.controls.push(StoryControl { block: block.clone(), offset: offset as u32, kind });
        }
        Ok(())
    }

    fn control_kind(&self, control: &Control, path: &[usize]) -> DltResult<Option<ControlKind>> {
        let edge = |edge, apply, list_attr: u32, paragraphs: &[Paragraph]| -> DltResult<Option<ControlKind>> {
            Ok(Some(ControlKind::Edge {
                edge,
                pages: match apply { HeaderFooterApply::Both => Pages::Both, HeaderFooterApply::Even => Pages::Even, HeaderFooterApply::Odd => Pages::Odd },
                align: match (list_attr >> 21) & 3 { 1 => VerticalAlign::Center, 2 => VerticalAlign::Bottom, _ => VerticalAlign::Top },
                story: story(self.document, paragraphs, path, None, self.assets)?,
            }))
        };
        let note = |kind, paragraphs: &[Paragraph]| -> DltResult<Option<ControlKind>> {
            // A note in a paragraph without a text block has no place for its number.
            let Some(atom) = self.ids.id_at(LocKind::Atom, path) else { return Ok(None) };
            Ok(Some(ControlKind::Note(Note { kind, story: story(self.document, paragraphs, path, Some((kind, atom)), self.assets)?, style: Default::default(), atom: Some(atom.clone()) })))
        };
        Ok(match control {
            Control::Header(header) => edge(Edge::Header, header.apply_to, header.list_attr, &header.paragraphs)?,
            Control::Footer(footer) => edge(Edge::Footer, footer.apply_to, footer.list_attr, &footer.paragraphs)?,
            Control::Footnote(footnote) => note(NoteKind::Foot, &footnote.paragraphs)?,
            Control::Endnote(endnote) => note(NoteKind::End, &endnote.paragraphs)?,
            Control::PageNumberPos(number) => Some(ControlKind::PageNumber(page_number(number))),
            Control::NewNumber(new) => match new.number_type {
                AutoNumberType::Page => Some(ControlKind::NewPageNumber(u32::from(new.number))),
                AutoNumberType::Footnote => Some(ControlKind::NewNoteNumber(NoteKind::Foot, u32::from(new.number))),
                AutoNumberType::Endnote => Some(ControlKind::NewNoteNumber(NoteKind::End, u32::from(new.number))),
                _ => None,
            },
            Control::PageHide(hide) => Some(ControlKind::Hide { header: hide.hide_header, footer: hide.hide_footer, page_number: hide.hide_page_num }),
            _ => None,
        })
    }
}

/// The text of the control at `path`.
pub(crate) fn story(document: &Document, paragraphs: &[Paragraph], path: &[usize], note: Option<(NoteKind, &str)>, assets: &dyn designllm_contracts::AssetStore) -> DltResult<Story> {
    let (mut blocks, ids) = project::project_story(document, paragraphs, path, note.map(|(_, id)| id), Assets::Store(assets))?;
    let numbered = |id: &str| {
        let (control, paragraph) = ids.loc(id)?.path[path.len()..].split_last()?;
        paragraph_in(paragraphs, paragraph)?.controls.get(*control).filter(|control| matches!(control, Control::AutoNumber(_)))
    };
    let mut hangul = HangulLayout::default();
    char_shapes(document, paragraphs, path.len(), &mut blocks, &ids, &mut hangul);
    remove_placeholders(&mut blocks, &|id| numbered(id).is_some());
    let mut story = Story { blocks, hangul, ..Story::default() };
    for (id, loc) in &ids.by_id {
        let inner = &loc.path[path.len()..];
        match loc.kind {
            LocKind::Paragraph => {
                let Some(paragraph) = paragraph_in(paragraphs, inner) else { continue };
                if keeps_words(document, paragraph) {
                    story.hangul.keep_words.insert(id.clone());
                }
                if let Some(right) = right_indent(document, paragraph) {
                    story.hangul.right_indents.insert(id.clone(), right);
                }
                if let Some(left) = left_indent(document, paragraph) {
                    story.left_indents.insert(id.clone(), left);
                }
            }
            LocKind::Atom => {
                let Some((&control, paragraph)) = inner.split_last() else { continue };
                let Some(Control::AutoNumber(number)) = paragraph_in(paragraphs, paragraph).and_then(|p| p.controls.get(control)) else { continue };
                if let Some(field) = field_kind(number, note.map(|(kind, _)| kind)) {
                    let shape = NumberShape { kind: number_kind(u32::from(number.format), number.user_symbol), prefix: text_of(number.prefix_char), suffix: text_of(number.suffix_char), superscript: number.superscript };
                    story.fields.insert(id.clone(), (field, shape));
                }
            }
            _ => {}
        }
    }
    crate::object_sides(document, paragraphs, path, &ids, &mut story.table_insets, &mut story.hangul);
    Ok(story)
}

/// Puts the shapes of the runs of `blocks`, whose paths have `depth` steps before those in `paragraphs`, in `hangul`.
fn char_shapes(document: &Document, paragraphs: &[Paragraph], depth: usize, blocks: &mut [FlowBlock], ids: &IdMap, hangul: &mut HangulLayout) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(paragraph) => {
                if let Some(native) = ids.loc(&paragraph.id).and_then(|loc| paragraph_in(paragraphs, &loc.path[depth..])) {
                    crate::char_shapes::lay(document, paragraph, native, &mut hangul.char_shapes);
                }
            }
            FlowBlock::Table(table) => table.rows.iter_mut().flatten().for_each(|cell| char_shapes(document, paragraphs, depth, &mut cell.blocks, ids, hangul)),
            _ => {}
        }
    }
}

/// The left indent of a paragraph for the flow (`LayoutOptions::left_indents`, a first line at it plus the indent). Hangul starts the
/// first line of a hanging paragraph at its left margin and moves the other lines in.
pub(crate) fn left_indent(document: &Document, paragraph: &Paragraph) -> Option<i64> {
    let shape = document.doc_info.para_shapes.get(paragraph.para_shape_id as usize)?;
    let (left, indent) = (project::para_margin_emu(shape.margin_left).0, project::para_margin_emu(shape.indent).0);
    Some(left).filter(|left| *left != 0).map(|left| left + (-indent).max(0))
}

/// The right margin of a paragraph for the flow ([`HangulLayout::right_indents`]).
pub(crate) fn right_indent(document: &Document, paragraph: &Paragraph) -> Option<i64> {
    let shape = document.doc_info.para_shapes.get(paragraph.para_shape_id as usize)?;
    Some(project::para_margin_emu(shape.margin_right).0).filter(|right| *right != 0)
}

/// Removes the space that rhwp puts in the text after each automatic number, so that the number stands in its place.
fn remove_placeholders(blocks: &mut [FlowBlock], numbered: &dyn Fn(&str) -> bool) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(paragraph) => {
                for index in 1..paragraph.runs.len() {
                    if paragraph.runs[index - 1].protected && numbered(&paragraph.runs[index - 1].id) && paragraph.runs[index].text.starts_with(' ') {
                        paragraph.runs[index].text.remove(0);
                    }
                }
            }
            FlowBlock::Table(table) => table.rows.iter_mut().flatten().for_each(|cell| remove_placeholders(&mut cell.blocks, numbered)),
            _ => {}
        }
    }
}

fn hu(value: impl Into<i64>) -> i64 {
    project::hu(value.into())
}

fn text_of(c: char) -> String {
    if c == '\0' { String::new() } else { c.to_string() }
}

/// The number shape codes of HWP 5 (표 134).
fn number_kind(code: u32, symbol: char) -> NumberKind {
    match code {
        1 => NumberKind::CircledDigit,
        2 => NumberKind::RomanCapital,
        3 => NumberKind::RomanSmall,
        4 => NumberKind::LatinCapital,
        5 => NumberKind::LatinSmall,
        6 => NumberKind::CircledLatinCapital,
        7 => NumberKind::CircledLatinSmall,
        8 => NumberKind::HangulSyllable,
        9 => NumberKind::CircledHangulSyllable,
        10 => NumberKind::HangulJamo,
        11 => NumberKind::CircledHangulJamo,
        12 => NumberKind::HangulPhonetic,
        13 => NumberKind::Ideograph,
        14 => NumberKind::CircledIdeograph,
        15 => NumberKind::DecagonCircle,
        16 => NumberKind::DecagonCircleHanja,
        0x81 if symbol != '\0' => NumberKind::UserChar(symbol),
        _ => NumberKind::Digit,
    }
}

/// The page number position; None for a position that draws no number.
fn page_number(number: &PageNumberPos) -> Option<PageNumber> {
    let (edge, side) = match number.position {
        1 => (Edge::Header, Side::Left),
        2 => (Edge::Header, Side::Center),
        3 => (Edge::Header, Side::Right),
        4 => (Edge::Footer, Side::Left),
        5 => (Edge::Footer, Side::Center),
        6 => (Edge::Footer, Side::Right),
        7 => (Edge::Header, Side::Outside),
        8 => (Edge::Footer, Side::Outside),
        9 => (Edge::Header, Side::Inside),
        10 => (Edge::Footer, Side::Inside),
        _ => return None,
    };
    Some(PageNumber { edge, side, kind: number_kind(u32::from(number.format), '\0'), beside: text_of(number.dash_char).trim().to_string() })
}

/// The line widths of HWP 5 (표 26) in hundredths of a millimetre.
const LINE_WIDTHS: [i64; 16] = [10, 12, 15, 20, 25, 30, 40, 50, 60, 70, 100, 150, 200, 300, 400, 500];

/// The width of the line with the code `code` in hundredths of a millimetre.
pub(crate) fn line_width(code: u8) -> i64 {
    LINE_WIDTHS.get(usize::from(code)).copied().unwrap_or(12)
}

/// The losses the projection still reports although the layout draws what they name.
pub(crate) const DRAWN_NOW: &[&str] = &["hwp_paragraph_margin_not_rendered", "hwp_char_ratio_not_rendered", "hwp_char_offset_not_rendered"];

fn note_shape(shape: &FootnoteShape) -> NoteShape {
    let kind = shape.separator_line_type;
    let width = line_width(shape.separator_line_width);
    NoteShape {
        number: NumberShape {
            kind: number_kind(FootnoteShape::number_format_attr_code(shape.number_format), shape.user_char),
            prefix: text_of(shape.prefix_char),
            suffix: text_of(shape.suffix_char),
            superscript: shape.number_code_superscript,
        },
        numbering: match shape.numbering {
            FootnoteNumbering::Continue => Numbering::Continuous,
            FootnoteNumbering::RestartSection => Numbering::Section(u32::from(shape.start_number)),
            FootnoteNumbering::RestartPage => Numbering::Page,
        },
        line: (kind != 0).then(|| NoteLine {
            length: match i64::from(shape.separator_length) {
                // 5 cm and 2 cm.
                -1 => LineLength::Fixed(50 * EMU_PER_MM),
                -2 => LineLength::Fixed(20 * EMU_PER_MM),
                -3 => LineLength::Third,
                length if length < 0 => LineLength::Full,
                length => LineLength::Fixed(length * EMU_PER_HWPUNIT),
            },
            width: width * EMU_PER_MM / 100,
            color: project::color_hex(shape.separator_color),
            // The codes follow HWPX's names: DOT, DASH, DASH_DOT, DASH_DOT_DOT, LONG_DASH, CIRCLE, DOUBLE_SLIM and the uneven doubles.
            dash: match kind {
                3..=6 => Some(StrokeDash::Dashed),
                2 | 7 => Some(StrokeDash::Dotted),
                _ => None,
            },
            double: (8..=11).contains(&kind),
        }),
        above: hu(shape.separator_above_margin_hu()),
        below: hu(shape.separator_below_margin_hu()),
        between: hu(shape.between_notes_margin_hu()),
        beneath_text: shape.print_inline_after_text,
        place: crate::columns::note_place(shape.placement),
        at_section_end: shape.placement == FootnotePlacement::BelowText,
    }
}
